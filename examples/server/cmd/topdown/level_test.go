package main

import (
	_ "embed"
	"encoding/json"
	"math"
	"testing"
	"time"
)

//go:embed movement-cases.json
var casesJSON []byte

func TestMovementFixtures(t *testing.T) {
	l, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name         string
		Start, End   [2]float32
		Input        [2]int32
		Milliseconds int
	}
	if err := json.Unmarshal(casesJSON, &cases); err != nil {
		t.Fatal(err)
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			got := l.move(vec{c.Start[0], c.Start[1]}, c.Input[0], c.Input[1], float32(c.Milliseconds)/1000)
			if math.Abs(float64(got.x-c.End[0])) > 2e-5 || math.Abs(float64(got.y-c.End[1])) > 2e-5 {
				t.Fatalf("got %+v, want %v", got, c.End)
			}
		})
	}
}

func TestSimulationExpiresInputAndKeepsLatestSnapshot(t *testing.T) {
	l, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: l, actors: make(map[uint64]*actor)}
	player := s.join()
	now := time.Now()
	player.x, player.lastInput = 1, now
	before := player.p
	s.step(now)
	moved := player.p
	if moved.x <= before.x {
		t.Fatal("fresh input did not move the actor")
	}
	s.step(now.Add(inputTimeout))
	if player.p != moved || player.x != 0 {
		t.Fatal("stale input moved the actor")
	}
	snapshot := (<-player.snapshots).GetSnapshot()
	if snapshot.GetTick() != 2 || len(snapshot.GetPlayers()) != 1 {
		t.Fatalf("expected latest complete snapshot, got %v", snapshot)
	}
}
