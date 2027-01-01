package main

import (
	"encoding/json"
	"os"
	"slices"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
	"google.golang.org/protobuf/encoding/protowire"
)

func TestRouteFixtures(t *testing.T) {
	data, err := os.ReadFile("route-cases.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name         string
		Rows         []string
		Origin, Goal int
		Reachable    bool
		Min          int `json:"min_waypoints"`
		Max          int `json:"max_waypoints"`
		Forbidden    *int
	}
	if err := json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	for _, fixture := range cases {
		t.Run(fixture.Name, func(t *testing.T) {
			grid := navGrid{width: len(fixture.Rows[0]), height: len(fixture.Rows), minimum: 1}
			for _, row := range fixture.Rows {
				for _, tile := range row {
					cost := byte(1)
					if tile == '#' {
						cost = 0
					} else if tile == '~' {
						cost = 3
					}
					grid.costs = append(grid.costs, cost)
				}
			}
			search := routeSearch{search: newNavSearch(grid, fixture.Origin, fixture.Goal, -1)}
			for range 256 {
				budget := 1
				path, done := search.advance(grid, &budget)
				if !done {
					continue
				}
				if (path != nil) != fixture.Reachable {
					t.Fatalf("route %v", path)
				}
				if path != nil {
					if path[0] != fixture.Origin || path[len(path)-1] != fixture.Goal ||
						len(path) < fixture.Min || fixture.Max > 0 && len(path) > fixture.Max {
						t.Fatalf("route %v", path)
					}
					if fixture.Forbidden != nil {
						for i := 1; i < len(path); i++ {
							if segmentTouches(grid.point(path[i-1]), grid.point(path[i]), grid.point(*fixture.Forbidden)) {
								t.Fatalf("route crossed danger: %v", path)
							}
						}
					}
				}
				return
			}
			t.Fatal("search did not complete")
		})
	}
}

func TestOrdersReplaceCancelRejectAndWaitForChunks(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: scene, actors: make(map[uint64]*actor)}
	p := s.join()
	players := []*actor{p}
	issue := func(sequence uint64, column, row uint32) {
		p.order.queue(&protocol.MoveOrder{Sequence: sequence, Target: &protocol.MoveTarget{Column: column, Row: row}})
	}
	issue(1, 4, 6)
	issue(2, 10, 6)
	issue(1, 6, 6)
	s.acceptOrders(players)
	s.planOrders(players)
	if p.order.sequence != 2 || p.order.target.Column != 10 || p.order.status != protocol.MoveStatus_MOVE_STATUS_MOVING {
		t.Fatalf("replacement not selected: %+v", p.order)
	}
	for i := 0; i < 2; i++ {
		s.moveOrdered(p)
	}
	if p.order.status != protocol.MoveStatus_MOVE_STATUS_WAITING {
		t.Fatalf("expected unloaded waiting: %+v", p.order)
	}
	// Preserve the target when the actor replans from its actual position.
	for i := 0; i < 20; i++ {
		s.moveOrdered(p)
	}
	if p.order.status != protocol.MoveStatus_MOVE_STATUS_PLANNING || p.order.replans != 1 {
		t.Fatalf("expected one replan: %+v", p.order)
	}
	s.planOrders(players)
	s.refreshChunks(players)
	for i := 0; i < 35 && p.order.status != protocol.MoveStatus_MOVE_STATUS_ARRIVED; i++ {
		before := p.p
		s.moveOrdered(p)
		if p.p == before {
			t.Fatal("a completed waypoint must not consume the next tick")
		}
	}
	if p.order.status != protocol.MoveStatus_MOVE_STATUS_ARRIVED {
		t.Fatalf("did not arrive: %+v", p.order)
	}
	issue(3, ^uint32(0), 0)
	s.acceptOrders(players)
	if p.order.status != protocol.MoveStatus_MOVE_STATUS_REJECTED {
		t.Fatal("out-of-bounds target accepted")
	}
	issue(4, 4, 6)
	s.acceptOrders(players)
	p.order.queue(&protocol.MoveOrder{Sequence: 5})
	s.acceptOrders(players)
	if p.order.sequence != 5 || p.order.status != protocol.MoveStatus_MOVE_STATUS_CANCELLED {
		t.Fatal("cancel lost")
	}
}

func TestOrderCopiesOnlyKnownTargetFieldsIntoSnapshot(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: scene, actors: make(map[uint64]*actor)}
	player := s.join()
	target := &protocol.MoveTarget{Column: 4, Row: 6}
	tag := protowire.AppendTag(nil, 99, protowire.BytesType)
	target.ProtoReflect().SetUnknown(protowire.AppendBytes(tag, make([]byte, 30_000)))
	player.order.queue(&protocol.MoveOrder{Sequence: 6, Target: target})
	players := []*actor{player}
	s.acceptOrders(players)
	s.refreshChunks(players)
	snapshot := s.snapshotFor(player, players)
	got := snapshot.Players[0].MoveResult.Target
	if got.Column != 4 || got.Row != 6 || len(got.ProtoReflect().GetUnknown()) != 0 {
		t.Fatal("snapshot must contain only validated coordinates")
	}
}

func TestOrderTickBudget(t *testing.T) {
	if os.Getenv("TOPDOWN_ORDER_BENCH") == "" {
		t.Skip("set TOPDOWN_ORDER_BENCH=1 to measure")
	}
	const size = 64
	costs := make([]byte, size*size)
	for y := range size {
		for x := range size {
			cost := byte(1)
			if x%11 == 0 && x > 0 && y%9 != 4 {
				cost = 0
			}
			if x%11 == 4 && y%5 == 2 {
				cost = 3
			}
			costs[y*size+x] = cost
		}
	}
	grid := navGrid{width: size, height: size, costs: costs, minimum: 1}
	scene := level{width: size, height: size, nav: grid, bounds: box{vec{-8, -8}, vec{8, 8}}}
	s := simulation{level: scene, actors: make(map[uint64]*actor)}
	players := make([]*actor, maxPlayers)
	for i := range players {
		p := &actor{id: uint64(i + 1), p: scene.navCenter(grid.index(navCell{1, i + 1}))}
		players[i] = p
		s.actors[p.id] = p
	}
	samples := make([]time.Duration, 0, 10000)
	for tick := range 11000 {
		for i, player := range players {
			if tick < 1 || player.order.status == protocol.MoveStatus_MOVE_STATUS_ARRIVED ||
				player.order.status == protocol.MoveStatus_MOVE_STATUS_REJECTED {
				col := uint32(62)
				if player.p.x > 0 {
					col = 1
				}
				player.order.queue(&protocol.MoveOrder{Sequence: uint64(tick + 1),
					Target: &protocol.MoveTarget{Column: col, Row: uint32((i+tick)%62 + 1)}})
			}
		}
		started := time.Now()
		s.acceptOrders(players)
		s.planOrders(players)
		s.refreshChunks(players)
		for _, player := range players {
			s.moveOrdered(player)
		}
		elapsed := time.Since(started)
		if s.orderWork > orderBudget {
			t.Fatalf("work %d exceeds budget", s.orderWork)
		}
		if tick >= 1000 {
			samples = append(samples, elapsed)
		}
	}
	slices.Sort(samples)
	t.Logf("32 actors 64×64 at 20 Hz, order work and chunk refresh, p95 %s, p99 %s", samples[9499], samples[9899])
}
