package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"time"
)

const saveVersion = 2
const maxSaveBytes = 256 * 1024

type worldChanges struct {
	Version    int                  `json:"version"`
	MapID      string               `json:"map_id"`
	MapVersion int                  `json:"map_version"`
	Generation *generationKey       `json:"generation,omitempty"`
	Opened     []string             `json:"opened"`
	Profiles   map[string]inventory `json:"profiles,omitempty"`
}

type worldSaves struct {
	path     string
	scene    level
	updates  chan worldChanges
	profiles map[string]inventory
	done     chan error
	lock     *os.File
	write    func(string, worldChanges) error
}

func openWorldSaves(dir string, scene level) (*worldSaves, map[string]bool, error) {
	opened := make(map[string]bool)
	if dir == "" {
		return nil, opened, nil
	}
	if scene.generation != nil {
		dir = filepath.Join(dir, scene.id)
	}
	if err := os.MkdirAll(dir, 0700); err != nil {
		return nil, nil, err
	}
	dir, err := filepath.EvalSymlinks(dir)
	if err != nil {
		return nil, nil, err
	}
	dir, err = filepath.Abs(dir)
	if err != nil {
		return nil, nil, err
	}
	path := filepath.Join(dir, "world.json")
	if resolved, err := filepath.EvalSymlinks(path); err == nil {
		path = resolved
	} else if !errors.Is(err, os.ErrNotExist) {
		return nil, nil, err
	}
	// The sidecar stays in place after closing so all writers lock the same file.
	lock, err := os.OpenFile(path+".lock", os.O_CREATE|os.O_RDWR, 0600)
	if err != nil {
		return nil, nil, err
	}
	if err := lockSave(lock); err != nil {
		lock.Close()
		return nil, nil, fmt.Errorf("lock top-down save %q: %w", path, err)
	}
	profiles := make(map[string]inventory)
	if err := loadChanges(path, scene, opened, profiles); err != nil {
		unlockSave(lock)
		lock.Close()
		return nil, nil, err
	}
	writer := &worldSaves{
		path: path, scene: scene, updates: make(chan worldChanges, 1), profiles: profiles,
		done: make(chan error, 1), lock: lock, write: writeChanges,
	}
	go writer.run()
	return writer, opened, nil
}

func loadChanges(path string, scene level, opened map[string]bool, profiles map[string]inventory) error {
	file, err := os.Open(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil
	}
	if err != nil {
		return err
	}
	defer file.Close()
	data, err := io.ReadAll(io.LimitReader(file, maxSaveBytes+1))
	if err != nil {
		return err
	}
	saved, err := decodeChanges(data, scene)
	if err != nil {
		return err
	}
	for _, id := range saved.Opened {
		if opened[id] {
			return errors.New("unknown or duplicate chest in top-down save")
		}
	}
	for _, id := range saved.Opened {
		opened[id] = true
	}
	maps.Copy(profiles, saved.Profiles)
	return nil
}

func decodeChanges(data []byte, scene level) (worldChanges, error) {
	if len(data) > maxSaveBytes {
		return worldChanges{}, errors.New("top-down save exceeds size limit")
	}
	var saved worldChanges
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&saved); err != nil {
		return worldChanges{}, err
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return worldChanges{}, errors.New("unexpected trailing data in top-down save")
	}
	if (saved.Version != 1 && saved.Version != saveVersion) || saved.MapID != scene.id || saved.MapVersion != scene.version ||
		!sameGeneration(saved.Generation, scene.generation) {
		return worldChanges{}, errors.New("top-down save does not match the map version")
	}
	if (saved.Version == 1 && len(saved.Profiles) != 0) || len(saved.Profiles) > maxInventoryProfiles {
		return worldChanges{}, errors.New("invalid top-down inventory profiles")
	}
	for token, items := range saved.Profiles {
		if !validResumeToken(token) || !items.valid() {
			return worldChanges{}, errors.New("invalid top-down inventory profile")
		}
	}
	known := make(map[string]bool)
	for _, chests := range scene.chests {
		for _, chest := range chests {
			known[chest.ID] = true
		}
	}
	for _, id := range saved.Opened {
		if !known[id] {
			return worldChanges{}, errors.New("unknown or duplicate chest in top-down save")
		}
		delete(known, id)
	}
	return saved, nil
}

func sameGeneration(a, b *generationKey) bool {
	if a == nil || b == nil {
		return a == nil && b == nil
	}
	return *a == *b
}

// The simulation is the only sender. Each update supersedes the older state.
func (s *worldSaves) enqueue(opened map[string]bool, profiles map[string]inventory) {
	ids := make([]string, 0, len(opened))
	for id := range opened {
		ids = append(ids, id)
	}
	slices.Sort(ids)
	select {
	case <-s.updates:
	default:
	}
	s.updates <- worldChanges{Version: saveVersion, MapID: s.scene.id, MapVersion: s.scene.version, Generation: s.scene.generation, Opened: ids, Profiles: maps.Clone(profiles)}
}

func (s *worldSaves) close() error {
	close(s.updates)
	err := <-s.done
	return errors.Join(err, unlockSave(s.lock), s.lock.Close())
}

func (s *worldSaves) run() {
	retry := time.NewTicker(2 * time.Second)
	defer retry.Stop()
	var pending *worldChanges
	flush := func() error {
		if pending == nil {
			return nil
		}
		if err := s.write(s.path, *pending); err != nil {
			return fmt.Errorf("write top-down save %q: %w", s.path, err)
		}
		pending = nil
		return nil
	}
	for {
		select {
		case data, ok := <-s.updates:
			if !ok {
				s.done <- flush()
				return
			}
			pending = &data
		case <-retry.C:
		}
		if err := flush(); err != nil {
			log.Print(err)
		}
	}
}

func writeChanges(path string, data worldChanges) error {
	temp, err := os.CreateTemp(filepath.Dir(path), ".world-*")
	if err != nil {
		return err
	}
	defer os.Remove(temp.Name())
	defer temp.Close()
	if err := json.NewEncoder(temp).Encode(data); err != nil {
		return err
	}
	if err := temp.Sync(); err != nil {
		return err
	}
	if err := temp.Close(); err != nil {
		return err
	}
	return os.Rename(temp.Name(), path)
}
