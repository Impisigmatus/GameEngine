package main

import (
	"bytes"
	"encoding/binary"
	"encoding/json"
	"testing"

	"github.com/Impisigmatus/GameEngine/examples/server/internal/decodertest"
	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

func FuzzPlatformerPacket(f *testing.F) {
	valid := &protocol.Packet{Body: &protocol.Packet_Hello{Hello: &protocol.Hello{ProtocolVersion: protocolVersion}}}
	frame := decodertest.Frame(f, valid)
	partial := frame[:len(frame)-1]
	oversized := binary.BigEndian.AppendUint32(nil, maxMessageSize+1)
	decoded, err := readPacket(bytes.NewReader(frame))
	if err != nil || !proto.Equal(decoded, valid) {
		f.Fatalf("valid frame failed: %v", err)
	}
	for _, malformed := range [][]byte{partial, oversized, make([]byte, 4)} {
		if _, err := readPacket(bytes.NewReader(malformed)); err == nil {
			f.Fatal("invalid fixed frame was accepted")
		}
		f.Add(malformed)
	}
	f.Add(frame)
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > maxMessageSize+4 {
			return
		}
		reader := bytes.NewReader(data)
		if decoded, err := readPacket(reader); err == nil {
			expected := binary.BigEndian.Uint32(data[:4])
			if expected == 0 || expected > maxMessageSize || len(data)-reader.Len() != int(expected)+4 {
				t.Fatal("invalid frame consumption")
			}
			encoded := decodertest.Frame(t, decoded)
			if len(encoded) > 4 && len(encoded) <= maxMessageSize+4 {
				restored, err := readPacket(bytes.NewReader(encoded))
				if err != nil || !proto.Equal(decoded, restored) {
					t.Fatalf("packet round trip: %v", err)
				}
			}
		}
	})
}

func FuzzPlatformerLevels(f *testing.F) {
	malformed := []byte(`{"version":1,"levels":[]}`)
	if _, err := decodeLevels(platformerLevels); err != nil {
		f.Fatal(err)
	}
	if _, err := decodeLevels(malformed); err == nil {
		f.Fatal("missing levels accepted")
	}
	f.Add(platformerLevels)
	f.Add(malformed)
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > decodertest.JSONLimit {
			return
		}
		if parsed, err := decodeLevels(data); err == nil {
			for _, level := range parsed {
				if !level.valid() {
					t.Fatal("decoded invalid level")
				}
			}
		}
	})
}

func FuzzPlatformerProgress(f *testing.F) {
	valid := []byte(`{"version":1,"level":1,"checkpoint":0}`)
	malformed := []byte(`{"version":2,"level":1,"checkpoint":0}`)
	if _, err := decodeProgress(valid); err != nil {
		f.Fatal(err)
	}
	for _, data := range [][]byte{malformed, make([]byte, maxSaveBytes+1)} {
		if _, err := decodeProgress(data); err == nil {
			f.Fatal("invalid progress accepted")
		}
		f.Add(data)
	}
	f.Add(valid)
	f.Fuzz(func(t *testing.T, data []byte) {
		if len(data) > maxSaveBytes+1 {
			return
		}
		if progress, err := decodeProgress(data); err == nil {
			encoded, err := json.Marshal(progress)
			if err != nil {
				t.Fatal(err)
			}
			restored, err := decodeProgress(encoded)
			if err != nil || restored != progress {
				t.Fatalf("progress round trip: %v", err)
			}
		}
	})
}
