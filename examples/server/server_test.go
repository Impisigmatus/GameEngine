package main

import (
	"bytes"
	"errors"
	"io"
	"testing"
)

func TestReadPacketRejectsInvalidLengths(t *testing.T) {
	for name, frame := range map[string][]byte{
		"empty":     {0, 0, 0, 0},
		"oversized": {0, 1, 0, 1},
		"partial":   {0, 0, 0, 1},
		"header":    {0, 0},
	} {
		t.Run(name, func(t *testing.T) {
			packet, err := readPacket(bytes.NewReader(frame))
			if err == nil || packet != nil {
				t.Fatalf("readPacket got (%v, %v)", packet, err)
			}
			if name == "partial" || name == "header" {
				if !errors.Is(err, io.ErrUnexpectedEOF) {
					t.Fatalf("expected truncated frame error, got %v", err)
				}
			}
		})
	}
}
