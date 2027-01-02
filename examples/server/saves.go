package main

import (
	"bytes"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"io"
	"log"
	"os"
	"path/filepath"
	"sync"
	"time"
)

const saveVersion = 1
const maxSaveBytes = 1024

type savedProgress struct {
	Version    int `json:"version"`
	Level      int `json:"level"`
	Checkpoint int `json:"checkpoint"`
}

func saveCode() (string, error) {
	var code [16]byte
	if _, err := rand.Read(code[:]); err != nil {
		return "", err
	}
	return hex.EncodeToString(code[:]), nil
}

func normalizeSaveCode(code string) (string, bool) {
	if len(code) != 32 {
		return "", false
	}
	decoded, err := hex.DecodeString(code)
	if err != nil {
		return "", false
	}
	return hex.EncodeToString(decoded), true
}

type saveStore struct {
	dir     string
	mu      sync.Mutex
	pending map[string]savedProgress
	writing map[string]savedProgress
	updates chan struct{}
	done    chan struct{}
}

func openSaves(dir string) (*saveStore, error) {
	if err := os.MkdirAll(dir, 0700); err != nil {
		return nil, err
	}
	store := &saveStore{
		dir: dir, pending: make(map[string]savedProgress),
		updates: make(chan struct{}, 1), done: make(chan struct{}),
	}
	go store.run()
	return store, nil
}

func (s *saveStore) enqueue(code string, progress savedProgress) {
	s.mu.Lock()
	s.pending[code] = progress
	s.mu.Unlock()
	select {
	case s.updates <- struct{}{}:
	default:
	}
}

// Called after the tick and all client handlers have stopped.
func (s *saveStore) close() {
	close(s.updates)
	<-s.done
}

func (s *saveStore) run() {
	defer close(s.done)
	retry := time.NewTicker(2 * time.Second)
	defer retry.Stop()
	for {
		select {
		case _, open := <-s.updates:
			s.flush()
			if !open {
				return
			}
		case <-retry.C:
			s.flush()
		}
	}
}

// Failed writes remain pending for the next retry. A newer progress update
// always takes priority over an older failed write for the same code.
func (s *saveStore) flush() {
	s.mu.Lock()
	pending := s.pending
	s.pending = make(map[string]savedProgress)
	s.writing = pending
	s.mu.Unlock()
	for code, progress := range pending {
		err := s.write(code, progress)
		if err != nil {
			// os.PathError contains the destination filename, a private code.
			log.Printf("Could not write saved progress: %v", saveWriteCause(err))
		}
		s.mu.Lock()
		delete(s.writing, code)
		if _, hasNewerUpdate := s.pending[code]; err != nil && !hasNewerUpdate {
			s.pending[code] = progress
		}
		s.mu.Unlock()
	}
}

func saveWriteCause(err error) error {
	var pathError *os.PathError
	var linkError *os.LinkError
	switch {
	case errors.As(err, &pathError):
		return pathError.Err
	case errors.As(err, &linkError):
		return linkError.Err
	default:
		return errors.New("saved progress write failed")
	}
}

func (s *saveStore) write(code string, progress savedProgress) error {
	file, err := os.CreateTemp(s.dir, ".save-*")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	defer file.Close()
	if err := json.NewEncoder(file).Encode(progress); err != nil {
		return err
	}
	if err := file.Sync(); err != nil {
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	return os.Rename(file.Name(), filepath.Join(s.dir, code+".json"))
}

func (s *saveStore) load(code string) (savedProgress, error) {
	var progress savedProgress
	code, ok := normalizeSaveCode(code)
	if !ok {
		return progress, errors.New("INVALID SAVE CODE")
	}
	s.mu.Lock()
	queued, ok := s.pending[code]
	if !ok {
		queued, ok = s.writing[code]
	}
	s.mu.Unlock()
	if ok {
		return queued, nil
	}
	file, err := os.Open(filepath.Join(s.dir, code+".json"))
	if err != nil {
		return progress, errors.New("SAVE UNAVAILABLE")
	}
	defer file.Close()

	data, err := io.ReadAll(io.LimitReader(file, maxSaveBytes+1))
	if err != nil {
		return progress, errors.New("INVALID SAVE")
	}
	return decodeProgress(data)
}

func decodeProgress(data []byte) (savedProgress, error) {
	var progress savedProgress
	if len(data) > maxSaveBytes {
		return progress, errors.New("INVALID SAVE")
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&progress); err != nil {
		return progress, errors.New("INVALID SAVE")
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return progress, errors.New("INVALID SAVE")
	}
	return progress, validateSavedProgress(progress)
}

func validateSavedProgress(progress savedProgress) error {
	if progress.Version != saveVersion || progress.Level < 1 || progress.Level > len(levels) ||
		progress.Checkpoint < 0 || progress.Checkpoint > 1 || !levels[progress.Level-1].valid() {
		return errors.New("INVALID OR UNSUPPORTED SAVE")
	}
	return nil
}
