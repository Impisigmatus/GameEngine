package main

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"maps"
	"os"
	"path/filepath"
	"slices"
	"testing"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
	"github.com/Impisigmatus/GameEngine/examples/server/internal/decodertest"
	"google.golang.org/protobuf/proto"
)

func FuzzTopdownPacket(f *testing.F) {
	valid := &protocol.Packet{Body: &protocol.Packet_Hello{Hello: &protocol.Hello{Version: version}}}
	frame := decodertest.Frame(f, valid)
	decoded, err := readPacket(bytes.NewReader(frame))
	if err != nil || !proto.Equal(decoded, valid) {
		f.Fatalf("valid frame failed: %v", err)
	}
	for _, malformed := range [][]byte{frame[:len(frame)-1], binary.BigEndian.AppendUint32(nil, maxMessage+1), make([]byte, 4)} {
		if _, err := readPacket(bytes.NewReader(malformed)); err == nil {
			f.Fatal("invalid fixed frame was accepted")
		}
		f.Add(malformed)
	}
	f.Add(frame)
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > maxMessage+4 {
			return
		}
		reader := bytes.NewReader(data)
		if decoded, err := readPacket(reader); err == nil {
			expected := binary.BigEndian.Uint32(data[:4])
			if expected == 0 || expected > maxMessage || len(data)-reader.Len() != int(expected)+4 {
				t.Fatal("invalid frame consumption")
			}
			encoded := decodertest.Frame(t, decoded)
			if len(encoded) > 4 && len(encoded) <= maxMessage+4 {
				restored, err := readPacket(bytes.NewReader(encoded))
				if err != nil || !proto.Equal(decoded, restored) {
					t.Fatalf("packet round trip: %v", err)
				}
			}
		}
	})
}

func FuzzTopdownLevel(f *testing.F) {
	malformed := []byte(`{"version":1,"id":"bad","rows":["S..","..","..."]}`)
	if _, err := parseLevel(mapJSON); err != nil {
		f.Fatal(err)
	}
	if _, err := parseLevel(malformed); err == nil {
		f.Fatal("ragged map accepted")
	}
	f.Add(mapJSON)
	f.Add(malformed)
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > decodertest.JSONLimit {
			return
		}
		if scene, err := parseLevel(data); err == nil {
			if len(scene.spawns) == 0 {
				t.Fatal("missing spawns")
			}
			for _, spawn := range scene.spawns {
				if index := scene.cellAt(spawn); index < 0 || scene.nav.costs[index] == 0 {
					t.Fatal("spawn is not walkable")
				}
			}
		}
	})
}

func FuzzTopdownChanges(f *testing.F) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		f.Fatal(err)
	}
	first := []byte(`{"version":1,"map_id":"courtyard","map_version":1,"opened":["west-lockbox"]}`)
	second := []byte(`{"version":2,"map_id":"courtyard","map_version":1,"opened":[]}`)
	invalid := []byte(`{"version":2,"map_id":"courtyard","map_version":1,"opened":["west-lockbox","west-lockbox"]}`)
	for _, data := range [][]byte{first, second} {
		if _, err := decodeChanges(data, scene); err != nil {
			f.Fatal(err)
		}
		f.Add(data)
	}
	if _, err := decodeChanges(invalid, scene); err == nil {
		f.Fatal("duplicate chest accepted")
	}
	if _, err := decodeChanges(make([]byte, maxSaveBytes+1), scene); err == nil {
		f.Fatal("oversized save accepted")
	}
	f.Add(invalid)
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > maxSaveBytes+1 {
			return
		}
		if saved, err := decodeChanges(data, scene); err == nil {
			encoded, err := json.Marshal(saved)
			if err != nil {
				t.Fatal(err)
			}
			restored, err := decodeChanges(encoded, scene)
			if err != nil || !maps.Equal(saved.Profiles, restored.Profiles) || !slices.Equal(saved.Opened, restored.Opened) || !sameGeneration(saved.Generation, restored.Generation) || saved.Version != restored.Version || saved.MapID != restored.MapID || saved.MapVersion != restored.MapVersion {
				t.Fatalf("changes round trip: %v", err)
			}
		}
	})
}

func TestInvalidChangesDoNotPartiallyUpdateWorld(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(t.TempDir(), "world.json")
	data := []byte(`{"version":2,"map_id":"courtyard","map_version":1,"opened":["west-lockbox","east-lockbox"]}`)
	if err := os.WriteFile(path, data, 0600); err != nil {
		t.Fatal(err)
	}
	opened := map[string]bool{"east-lockbox": true}
	profiles := make(map[string]inventory)
	if err := loadChanges(path, scene, opened, profiles); err == nil {
		t.Fatal("duplicate existing chest accepted")
	}
	if len(opened) != 1 || !opened["east-lockbox"] || len(profiles) != 0 {
		t.Fatal("rejected save changed the world")
	}
}
