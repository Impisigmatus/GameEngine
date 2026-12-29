package main

import (
	_ "embed"
	"encoding/hex"
	"encoding/json"
	"hash/fnv"
	"path/filepath"
	"reflect"
	"strconv"
	"testing"
)

//go:embed generation-cases.json
var generationCases []byte

func TestGeneratedWorldMatchesSharedFixtures(t *testing.T) {
	var cases []struct {
		Seed      string
		MapID     string `json:"map_id"`
		NavHash   string `json:"navigation"`
		ChunkHash string `json:"chunks_and_ids"`
	}
	if err := json.Unmarshal(generationCases, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Seed, func(t *testing.T) {
			seed, err := strconv.ParseUint(c.Seed, 10, 64)
			if err != nil {
				t.Fatal(err)
			}
			scene, err := generateLevel(seed)
			if err != nil {
				t.Fatal(err)
			}
			if scene.id != c.MapID || !allWalkableCellsConnected(scene.nav, 4, 4) {
				t.Fatalf("unexpected generated world %q", scene.id)
			}
			navHash := fnv.New64a()
			navHash.Write(scene.nav.costs)
			chunkHash := fnv.New64a()
			const side = generatedSize / chunkSize
			var chunks [side * side]*mapChunk
			for i := len(chunks) - 1; i >= 0; i-- {
				chunks[i] = scene.loadChunk(chunkCoord{i % side, i / side})
			}
			for i, chunk := range chunks {
				if !reflect.DeepEqual(chunk, scene.loadChunk(chunkCoord{i % side, i / side})) {
					t.Fatalf("chunk %d depends on request order", i)
				}
				chunkHash.Write(chunk.cells[:])
				for _, chest := range chunk.chests {
					chunkHash.Write([]byte(chest.ID))
					chunkHash.Write([]byte{0})
				}
			}
			if got := hex.EncodeToString(navHash.Sum(nil)); got != c.NavHash {
				t.Errorf("navigation %s, want %s", got, c.NavHash)
			}
			if got := hex.EncodeToString(chunkHash.Sum(nil)); got != c.ChunkHash {
				t.Errorf("chunks %s, want %s", got, c.ChunkHash)
			}
			if scene.loadChunk(chunkCoord{-1, 0}) != nil || scene.loadChunk(chunkCoord{0, side}) != nil {
				t.Fatal("materialized a chunk outside the world")
			}
		})
	}
}

func TestGeneratedSaveIdentityAndSeparateNamespaces(t *testing.T) {
	scene, err := generateLevel(42)
	if err != nil {
		t.Fatal(err)
	}
	root := t.TempDir()
	authored, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	authoredWriter, _, err := openWorldSaves(root, authored)
	if err != nil {
		t.Fatal(err)
	}
	authoredWriter.enqueue(map[string]bool{"west-lockbox": true}, nil)
	authoredWriter.close()

	writer, opened, err := openWorldSaves(root, scene)
	if err != nil {
		t.Fatal(err)
	}
	const chest = "chest-4-4"
	resolvedRoot, err := filepath.EvalSymlinks(root)
	if err != nil {
		t.Fatal(err)
	}
	if len(opened) != 0 || writer.path != filepath.Join(resolvedRoot, scene.id, "world.json") {
		t.Fatalf("authored and generated saves share state: %v", opened)
	}
	writer.enqueue(map[string]bool{chest: true}, nil)
	writer.close()

	writer, opened, err = openWorldSaves(root, scene)
	if err != nil {
		t.Fatal(err)
	}
	writer.close()
	if !opened[chest] {
		t.Fatal("generated save did not restore")
	}

	// Keep the same filename to verify that the contents, rather than just the
	// namespace, are checked against the selected generator.
	for _, key := range []generationKey{{Seed: 43, Version: 1}, {Seed: 42, Version: 2}} {
		incompatible := scene
		incompatible.generation = &key
		if err := loadChanges(writer.path, incompatible, make(map[string]bool), nil); err == nil {
			t.Fatalf("accepted save with incompatible generation key %+v", key)
		}
	}
	authoredWriter, opened, err = openWorldSaves(root, authored)
	if err != nil {
		t.Fatal(err)
	}
	authoredWriter.close()
	if !opened["west-lockbox"] {
		t.Fatal("generated world changed the authored save")
	}
}
