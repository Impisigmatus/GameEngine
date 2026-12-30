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
		badVersion := strings.Replace(encoded.String(), `"version":3`, `"version":4`, 1)
		if _, err := replay(strings.NewReader(badVersion)); err == nil {
			t.Fatal("expected incompatible version to fail")
		}
		if _, err := replay(strings.NewReader(encoded.String()[:encoded.Len()/10])); err == nil {
			t.Fatal("expected truncated trace to fail")
		}
	}
}

func TestReplayCarriesPracticeTargetBetweenPlayers(t *testing.T) {
	sim := world{players: make(map[uint64]*player)}
	first, _, _ := sim.join()
	second, _, _ := sim.join()
	if first == 0 || second == 0 {
		t.Fatal("expected two practice players")
	}
	sim.players[first].x, sim.players[first].y = -0.3, -0.26
	trace := traceWriter{hz: 20}
	now := time.Unix(1, 0)
	sim.input(first, &protocol.InputCommand{Sequence: 1, AttackSequence: 1}, now)
	sim.advanceTimed(now, 20, &trace, 1)
	if trace.records[0].Step.TargetAfter.Health != 2 || trace.records[1].Step.TargetBefore.Health != 2 {
		t.Fatal("expected both records to observe the hit")
	}

	var encoded bytes.Buffer
	if err := trace.write(&encoded); err != nil {
		t.Fatal(err)
	}
	if count, err := replay(bytes.NewReader(encoded.Bytes())); err != nil || count != 2 {
		t.Fatalf("replayed %d: %v", count, err)
	}

	trace.records[1].Step.TargetBefore.Health = practiceHealth
	trace.records[1].Step.TargetAfter.Health = practiceHealth
	encoded.Reset()
	if err := trace.write(&encoded); err != nil {
		t.Fatal(err)
	}
	if _, err := replay(bytes.NewReader(encoded.Bytes())); err == nil || !strings.Contains(err.Error(), "pre-step practice target") {
		t.Fatalf("expected discontinuity to fail: %v", err)
	}
}
