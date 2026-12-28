package main

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"testing"
)

//go:embed testdata/platformer.v1.json
var testPlatformerExport []byte

// Tests that describe a fixed route or exact collider layout use this fixture.
func useTestLevels(t *testing.T) {
	t.Helper()
	fixture, err := decodeLevels(testPlatformerExport)
	if err != nil {
		t.Fatal(err)
	}
	previous := levels
	levels = fixture
	t.Cleanup(func() { levels = previous })
}

func TestLoadExportedPlatformerGeometry(t *testing.T) {
	decoded, err := decodeLevels(platformerLevels)
	if err != nil {
		t.Fatal(err)
	}
	for i, scene := range decoded {
		geometry := scene.geometry(uint32(i + 1))
		if geometry.Id != uint32(i+1) || len(geometry.Slopes) != 1 || len(geometry.Zones) != 1 ||
			geometry.PlatformOrigin == nil || geometry.Exit == nil || len(geometry.StaticColliders) == 0 {
			t.Fatalf("incomplete wire geometry for level %d", i+1)
		}
		if geometry.Tilemap.Layers[0].Solid || !geometry.Tilemap.Layers[1].Solid ||
			!bytes.Equal(geometry.Tilemap.Layers[1].Cells, scene.tiles.solids[:]) {
			t.Fatalf("wire tiles differ from the loaded solids on level %d", i+1)
		}
	}
}

func TestRejectInvalidPlatformerExport(t *testing.T) {
	for name, mutate := range map[string]func(map[string]any, map[string]any){
		"version":            func(document, _ map[string]any) { document["version"] = 2 },
		"level ID":           func(_, level map[string]any) { level["id"] = 2 },
		"null tile":          func(_, level map[string]any) { level["background"].([]any)[0] = nil },
		"missing coordinate": func(_, level map[string]any) { delete(level["exit"].(map[string]any), "min_x") },
		"collapsed checkpoint": func(_, level map[string]any) {
			box := level["checkpoint"].(map[string]any)
			box["max_x"] = box["min_x"].(float64) + 1e-9
		},
		"collapsed slope": func(_, level map[string]any) {
			slope := level["slope"].([]any)
			left, right := slope[0].([]any), slope[1].([]any)
			right[0] = left[0].(float64) + 1e-9
		},
		"collapsed platform mid-travel": func(_, level map[string]any) {
			platform := level["platform"].(map[string]any)
			platform["min_x"], platform["max_x"] = 0.0, 1e-9
		},
		"spawn below respawn threshold": func(_, level map[string]any) {
			level["spawns"].([]any)[0] = []float64{0.0, -1.2}
		},
		"reversed slope": func(_, level map[string]any) {
			slope := level["slope"].([]any)
			slope[0], slope[1] = slope[1], slope[0]
		},
	} {
		t.Run(name, func(t *testing.T) {
			var document map[string]any
			if err := json.Unmarshal(testPlatformerExport, &document); err != nil {
				t.Fatal(err)
			}
			mutate(document, document["levels"].([]any)[0].(map[string]any))
			data, err := json.Marshal(document)
			if err != nil {
				t.Fatal(err)
			}
			if _, err := decodeLevels(data); err == nil {
				t.Fatal("invalid export was accepted")
			}
		})
	}
}

func TestLoadEditedSpawn(t *testing.T) {
	var document map[string]any
	if err := json.Unmarshal(testPlatformerExport, &document); err != nil {
		t.Fatal(err)
	}
	first := document["levels"].([]any)[0].(map[string]any)
	first["spawns"].([]any)[0] = []float64{0.0, 0.2}
	data, err := json.Marshal(document)
	if err != nil {
		t.Fatal(err)
	}
	levels, err := decodeLevels(data)
	if err != nil {
		t.Fatal(err)
	}
	if x, y := levels[0].spawn(0); x != 0.0 || y != 0.2 {
		t.Fatalf("edited spawn changed to (%f, %f)", x, y)
	}
}
