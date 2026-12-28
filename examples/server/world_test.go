package main

import (
	"math"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestWorldAppliesHorizontalMovementAndExpiresInput(t *testing.T) {
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	id, snapshots, _ := w.join()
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
	if float64(stopped.GetX()-state.GetX()) >= distance || stopped.GetY() >= state.GetY() {
		t.Fatal("expired input should decelerate without stopping gravity")
	}
	if w.input(id, &protocol.InputCommand{Horizontal: 2}, now) {
		t.Fatal("out-of-range input accepted")
	}
}

func TestWorldJoinAndLeaveAppearInNextSnapshot(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	first, firstSnapshots, _ := w.join()
	second, secondSnapshots, _ := w.join()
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
	useTestLevels(t)
	floor := levels[0].colliders[0]
	wall := levels[0].colliders[2]
	p := player{x: 1.25, y: 0.55}
	for range 40 {
		advancePlayer(&p, levels[0].colliders, tickInterval.Seconds(), 1, level{}, aabb2{}, aabb2{})
	}
	if p.x != wall.minX-playerHalfExtent || p.y != floor.maxY+playerHalfExtent || p.vy != 0 {
		t.Fatalf("player did not settle at wall and floor: %+v", p)
	}
	thin := aabb2{-0.3, -0.35, 0.3, -0.349}
	p = player{y: 0.4, vy: -100}
	advancePlayer(&p, []aabb2{thin}, tickInterval.Seconds(), 0, level{}, aabb2{}, aabb2{})
	if p.y != thin.maxY+playerHalfExtent || p.vy != 0 {
		t.Fatalf("player tunneled through thin platform: %+v", p)
	}
}

func TestAllSpawnSlotsClearScene(t *testing.T) {
	w := world{players: make(map[uint64]*player)}
	for range maxPlayers {
		id, _, _ := w.join()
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
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	id, _, _ := w.join()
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
	advancePlayer(&airborne, []aabb2{ceiling}, tickInterval.Seconds(), 0, level{}, aabb2{}, aabb2{})
	if airborne.y != ceiling.minY-playerHalfExtent || airborne.vy != 0 || airborne.grounded {
		t.Fatalf("ceiling should stop ascent without grounding: %+v", airborne)
	}
}

func TestGroupTransitionAndStaleCommands(t *testing.T) {
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	first, firstSnapshots, _ := w.join()
	second, secondSnapshots, _ := w.join()
	now := time.Now()
	for visit := uint64(0); visit < 2; visit++ {
		scene := w.currentLevel()
		p := w.players[first]
		p.x, p.y = (scene.exit.minX+scene.exit.maxX)/2, scene.exit.minY+playerHalfExtent+0.001
		p.vy = -1
		w.input(second, &protocol.InputCommand{Horizontal: 1, Transition: visit}, now)
		w.advance(now)
		snapshot := (<-firstSnapshots).GetWorldSnapshot()
		other := (<-secondSnapshots).GetWorldSnapshot()
		if snapshot.Tick != other.Tick || snapshot.Transition != other.Transition ||
			snapshot.Scene.Id != other.Scene.Id || len(other.Players) != 2 || snapshot.Transition != visit+1 ||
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
	if w.switchLevel(level{}, []uint64{first, second}) || w.transition != 2 || *w.players[first] != before {
		t.Fatal("invalid scene must preserve current world")
	}
}

func TestTilemapSolidsMatchMergedColliders(t *testing.T) {
	for index, scene := range levels {
		if !scene.valid() {
			t.Fatalf("level %d failed validation", index)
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

func TestFixtureMergesAdjacentTiles(t *testing.T) {
	fixture, err := decodeLevels(testPlatformerExport)
	if err != nil {
		t.Fatal(err)
	}
	for index, scene := range fixture {
		if len(scene.colliders) != 4 {
			t.Fatalf("fixture level %d did not merge its floor, walls and platform: %v", index, scene.colliders)
		}
	}
}

func TestCrouchKeepsFeetAndRequiresHeadroom(t *testing.T) {
	floor, ceiling := aabb2{-1, -0.5, 1, 0}, aabb2{-1, 0.19, 1, 0.4}
	p := player{y: playerHalfExtent}
	p.setCrouch(true, []aabb2{floor})
	if !p.crouched || math.Abs(p.bounds().minY) > contactTolerance {
		t.Fatalf("crouch changed foot position: %+v", p)
	}
	p.setCrouch(false, []aabb2{floor, ceiling})
	if !p.crouched || math.Abs(p.bounds().minY) > contactTolerance {
		t.Fatalf("stood inside a ceiling: %+v", p)
	}
	p.setCrouch(false, []aabb2{floor})
	if p.crouched || math.Abs(p.bounds().minY) > contactTolerance {
		t.Fatalf("could not stand with headroom: %+v", p)
	}
}

func TestSlopeLandingAndTravelInBothDirections(t *testing.T) {
	scene := level{slope: slope2{0, 0, 1, 0.5}}
	p := player{x: 0.5, y: 1, vy: -4}
	dt := tickInterval.Seconds()
	for range 10 {
		advancePlayer(&p, nil, dt, 0, scene, aabb2{}, aabb2{})
	}
	if !p.onSlope || !p.grounded || math.Abs(p.bounds().minY-0.25) > contactTolerance {
		t.Fatalf("did not land on slope: %+v", p)
	}
	advancePlayer(&p, nil, dt, 1, scene, aabb2{}, aabb2{})
	if !p.onSlope || p.x <= 0.5 || p.bounds().minY <= 0.25 {
		t.Fatalf("did not ascend: %+v", p)
	}
	oldY := p.y
	p.vx = 0
	advancePlayer(&p, nil, dt, -1, scene, aabb2{}, aabb2{})
	if !p.onSlope || p.y >= oldY {
		t.Fatalf("did not descend: %+v", p)
	}
}

func TestPlatformCarriesAndJumpDetaches(t *testing.T) {
	previous := aabb2{-0.3, -0.1, 0.3, 0}
	next := aabb2{-0.2, -0.1, 0.4, 0}
	p := player{y: playerHalfExtent, grounded: true, onPlatform: true}
	dt := tickInterval.Seconds()
	advancePlayer(&p, nil, dt, 0, level{}, next, previous)
	if !p.onPlatform || math.Abs(p.x-0.1) > contactTolerance || !p.grounded {
		t.Fatalf("was not carried: %+v", p)
	}
	p.jumpPending = true
	advancePlayer(&p, nil, dt, 0, level{}, next, next)
	if p.onPlatform || p.grounded || p.y <= playerHalfExtent {
		t.Fatalf("did not detach on jump: %+v", p)
	}
	// A platform must stop carrying the rider when a solid face blocks them.
	wall := aabb2{0.16, -0.1, 0.3, 0.5}
	p = player{y: playerHalfExtent, grounded: true, onPlatform: true}
	advancePlayer(&p, []aabb2{wall}, dt, 0, level{}, next, previous)
	if p.bounds().overlaps(wall) || math.Abs(p.x-(wall.minX-playerHalfExtent)) > contactTolerance {
		t.Fatalf("platform pushed the rider through the wall: %+v", p)
	}
}

func TestPlayersStopAtContactAndGroundFrictionSlowsMotion(t *testing.T) {
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	first, _, _ := w.join()
	second, _, _ := w.join()
	p, q := w.players[first], w.players[second]
	p.x, q.x = -0.4, -0.05
	p.y, q.y = -0.75+playerHalfExtent, -0.75+playerHalfExtent
	p.grounded, q.grounded = true, true
	now := time.Now()
	for range 8 {
		w.input(first, &protocol.InputCommand{Horizontal: 1}, now)
		w.input(second, &protocol.InputCommand{Horizontal: -1}, now)
		w.advance(now)
		if p.bounds().overlaps(q.bounds()) {
			t.Fatal("players passed through each other")
		}
	}
	if math.Abs(q.x-p.x-2*playerHalfExtent) > contactTolerance {
		t.Fatal("players did not reach contact")
	}
	p.vx = 1.15
	advancePlayer(p, levels[0].colliders, 0.01, 0, level{}, aabb2{}, aabb2{})
	if p.vx <= 0 || p.vx >= 1.15 {
		t.Fatal("ground friction did not slow the player")
	}
}

func TestZoneReportsOnlyEdges(t *testing.T) {
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	id, snapshots, _ := w.join()
	p := w.players[id]
	scene := w.currentLevel()
	// Place a rider at the end of the route, then jump back out of the zone.
	w.sceneTick = 38
	platform := scene.platform(38)
	p.x, p.y = (platform.minX+platform.maxX)/2, platform.maxY+playerHalfExtent
	p.grounded, p.onPlatform = true, true
	now := time.Now()
	for range 2 {
		w.advance(now)
	}
	events := (<-snapshots).GetWorldSnapshot().GetZoneEvents()
	if len(events) != 1 || !events[0].Entered || events[0].PlayerId != id {
		t.Fatalf("expected one enter edge: %v", events)
	}
	p.x = 0
	w.advance(now)
	events = (<-snapshots).GetWorldSnapshot().GetZoneEvents()
	if len(events) != 2 || events[1].Entered || events[1].Sequence <= events[0].Sequence {
		t.Fatalf("expected one later exit edge: %v", events)
	}
}

func TestZoneEdgesSurviveGroupTransition(t *testing.T) {
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	rider, snapshots, _ := w.join()
	traveller, _, _ := w.join()
	scene := w.currentLevel()
	w.sceneTick = 38
	platform := scene.platform(38)
	p := w.players[rider]
	p.x, p.y = (platform.minX+platform.maxX)/2, platform.maxY+playerHalfExtent
	p.grounded, p.onPlatform = true, true

	q := w.players[traveller]
	q.x, q.y = (scene.exit.minX+scene.exit.maxX)/2, scene.exit.minY+playerHalfExtent
	q.grounded = true
	w.advance(time.Now())
	current := (<-snapshots).GetWorldSnapshot()
	events := current.GetZoneEvents()
	if current.Transition != 1 || len(events) != 2 || !events[0].Entered || events[1].Entered ||
		events[0].PlayerId != rider || events[1].PlayerId != rider ||
		events[0].Transition != 0 || events[1].Transition != 0 {
		t.Fatalf("old-scene enter and exit should survive the transition, got %v", current)
	}
}
