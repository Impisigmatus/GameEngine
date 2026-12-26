package main

import (
	"math"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestWorldAppliesHorizontalMovementAndExpiresInput(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	id, snapshots := w.join()
	now := time.Now()
	start := *w.players[id]
	if !w.input(id, &protocol.InputCommand{Horizontal: 1}, now) {
		t.Fatal("valid input rejected")
	}
	w.advance(now.Add(tickInterval))
	snapshot := (<-snapshots).GetWorldSnapshot()
	state := snapshot.GetPlayers()[0]
	distance := float64(state.GetX()) - start.x
	if snapshot.GetTick() != 1 || math.Abs(distance-tickInterval.Seconds()) > 1e-6 {
		t.Fatalf("tick %d moved %.8f units", snapshot.GetTick(), distance)
	}
	w.advance(now.Add(inputTimeout))
	stopped := (<-snapshots).GetWorldSnapshot().GetPlayers()[0]
	if stopped.GetX() != state.GetX() || stopped.GetY() >= state.GetY() {
		t.Fatal("expired input should stop horizontal movement without stopping gravity")
	}
	if w.input(id, &protocol.InputCommand{Horizontal: 2}, now) {
		t.Fatal("out-of-range input accepted")
	}
}

func TestWorldJoinAndLeaveAppearInNextSnapshot(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	first, firstSnapshots := w.join()
	second, secondSnapshots := w.join()
	if first == 0 || second == 0 || first == second {
		t.Fatalf("invalid player ids: %d, %d", first, second)
	}
	w.advance(time.Now())
	if len((<-secondSnapshots).GetWorldSnapshot().GetPlayers()) != 2 {
		t.Fatal("late client did not receive the full world")
	}
	w.leave(second)
	w.advance(time.Now())
	players := (<-firstSnapshots).GetWorldSnapshot().GetPlayers()
	if len(players) != 1 || players[0].GetId() != first {
		t.Fatal("latest snapshot still includes the removed player")
	}
}

func TestPlayerStopsAtFloorWallAndThinPlatform(t *testing.T) {
	floor := levels[0].colliders[0]
	wall := levels[0].colliders[2]
	p := player{x: 1.25, y: 0.55}
	for range 40 {
		advancePlayer(&p, levels[0].colliders, tickInterval.Seconds(), 1)
	}
	if p.x != wall.minX-playerHalfExtent || p.y != floor.maxY+playerHalfExtent || p.vy != 0 {
		t.Fatalf("player did not settle at wall and floor: %+v", p)
	}
	thin := aabb2{-0.3, -0.35, 0.3, -0.349}
	p = player{y: 0.4, vy: -100}
	advancePlayer(&p, []aabb2{thin}, tickInterval.Seconds(), 0)
	if p.y != thin.maxY+playerHalfExtent || p.vy != 0 {
		t.Fatalf("player tunneled through thin platform: %+v", p)
	}
}

func TestAllSpawnSlotsClearScene(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	for range maxPlayers {
		id, _ := w.join()
		if id == 0 {
			t.Fatal("expected an available slot")
		}
		p := w.players[id]
		for _, box := range levels[0].colliders {
			if p.x > box.minX-playerHalfExtent && p.x < box.maxX+playerHalfExtent &&
				p.y > box.minY-playerHalfExtent && p.y < box.maxY+playerHalfExtent {
				t.Fatalf("spawn %d overlaps collider %+v", p.slot, box)
			}
		}
	}
}
