package main

import (
	"math"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestWorldNormalizesMovementAndExpiresInput(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	id, snapshots := w.join()
	now := time.Now()
	start := *w.players[id]
	if !w.input(id, &protocol.InputCommand{Horizontal: 1, Vertical: 1}, now) {
		t.Fatal("valid diagonal input rejected")
	}
	w.advance(now.Add(tickInterval))
	snapshot := (<-snapshots).GetWorldSnapshot()
	state := snapshot.GetPlayers()[0]
	distance := math.Hypot(float64(state.GetX())-start.x, float64(state.GetY())-start.y)
	if snapshot.GetTick() != 1 || math.Abs(distance-tickInterval.Seconds()) > 1e-6 {
		t.Fatalf("tick %d moved %.8f units", snapshot.GetTick(), distance)
	}
	w.advance(now.Add(inputTimeout))
	stopped := (<-snapshots).GetWorldSnapshot().GetPlayers()[0]
	if stopped.GetX() != state.GetX() || stopped.GetY() != state.GetY() {
		t.Fatal("old input kept moving the player")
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
