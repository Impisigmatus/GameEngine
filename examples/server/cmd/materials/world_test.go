package main

import (
	"bytes"
	"hash/crc32"
	"os"
	"path/filepath"
	"testing"
)

func testWorld(t *testing.T) *world {
	t.Helper()
	data, err := os.ReadFile("../../../../integration/materials/resources/catalog.json")
	if err != nil {
		t.Fatal(err)
	}
	catalog, err := loadCatalog(data)
	if err != nil {
		t.Fatal(err)
	}
	return &world{catalog: catalog, seed: 19}
}

func TestChunkSurvivesFailedWriteUnloadAndRestart(t *testing.T) {
	w := testWorld(t)
	w.setCell(33, 33, 6)
	w.step()
	before := w.cells
	storage := saves{path: filepath.Join(t.TempDir(), "missing", "materials.json")}
	if err := storage.unload(w, 9); err == nil || w.unloaded[9] || w.cells != before {
		t.Fatal("failed write changed the live chunk")
	}
	storage.path = filepath.Join(t.TempDir(), "materials.json")
	if err := storage.unload(w, 9); err != nil {
		t.Fatal(err)
	}
	if !w.unloaded[9] || w.cells[33*side+33] != 0 {
		t.Fatal("chunk still loaded")
	}
	if err := storage.reload(w, 9); err != nil {
		t.Fatal(err)
	}
	restored := testWorld(t)
	if err := readCheckpoint(storage.path, restored); err != nil {
		t.Fatal(err)
	}
	if restored.cells != before || w.cells != before || restored.tick != w.tick {
		t.Fatal("checkpoint differs")
	}
	restored.step()
	w.step()
	if restored.cells != w.cells {
		t.Fatal("restored simulation differs")
	}
}

func TestSleepMatchesAwakeAndCrossesBoundaries(t *testing.T) {
	sleeper, active := testWorld(t), testWorld(t)
	for range 5 {
		sleeper.step()
		active.step()
	}
	for _, quiet := range sleeper.quiet {
		if quiet != 4 {
			t.Fatal("empty chunk stayed awake")
		}
	}
	for _, cell := range [][3]int{{31, 31, 3}, {33, 30, 2}, {32, 63, 1}, {32, 70, 6}} {
		for _, w := range []*world{sleeper, active} {
			w.setCell(cell[0], cell[1], byte(cell[2]))
		}
	}
	for range 80 {
		clear(active.quiet[:])
		active.step()
		sleeper.step()
		if active.cells != sleeper.cells {
			t.Fatal("sleep changed the simulation")
		}
	}
}

func TestSharedMaterialsReplay(t *testing.T) {
	w := testWorld(t)
	data, err := os.ReadFile("../../../../integration/proto/materials-replay.json")
	if err != nil {
		t.Fatal(err)
	}
	var replay struct {
		Seed   uint32
		Edits  [][4]int
		Checks [][2]uint32
	}
	if err := decodeStrict(data, &replay); err != nil {
		t.Fatal(err)
	}
	w.seed = replay.Seed
	for _, check := range replay.Checks {
		for w.tick < uint64(check[0]) {
			for _, edit := range replay.Edits {
				if uint64(edit[0]) == w.tick && !w.setCell(edit[1], edit[2], byte(edit[3])) {
					t.Fatal("invalid fixture edit")
				}
			}
			w.step()
		}
		if crc := crc32.ChecksumIEEE(w.cells[:]); crc != check[1] {
			t.Errorf("tick %d: checksum %d, want %d", w.tick, crc, check[1])
		}
	}
}

func TestMalformedCheckpointDoesNotReplaceWorld(t *testing.T) {
	w := testWorld(t)
	w.setCell(33, 33, 6)
	w.step()
	before := w.cells
	storage := saves{path: filepath.Join(t.TempDir(), "materials.json")}
	if err := storage.write(w, nil); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(storage.path)
	if err != nil {
		t.Fatal(err)
	}
	for _, change := range [][2]string{
		{`"tick":1,`, ``}, {`"cells":[]`, `"cells":null`},
		{`[33,6]`, `[33,6,9]`}, {`[33,6]`, `[null,6]`},
	} {
		corrupt := bytes.Replace(data, []byte(change[0]), []byte(change[1]), 1)
		if bytes.Equal(data, corrupt) {
			t.Fatalf("fixture missing %q", change[0])
		}
		if err := os.WriteFile(storage.path, corrupt, 0600); err != nil {
			t.Fatal(err)
		}
		if err := readCheckpoint(storage.path, w); err == nil || w.cells != before || w.tick != 1 {
			t.Fatalf("invalid checkpoint changed live state: %s", change[1])
		}
	}
}
