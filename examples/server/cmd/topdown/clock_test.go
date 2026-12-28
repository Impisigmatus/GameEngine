package main

import (
	_ "embed"
	"encoding/json"
	"testing"
	"time"
)

//go:embed clock-cases.json
var clockCases []byte

func TestWorldClockFixtures(t *testing.T) {
	var cases []struct {
		Rate        uint32
		Ticks       int
		Day         uint64
		SecondOfDay uint32 `json:"second_of_day"`
		Night       bool
	}
	if err := json.Unmarshal(clockCases, &cases); err != nil {
		t.Fatal(err)
	}
	for _, fixture := range cases {
		var clock worldClock
		for range fixture.Ticks {
			clock.advance(fixture.Rate)
		}
		got := clock.reading()
		if got.Day != fixture.Day || got.SecondOfDay != fixture.SecondOfDay || clock.night() != fixture.Night {
			t.Errorf("rate %d after %d ticks: got %v night=%t", fixture.Rate, fixture.Ticks, got, clock.night())
		}
	}
}

func TestClockAndSimulationRatesAreIndependent(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	now := time.Unix(0, 0)
	run := func(clockRate uint32, simRate, outerTicks int) (vec, uint64, uint32) {
		s := simulation{level: scene, actors: make(map[uint64]*actor), rates: worldRates{clockRate, simRate}}
		player := s.join()
		player.x, player.lastInput = 1, now
		for step := range outerTicks {
			s.step(now.Add(time.Duration(step) * tickInterval))
		}
		snapshot := (<-player.snapshots).GetSnapshot()
		if s.navWork > navigationBudget {
			t.Fatal("simulation exceeded its per-wall-tick navigation budget")
		}
		return player.p, snapshot.Tick, snapshot.Clock.SecondOfDay
	}
	normal, _, normalTime := run(60, 1, 1)
	fasterClock, _, fastTime := run(3600, 1, 1)
	fasterSimulation, tick, simTime := run(60, 4, 1)
	fourTicks, _, _ := run(60, 1, 4)
	if normal != fasterClock || normalTime == fastTime {
		t.Fatalf("clock rate changed movement or failed to change time: %v vs %v", normal, fasterClock)
	}
	if fasterSimulation != fourTicks || fasterSimulation == normal || simTime != normalTime || tick != 1 {
		t.Fatalf("4x expected four movement steps and one wall tick: position=%v want=%v tick=%d time=%d", fasterSimulation, fourTicks, tick, simTime)
	}
}

func TestNightPatrolReturnsAndResumesAtDawn(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: scene, actors: make(map[uint64]*actor), rates: worldRates{1, 1}}
	player := s.join()
	player.p = scene.cellCenter(8, 5)
	now := time.Unix(0, 0)
	for range 24 {
		s.step(now)
	}
	n := &s.npcs[0]
	home := scene.navCenter(n.patrol[0])
	if n.p == home {
		t.Fatal("expected patrol to have left home")
	}
	s.clock.units = uint64(10*secondsPerHour*wallTicksPerSecond - 1)
	for range 100 {
		s.step(now)
	}
	if !n.resting || !n.waiting || abs32(n.p.x-home.x) > 1e-5 || abs32(n.p.y-home.y) > 1e-5 {
		t.Fatalf("expected NPC to rest at home, got %+v", n)
	}
	s.clock.units = uint64(22*secondsPerHour*wallTicksPerSecond - 1)
	for range 24 {
		s.step(now)
	}
	if n.resting || n.p == home {
		t.Fatalf("expected patrol to leave home at dawn, got %+v", n)
	}
}
