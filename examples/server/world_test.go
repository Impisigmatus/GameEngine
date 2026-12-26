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

func TestJumpSequenceAndCeiling(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	id, _ := w.join()
	p := w.players[id]
	now := time.Now()
	for range 30 {
		w.advance(now)
	}
	floor := p.y
	if !p.grounded {
		t.Fatal("expected grounded spawn after falling")
	}
	// Repeated input samples between server ticks must preserve a short press.
	for range 3 {
		w.input(id, &protocol.InputCommand{JumpSequence: 1}, now)
	}
	w.advance(now)
	if p.y <= floor || p.grounded {
		t.Fatal("jump did not leave the floor")
	}
	rising := p.vy
	w.input(id, &protocol.InputCommand{JumpSequence: 2}, now)
	w.advance(now)
	if p.vy >= rising {
		t.Fatal("airborne jump changed vertical velocity")
	}
	for range 40 {
		w.input(id, &protocol.InputCommand{JumpSequence: 2}, now)
		w.advance(now)
	}
	if p.y != floor || !p.grounded {
		t.Fatal("replayed jump after landing")
	}
	ceiling := aabb2{-1, 0.2, 1, 0.25}
	airborne := player{vy: jumpSpeed}
	advancePlayer(&airborne, []aabb2{ceiling}, tickInterval.Seconds(), 0)
	if airborne.y != ceiling.minY-playerHalfExtent || airborne.vy != 0 || airborne.grounded {
		t.Fatalf("ceiling should stop ascent without grounding: %+v", airborne)
	}
}

func TestGroupTransitionAndStaleCommands(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	first, firstSnapshots := w.join()
	second, secondSnapshots := w.join()
	now := time.Now()
	for visit := uint64(0); visit < 2; visit++ {
		scene := w.currentLevel()
		p := w.players[first]
		p.x, p.y = (scene.exit.minX+scene.exit.maxX)/2, scene.exit.minY+playerHalfExtent+0.001
		p.vy = -1
		w.input(second, &protocol.InputCommand{Horizontal: 1, Transition: visit}, now)
		w.advance(now)
		snapshot := (<-firstSnapshots).GetWorldSnapshot()
		if snapshot != (<-secondSnapshots).GetWorldSnapshot() || snapshot.Transition != visit+1 ||
			snapshot.Scene.Id != uint32(2-visit) || len(snapshot.Players) != 2 {
			t.Fatalf("inconsistent transition: %v", snapshot)
		}
		for _, id := range []uint64{first, second} {
			p := w.players[id]
			x, y := w.currentLevel().spawn(p.slot)
			if p.x != x || p.y != y || p.vy != 0 || p.horizontal != 0 || p.grounded {
				t.Fatalf("player %d not reset: %+v", id, p)
			}
		}
		w.input(first, &protocol.InputCommand{Horizontal: -1, JumpSequence: 5, Transition: visit}, now)
		if p.horizontal != 0 || p.jumpPending {
			t.Fatal("accepted input from previous visit")
		}
	}
	before := *w.players[first]
	if w.switchLevel(level{}) || w.transition != 2 || *w.players[first] != before {
		t.Fatal("invalid scene must preserve current world")
	}
}

func TestTilemapSolidsMatchMergedColliders(t *testing.T) {
	for index, scene := range levels {
		if !scene.valid() {
			t.Fatalf("level %d failed validation", index)
		}
		if len(scene.colliders) != 4 {
			t.Fatalf("level %d did not merge its floor, walls and platform: %v", index, scene.colliders)
		}
		wire := scene.geometry(uint32(index + 1)).GetTilemap()
		for row := range mapRows {
			for column := range mapColumns {
				cell := tileRect{column, row, column + 1, row + 1}.bounds()
				x, y := (cell.minX+cell.maxX)/2, (cell.minY+cell.maxY)/2
				covered := 0
				for _, box := range scene.colliders {
					if x > box.minX && x < box.maxX && y > box.minY && y < box.maxY {
						covered++
					}
				}
				solid := wire.Layers[1].Cells[row*mapColumns+column] != 0
				if solid != (covered == 1) || covered > 1 {
					t.Fatalf("level %d cell (%d,%d) solid=%t covered=%d", index, column, row, solid, covered)
				}
			}
		}
	}
}
