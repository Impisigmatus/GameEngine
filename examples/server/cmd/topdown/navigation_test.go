package main

import (
	_ "embed"
	"encoding/json"
	"slices"
	"strings"
	"testing"
	"time"
)

//go:embed navigation-cases.json
var navigationCases []byte

func TestNavigationFixtures(t *testing.T) {
	var cases []struct {
		Name                 string
		Columns, Start, Goal int
		Rows                 []string
		Blocked              *int
		Path                 []int
	}
	if err := json.Unmarshal(navigationCases, &cases); err != nil {
		t.Fatal(err)
	}
	for _, fixture := range cases {
		t.Run(fixture.Name, func(t *testing.T) {
			grid := navGrid{width: fixture.Columns, height: len(fixture.Rows), minimum: 1}
			for _, row := range fixture.Rows {
				for _, c := range []byte(row) {
					grid.costs = append(grid.costs, c-'0')
				}
			}
			blocked := -1
			if fixture.Blocked != nil {
				blocked = *fixture.Blocked
			}
			search := newNavSearch(grid, fixture.Start, fixture.Goal, blocked)
			for tries := 0; tries < 100; tries++ {
				work := 1
				got, done := search.advance(grid, &work)
				if work < 0 {
					t.Fatal("pop budget exceeded")
				}
				if done {
					if !slices.Equal(got, fixture.Path) {
						t.Fatalf("route = %v, want %v", got, fixture.Path)
					}
					return
				}
			}
			t.Fatal("search did not complete")
		})
	}
}

func TestNPCWaitsThenCrossesActiveDoorway(t *testing.T) {
	l, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: l, actors: make(map[uint64]*actor)}
	player := s.join()
	player.p = l.cellCenter(8, 6)
	stalled := false
	for i := range 40 {
		s.step(time.Unix(0, 0).Add(time.Duration(i) * tickInterval))
		if s.navWork > navigationBudget {
			t.Fatal("shared budget exceeded")
		}
		n := s.npcs[0]
		if n.p.x >= player.p.x {
			t.Fatal("patrol crossed the occupied doorway")
		}
		if n.p.x > l.cellCenter(7, 6).x && n.waiting {
			stalled = true
		}
	}
	if !stalled {
		t.Fatal("NPC did not approach and wait at the doorway")
	}
	player.p = l.cellCenter(8, 5)
	for i := range 40 {
		s.step(time.Unix(3, 0).Add(time.Duration(i) * tickInterval))
		if s.npcs[0].p.x > l.cellCenter(9, 6).x {
			return
		}
	}
	t.Fatal("NPC did not cross after the player moved")
}

func TestPatrolSearchesShareBudgetFairly(t *testing.T) {
	rows := make([]string, 64)
	for row := range rows {
		rows[row] = strings.Repeat(".", 64)
	}
	rows[2] = ".S" + strings.Repeat(".", 62)
	document, err := json.Marshal(map[string]any{
		"version": 1, "id": "budget", "rows": rows,
		"patrols": [][]map[string]int{
			{{"column": 2, "row": 2}, {"column": 62, "row": 62}},
			{{"column": 3, "row": 3}, {"column": 61, "row": 62}},
		},
	})
	if err != nil {
		t.Fatal(err)
	}
	l, err := parseLevel(document)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: l, actors: make(map[uint64]*actor)}
	s.join()
	s.step(time.Unix(0, 0))
	if s.navWork != navigationBudget {
		t.Fatalf("used %d queue pops, want %d", s.navWork, navigationBudget)
	}
	for i, npc := range s.npcs {
		if npc.search == nil {
			t.Fatalf("NPC %d should continue next tick", i)
		}
		if len(npc.search.open) < 3 {
			t.Fatalf("NPC %d did not expand its frontier", i)
		}
	}
}

func BenchmarkPatrolTick(b *testing.B) {
	for _, scenario := range []struct {
		name           string
		simulationRate int
	}{
		{"1x", 1},
		{"4x", 4},
	} {
		b.Run(scenario.name, func(b *testing.B) {
			benchmarkPatrolTick(b, scenario.simulationRate)
		})
	}
}

func benchmarkPatrolTick(b *testing.B, simulationRate int) {
	l, err := parseLevel(mapJSON)
	if err != nil {
		b.Fatal(err)
	}
	s := simulation{
		level: l, actors: make(map[uint64]*actor),
		rates: worldRates{clock: 60, simulation: simulationRate},
	}
	first, second := s.join(), s.join()
	// Players activate the patrol chunks without occupying the same chunks.
	first.p = l.cellCenter(6, 10)
	second.p = l.cellCenter(17, 7)
	samples := make([]time.Duration, 0, min(b.N, 100000))
	var work, maxWork int
	now := time.Unix(0, 0)
	b.ResetTimer()
	for range b.N {
		start := time.Now()
		s.step(now)
		if len(samples) < cap(samples) {
			samples = append(samples, time.Since(start))
		}
		work += s.navWork
		maxWork = max(maxWork, s.navWork)
		now = now.Add(tickInterval)
	}
	b.StopTimer()
	slices.Sort(samples)
	b.ReportMetric(float64(samples[(len(samples)-1)*95/100].Nanoseconds()), "p95-tick-ns")
	b.ReportMetric(float64(samples[(len(samples)-1)*99/100].Nanoseconds()), "p99-tick-ns")
	b.ReportMetric(float64(work)/float64(b.N), "queue-pops/tick")
	b.ReportMetric(float64(maxWork), "max-queue-pops/tick")
}

func TestPatrolRequiresBothCoordinates(t *testing.T) {
	_, err := parseLevel([]byte(`{"version":1,"id":"patrol","rows":["S..","...","..."],"patrols":[[{"row":0},{"column":1,"row":1}]]}`))
	if err == nil {
		t.Fatal("missing patrol column must not default to zero")
	}
}
