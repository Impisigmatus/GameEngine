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
	for row := range (l.height + chunkSize - 1) / chunkSize {
		for column := range (l.width + chunkSize - 1) / chunkSize {
			l.walls = append(l.walls, l.loadChunk(chunkCoord{column, row}).walls...)
		}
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

func TestChunkUnionBudgetAndChestStateAcrossUnload(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: scene, actors: make(map[uint64]*actor)}
	first, second := s.join(), s.join()
	first.p = scene.cellCenter(3, 6)
	second.p = scene.cellCenter(20, 9)
	s.refreshChunks(s.orderedActors())
	if len(s.active) != chunkLoadsPerTick || s.active[chunkCoord{0, 0}] == nil || s.active[chunkCoord{2, 1}] == nil {
		t.Fatalf("budget or current chunk priority broken: %v", s.active)
	}
	s.refreshChunks(s.orderedActors())
	if len(s.active) != 6 {
		t.Fatalf("expected union of distant areas, got %d chunks", len(s.active))
	}
	s.openNearby(first)
	if !s.opened["west-lockbox"] || s.opened["east-lockbox"] {
		t.Fatalf("unexpected opened chests: %v", s.opened)
	}
	first.p = scene.cellCenter(19, 9)
	s.refreshChunks(s.orderedActors())
	if s.active[chunkCoord{0, 0}] != nil {
		t.Fatal("abandoned chunk not released")
	}
	first.p = scene.cellCenter(3, 6)
	s.refreshChunks(s.orderedActors())
	chests := s.snapshotFor(first, s.orderedActors()).GetChunks()[0].GetChests()
	if len(chests) != 1 || !chests[0].GetOpened() {
		t.Fatalf("opened chest did not survive eviction: %v", chests)
	}
}

func TestWorldChangesPersistAndRejectWrongMapVersion(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	saves, opened, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	opened["west-lockbox"] = true
	saves.enqueue(opened, nil)
	saves.close()
	saves, restored, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	saves.close()
	if !restored["west-lockbox"] {
		t.Fatal("opened chest missing after restart")
	}
	scene.version++
	if saves, _, err := openWorldSaves(dir, scene); err == nil {
		saves.close()
		t.Fatal("save from a different map version was accepted")
	}
}

func TestMapRejectsTwoChestsOnOneCell(t *testing.T) {
	document := []byte(`{"version":1,"id":"test","rows":["###","#S#","###"],"chests":[{"id":"a","column":1,"row":1},{"id":"b","column":1,"row":1}]}`)
	if _, err := parseLevel(document); err == nil {
		t.Fatal("duplicate chest cell accepted")
	}
}
