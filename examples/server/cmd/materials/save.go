package main

import (
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
)

const mapRevision = 1

type savedCell [2]int

func (cell *savedCell) UnmarshalJSON(data []byte) error {
	var fields []*int
	if err := json.Unmarshal(data, &fields); err != nil {
		return err
	}
	if len(fields) != 2 || fields[0] == nil || fields[1] == nil {
		return errors.New("invalid saved cell pair")
	}
	*cell = savedCell{*fields[0], *fields[1]}
	return nil
}

type chunkDiff struct {
	Chunk *int        `json:"chunk"`
	Cells []savedCell `json:"cells"`
}

type checkpoint struct {
	Version uint32      `json:"version"`
	Map     uint32      `json:"map_revision"`
	Catalog uint32      `json:"catalog_revision"`
	Seed    *uint32     `json:"seed"`
	Tick    *uint64     `json:"tick"`
	Chunks  []chunkDiff `json:"chunks"`
}

func (w *world) diff(chunk int) chunkDiff {
	result := chunkDiff{Chunk: &chunk, Cells: make([]savedCell, 0)}
	for offset := 0; offset < chunkSize*chunkSize; offset++ {
		if id := w.cells[chunkCell(chunk, offset)]; id != 0 {
			result.Cells = append(result.Cells, savedCell{offset, int(id)})
		}
	}
	return result
}

// Checkpoint owns the persisted diffs for unloaded chunks.
type saves struct {
	path     string
	unloaded [chunkCount]*chunkDiff
}

func (s *saves) write(w *world, replacing *chunkDiff) error {
	doc := checkpoint{Version: 1, Map: mapRevision, Catalog: w.catalog.revision, Seed: &w.seed, Tick: &w.tick}
	for chunk := range chunkCount {
		switch {
		case replacing != nil && *replacing.Chunk == chunk:
			doc.Chunks = append(doc.Chunks, *replacing)
		case s.unloaded[chunk] != nil:
			doc.Chunks = append(doc.Chunks, *s.unloaded[chunk])
		default:
			doc.Chunks = append(doc.Chunks, w.diff(chunk))
		}
	}
	file, err := os.CreateTemp(filepath.Dir(s.path), ".materials-*")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	err = json.NewEncoder(file).Encode(doc)
	if err == nil {
		err = file.Sync()
	}
	closeErr := file.Close()
	if err != nil || closeErr != nil {
		return errors.Join(err, closeErr)
	}
	return os.Rename(file.Name(), s.path)
}

func (s *saves) unload(w *world, chunk int) error {
	if chunk < 0 || chunk >= chunkCount || w.unloaded[chunk] {
		return errors.New("invalid or unloaded chunk")
	}
	diff := w.diff(chunk)
	if err := s.write(w, &diff); err != nil {
		return err
	}
	s.unloaded[chunk] = &diff
	w.unloaded[chunk] = true
	for offset := range chunkSize * chunkSize {
		w.cells[chunkCell(chunk, offset)] = 0
	}
	w.wake(chunk)
	return nil
}

func (s *saves) reload(w *world, chunk int) error {
	if chunk < 0 || chunk >= chunkCount || s.unloaded[chunk] == nil {
		return errors.New("missing chunk diff")
	}
	for _, cell := range s.unloaded[chunk].Cells {
		w.cells[chunkCell(chunk, cell[0])] = byte(cell[1])
	}
	w.unloaded[chunk] = false
	s.unloaded[chunk] = nil
	w.wake(chunk)
	return nil
}

func readCheckpoint(path string, w *world) error {
	file, err := os.Open(path)
	if err != nil {
		return err
	}
	defer file.Close()
	const maxSave = side*side*16 + 4096
	data, err := io.ReadAll(io.LimitReader(file, maxSave+1))
	if err != nil {
		return err
	}
	if len(data) > maxSave {
		return errors.New("oversized material checkpoint")
	}
	var doc checkpoint
	if err := decodeStrict(data, &doc); err != nil {
		return err
	}
	if doc.Version != 1 || doc.Map != mapRevision || doc.Catalog != w.catalog.revision ||
		doc.Seed == nil || *doc.Seed != w.seed || doc.Tick == nil || len(doc.Chunks) != chunkCount {
		return errors.New("incompatible material checkpoint")
	}
	cells := [side * side]byte{}
	for chunk, diff := range doc.Chunks {
		if diff.Chunk == nil || chunk != *diff.Chunk || diff.Cells == nil {
			return errors.New("invalid chunk order")
		}
		last := -1
		for _, cell := range diff.Cells {
			offset, id := cell[0], cell[1]
			if offset <= last || offset >= chunkSize*chunkSize || id <= 0 || id >= boundary || !w.catalog.contains(byte(id)) {
				return errors.New("invalid saved cell")
			}
			index := chunkCell(chunk, offset)
			if !inside(index%side, index/side) {
				return errors.New("saved cell outside the map")
			}
			cells[index] = byte(id)
			last = offset
		}
	}
	w.cells, w.tick = cells, *doc.Tick
	clear(w.quiet[:])
	clear(w.unloaded[:])
	return nil
}
