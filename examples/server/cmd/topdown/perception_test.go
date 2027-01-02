package main

import (
	"encoding/json"
	"os"
	"slices"
	"strings"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

func readPerceptionFixture(t *testing.T, name string, result any) {
	t.Helper()
	data, err := os.ReadFile("../../../../integration/proto/" + name + ".json")
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(data, result); err != nil {
		t.Fatal(err)
	}
}

func TestSharedPerceptionRays(t *testing.T) {
	var cases []struct {
		Start, End [2]float32
		Walls      [][2]int
		Budget     int
		Result     string
	}
	readPerceptionFixture(t, "perception-rays", &cases)
	for _, fixture := range cases {
		result := traceGrid(vec{fixture.Start[0], fixture.Start[1]}, vec{fixture.End[0], fixture.End[1]},
			fixture.Budget, func(x, y int) bool { return slices.Contains(fixture.Walls, [2]int{x, y}) })
		want := [...]string{"unknown", "blocked", "clear"}[result]
		if want != fixture.Result {
			t.Fatalf("%v to %v: got %s, want %s", fixture.Start, fixture.End, want, fixture.Result)
		}
	}
}

func TestSharedPerceptionCones(t *testing.T) {
	var cases []struct {
		Target  [2]float32
		Visible bool
	}
	readPerceptionFixture(t, "perception-cones", &cases)
	var sense sense
	for _, fixture := range cases {
		if got := sense.inCone(vec{}, vec{fixture.Target[0], fixture.Target[1]}); got != fixture.Visible {
			t.Fatalf("target %v: got %t, want %t", fixture.Target, got, fixture.Visible)
		}
	}
}

func TestSharedPerceptionMemoryAndHearing(t *testing.T) {
	var cases []struct {
		Tick               uint64
		Observation, State string
		Point, Known       *[2]float32
	}
	readPerceptionFixture(t, "perception-memory", &cases)
	var memory sense
	for _, fixture := range cases {
		check := observation{}
		switch fixture.Observation {
		case "seen":
			check = observation{sightClear, &actor{id: 1, p: vec{fixture.Point[0], fixture.Point[1]}}}
		case "occluded":
			check.result = sightBlocked
		case "skipped":
			check.result = sightUnknown
		default:
			t.Fatal("unknown observation")
		}
		memory.observe(fixture.Tick, check)
		if strings.ToLower(strings.TrimPrefix(memory.phase.String(), "AWARENESS_")) != fixture.State {
			t.Fatalf("tick %d: unexpected phase %v", fixture.Tick, memory.phase)
		}
		wire := (&npc{sense: memory}).snapshot(1)
		if fixture.Known == nil && wire.LastKnown != nil ||
			fixture.Known != nil && (wire.LastKnown == nil || wire.LastKnown.X != fixture.Known[0] || wire.LastKnown.Y != fixture.Known[1]) {
			t.Fatalf("tick %d: unexpected last-known %v", fixture.Tick, wire.LastKnown)
		}
	}
	memory = sense{}
	memory.listen(63, vec{}, []footstep{{position: vec{-0.5, 0}}})
	if memory.direction() != (vec{-1, 0}) || memory.phase != protocol.Awareness_AWARENESS_IDLE || memory.heardAt != 63 {
		t.Fatal("sound should turn the patrol without visual confirmation")
	}
	memory.listen(75, vec{}, nil)
	if memory.heardAt != 0 {
		t.Fatal("sound marker did not expire")
	}
}

func stressPerception(t *testing.T) *simulation {
	t.Helper()
	rows := make([]string, 64)
	for row := range rows {
		rows[row] = strings.Repeat(".", 34) + "#" + strings.Repeat(".", 29)
	}
	rows[32] = strings.Repeat(".", 34) + "#..S" + strings.Repeat(".", 26)
	document, err := json.Marshal(map[string]any{"version": 1, "id": "perception", "rows": rows})
	if err != nil {
		t.Fatal(err)
	}
	l, err := parseLevel(document)
	if err != nil {
		t.Fatal(err)
	}
	s := &simulation{level: l, actors: make(map[uint64]*actor), npcs: make([]npc, 16), night: true,
		clock: worldClock{units: 12 * secondsPerHour * wallTicksPerSecond}}
	for i := range s.npcs {
		s.npcs[i] = npc{p: l.cellCenter(32, 32), waiting: true, resting: true}
	}
	for range maxPlayers {
		s.join()
	}
	s.refreshChunks(s.orderedActors())
	return s
}

func TestPerceptionBudgetDoesNotStarveLastPatrol(t *testing.T) {
	s := stressPerception(t)
	players := s.orderedActors()
	// The first 15 patrols see a wall. Move only the last patrol to the
	// far side and require the round-robin cursor to reach it.
	s.npcs[15].p = s.level.cellCenter(35, 32)
	first := 0
	for tick := 1; tick <= 32; tick++ {
		s.tick = uint64(tick)
		s.perceive(players, nil)
		if s.sightWork > sightBudget {
			t.Fatal("ray budget exceeded")
		}
		if s.npcs[15].sense.phase == protocol.Awareness_AWARENESS_DETECTED {
			first = tick
			break
		}
	}
	if first == 0 {
		t.Fatal("last patrol starved behind occluded candidates")
	}
	t.Logf("last patrol confirmed after %d ticks", first)
}

func TestPerceptionTiming(t *testing.T) {
	if os.Getenv("TOPDOWN_PERCEPTION_TIMING") != "1" {
		t.Skip("set TOPDOWN_PERCEPTION_TIMING=1")
	}
	const warmup, count = 1000, 10000
	measure := func(full bool) {
		s := stressPerception(t)
		players := s.orderedActors()
		samples := make([]time.Duration, 0, count)
		now := time.Unix(0, 0)
		for index := range warmup + count {
			start := time.Now()
			if full {
				s.step(now)
				now = now.Add(tickInterval)
			} else {
				s.tick++
				s.perceive(players, nil)
			}
			elapsed := time.Since(start)
			if s.sightWork != sightBudget {
				t.Fatalf("used %d rays instead of %d", s.sightWork, sightBudget)
			}
			if index >= warmup {
				samples = append(samples, elapsed)
			}
		}
		slices.Sort(samples)
		t.Logf("full=%t rays=%d p95=%s p99=%s", full, sightBudget, samples[count*95/100-1], samples[count*99/100-1])
	}
	measure(false)
	measure(true)
}

func TestPerceptionMarkersRespectViewerChunks(t *testing.T) {
	l, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	hidden := l.cellCenter(9, 9)
	s := simulation{level: l, npcs: []npc{
		{p: l.cellCenter(9, 6), sense: sense{phase: protocol.Awareness_AWARENESS_DETECTED, known: hidden, heard: hidden, heardAt: 1}},
	}}
	visible := map[chunkCoord]bool{{0, 0}: true, {1, 0}: true}
	restricted := s.visibleNPCs(visible)
	if len(restricted) != 1 || restricted[0].LastKnown != nil || restricted[0].HeardAt != nil ||
		restricted[0].Awareness != protocol.Awareness_AWARENESS_DETECTED {
		t.Fatalf("unexpected restricted snapshot: %v", restricted)
	}
	visible[chunkCoord{1, 1}] = true
	full := s.visibleNPCs(visible)[0]
	if full.LastKnown == nil || full.HeardAt == nil {
		t.Fatal("missing visible markers")
	}
}

func TestHearingTurnsPatrolThroughNextVisualCheck(t *testing.T) {
	var sense sense
	sense.listen(1, vec{}, []footstep{{position: vec{-0.5, 0}}})
	sense.face(1, 0)
	sense.listen(2, vec{}, nil)
	if !sense.inCone(vec{}, vec{-0.5, 0}) || sense.inCone(vec{}, vec{0.5, 0}) {
		t.Fatal("motion changed the temporary gaze")
	}
	sense.listen(13, vec{}, nil)
	if !sense.inCone(vec{}, vec{0.5, 0}) {
		t.Fatal("gaze did not return to movement")
	}
}
