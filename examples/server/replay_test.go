package main

import (
	"bytes"
	"strings"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestReplayRoundTripAndDivergence(t *testing.T) {
	useTestLevels(t)
	for _, hz := range []uint64{20, 60} {
		sim := world{players: make(map[uint64]*player)}
		id, snapshots, _ := sim.join()
		sim.players[id].y = respawnY - .1
		trace := traceWriter{hz: hz}
		start := time.Unix(1, 0)
		sim.input(id, &protocol.InputCommand{Sequence: 1, Horizontal: 1}, start)
		snapshotCount := 0
		for i := uint64(0); i < hz; i++ {
			sim.advanceTimed(start.Add(time.Duration(i)*time.Second/time.Duration(hz)), hz, &trace, 1)
			select {
			case <-snapshots:
				snapshotCount++
			default:
			}
		}
		if trace.records[0].Step.After.RespawnEpoch != 1 {
			t.Fatal("expected trace to record a respawn")
		}
		if snapshotCount != 20 {
			t.Fatalf("%d Hz delivered %d snapshots", hz, snapshotCount)
		}
		var encoded bytes.Buffer
		if err := trace.write(&encoded); err != nil {
			t.Fatal(err)
		}
		if count, err := replay(bytes.NewReader(encoded.Bytes())); err != nil || count != int(hz) {
			t.Fatalf("%d Hz replayed %d: %v", hz, count, err)
		}
		trace.records[1].Step.Before.X += 0.1
		encoded.Reset()
		if err := trace.write(&encoded); err != nil {
			t.Fatal(err)
		}
		if _, err := replay(bytes.NewReader(encoded.Bytes())); err == nil || !strings.Contains(err.Error(), "pre-step checkpoint") {
			t.Fatalf("expected discontinuity in a player chain: %v", err)
		}
		trace.records[1].Step.Before.X = trace.records[0].Step.After.X
		trace.records[1].Step.After.Y += 0.1
		encoded.Reset()
		if err := trace.write(&encoded); err != nil {
			t.Fatal(err)
		}
		if _, err := replay(bytes.NewReader(encoded.Bytes())); err == nil || !strings.Contains(err.Error(), "tick 2") {
			t.Fatalf("expected divergence at second tick: %v", err)
		}
		badVersion := strings.Replace(encoded.String(), `"version":2`, `"version":3`, 1)
		if _, err := replay(strings.NewReader(badVersion)); err == nil {
			t.Fatal("expected incompatible version to fail")
		}
		if _, err := replay(strings.NewReader(encoded.String()[:encoded.Len()/10])); err == nil {
			t.Fatal("expected truncated trace to fail")
		}
	}
}
