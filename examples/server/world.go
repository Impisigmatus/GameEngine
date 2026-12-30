package main

import (
	"sort"
	"sync"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

const (
	tickInterval = 50 * time.Millisecond
	inputTimeout = 250 * time.Millisecond
	maxPlayers   = 16
	respawnY     = -1.05
)

type player struct {
	x, y                  float64
	horizontal            int32
	vx, vy                float64
	crouched, wantsCrouch bool
	onSlope, onPlatform   bool
	inZone                bool
	grounded, jumpPending bool
	walking               bool
	jumpSequence          uint64
	attackSequence        uint64
	acknowledgedAttack    uint64
	vertical              int32
	movement              characterAssist
	inputSequence         uint64
	acknowledgedInput     uint64
	lastInput             time.Time
	slot                  int
	character             uint32
	snapshots             chan *protocol.Packet
	respawnEpoch          uint64
	traceReset            bool
}

type world struct {
	mu           sync.Mutex
	players      map[uint64]*player
	nextID       uint64
	tick         uint64
	transition   uint64
	sceneTick    uint64
	zoneSequence uint64
	zoneEvents   []*protocol.ZoneEvent
	checkpoint   int
	practice     practiceState
}

func (w *world) join() (uint64, <-chan *protocol.Packet, uint64) {
	return w.joinPlayer(0, 0)
}

func (w *world) joinPlayer(id uint64, character uint32) (uint64, <-chan *protocol.Packet, uint64) {
	w.mu.Lock()
	defer w.mu.Unlock()
	return w.joinPlayerLocked(id, character)
}

func (w *world) joinPlayerLocked(id uint64, character uint32) (uint64, <-chan *protocol.Packet, uint64) {
	if id != 0 && w.players[id] != nil {
		return 0, nil, 0
	}
	var occupied [maxPlayers]bool
	for _, p := range w.players {
		occupied[p.slot] = true
	}
	for slot, used := range occupied {
		if used {
			continue
		}
		x, y := w.spawn(slot)
		p := &player{x: x, y: y, slot: slot, character: character, snapshots: make(chan *protocol.Packet, 1), traceReset: true}
		blocked := false
		for _, other := range w.players {
			if p.bounds().overlaps(other.bounds()) {
				blocked = true
				break
			}
		}
		if blocked {
			continue
		}
		if id == 0 {
			w.nextID++
			id = w.nextID
		}
		w.players[id] = p
		return id, p.snapshots, w.zoneSequence
	}
	return 0, nil, 0
}

func (w *world) leave(id uint64) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if p := w.players[id]; p != nil && p.inZone {
		w.recordZone(id, false)
	}
	delete(w.players, id)
}

// Detach removes a player from simulation and preserves only data useful to resume.
func (w *world) detachPlayer(id uint64) (player, uint64, bool) {
	w.mu.Lock()
	defer w.mu.Unlock()
	p := w.players[id]
	if p == nil {
		return player{}, 0, false
	}
	if p.inZone {
		w.recordZone(id, false)
	}
	delete(w.players, id)
	return player{x: p.x, y: p.y, crouched: p.crouched, character: p.character, slot: p.slot, respawnEpoch: p.respawnEpoch}, w.transition, true
}

func (w *world) restorePlayer(id uint64, saved player, transition uint64) (uint64, <-chan *protocol.Packet, uint64) {
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.players[id] != nil {
		return 0, nil, 0
	}
	current := w.currentLevel()
	if transition == w.transition {
		clear := true
		bounds := saved.bounds()
		for _, other := range w.players {
			if other.slot == saved.slot || bounds.overlaps(other.bounds()) {
				clear = false
				break
			}
		}
		if clear && !bounds.overlaps(current.platform(w.sceneTick)) {
			saved.snapshots = make(chan *protocol.Packet, 1)
			saved.traceReset = true
			w.players[id] = &saved
			return id, saved.snapshots, w.zoneSequence
		}
	}
	return w.joinPlayerLocked(id, saved.character)
}

func (w *world) input(id uint64, command *protocol.InputCommand, now time.Time) bool {
	x := command.GetHorizontal()
	if x < -1 || x > 1 || command.GetVertical() < -1 || command.GetVertical() > 1 {
		return false
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	p := w.players[id]
	if p == nil {
		return false
	}
	if command.GetTransition() != w.transition {
		return true // Ignore queued commands from a different level visit.
	}
	if sequence := command.GetSequence(); sequence != 0 {
		if sequence <= p.inputSequence {
			return true
		}
		p.inputSequence = sequence
	}
	if sequence := command.GetJumpSequence(); sequence > p.jumpSequence {
		p.jumpSequence = sequence
		p.jumpPending = true
	}
	if command.GetAttackEpoch() == p.respawnEpoch {
		p.attackSequence = max(p.attackSequence, command.GetAttackSequence())
	}
	p.vertical = command.GetVertical()
	p.horizontal, p.wantsCrouch, p.lastInput = x, command.GetCrouch(), now
	return true
}

func (w *world) currentLevel() level {
	return levels[w.transition%uint64(len(levels))]
}

func (w *world) switchLevel(next level, ids []uint64) bool {
	if !next.valid() {
		return false
	}
	for _, id := range ids {
		if w.players[id].inZone {
			w.recordZone(id, false)
		}
	}
	w.transition++
	w.sceneTick = 0
	w.practice = newPracticeState()
	w.checkpoint = 0
	for _, id := range ids {
		p := w.players[id]
		x, y := next.spawn(p.slot)
		*p = player{x: x, y: y, slot: p.slot, character: p.character, snapshots: p.snapshots}
	}
	return true
}

func (w *world) advance(now time.Time) {
	w.advanceTimed(now, 20, nil, 0)
}

func (w *world) advanceTimed(now time.Time, hz uint64, trace *traceWriter, roomID uint64) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.tick++
	scene := w.currentLevel()
	previousPlatform := scene.platformAt(w.sceneTick, hz)
	w.sceneTick++
	w.practice.update(w.sceneTick)
	platform := scene.platformAt(w.sceneTick, hz)
	ids := make([]uint64, 0, len(w.players))
	for id := range w.players {
		ids = append(ids, id)
	}
	sort.Slice(ids, func(i, j int) bool { return ids[i] < ids[j] })

	for _, id := range ids {
		p := w.players[id]
		var horizontal, vertical int32
		var crouch bool
		if now.Sub(p.lastInput) < inputTimeout {
			horizontal, vertical, crouch = p.horizontal, p.vertical, p.wantsCrouch
		} else {
			p.acknowledgedAttack = p.attackSequence
			p.jumpPending = false
		}
		obstacles := append(make([]aabb2, 0, len(scene.colliders)+len(ids)), scene.colliders...)
		for _, other := range ids {
			if other != id {
				obstacles = append(obstacles, w.players[other].bounds())
			}
		}
		// Standing through the underside of a one-way platform is forbidden too.
		var sample traceStep
		if trace != nil {
			sample = trace.capture(w, roomID, id, now, horizontal, vertical, crouch, p, obstacles)
		}
		p.setCrouch(crouch, append(obstacles, platform))
		advanceWorldPlayer(p, obstacles, 1/float64(hz), horizontal, vertical, scene, platform, previousPlatform)
		p.acknowledgedInput = p.inputSequence
		if p.y < respawnY {
			w.respawn(id, p)
		}
		if p.attackSequence > p.acknowledgedAttack {
			p.acknowledgedAttack = p.attackSequence
			w.practice.attack(float32(p.x), float32(p.y), w.sceneTick, hz)
		}
		if trace != nil {
			trace.complete(sample, p, w.practice)
		}
	}

	reachedExit := false
	for _, id := range ids {
		p := w.players[id]
		inside := p.bounds().overlaps(scene.zone)
		if inside {
			w.checkpoint = 1
		}
		if inside != p.inZone {
			p.inZone = inside
			w.recordZone(id, inside)
		}
		if p.grounded && p.y == scene.exit.minY+p.halfHeight() &&
			p.x >= scene.exit.minX && p.x <= scene.exit.maxX {
			reachedExit = true
		}
	}
	if reachedExit {
		next := levels[(w.transition+1)%uint64(len(levels))]
		if w.switchLevel(next, ids) {
			scene = next
			platform = scene.platform(0)
		}
	}

	if w.tick%(hz/20) != 0 {
		return
	}
	states := make([]*protocol.PlayerState, 0, len(w.players))
	for _, id := range ids {
		p := w.players[id]
		states = append(states, &protocol.PlayerState{
			Id: id, X: float32(p.x), Y: float32(p.y), Motion: p.motion(), Crouched: p.crouched, Character: p.character, RespawnEpoch: p.respawnEpoch,
		})
	}
	geometry := scene.geometry(uint32(w.transition%uint64(len(levels))) + 1)
	geometry.PracticeTarget = practiceBounds().bounds()
	platforms := []*protocol.Platform{{Id: 1, Bounds: platform.bounds()}}
	events := append([]*protocol.ZoneEvent(nil), w.zoneEvents...)
	for _, p := range w.players {
		packet := &protocol.Packet{Body: &protocol.Packet_WorldSnapshot{
			WorldSnapshot: &protocol.WorldSnapshot{
				Tick: w.tick, Players: states, Transition: w.transition,
				Scene: geometry, Platforms: platforms, ZoneEvents: events,
				Prediction: &protocol.PredictionState{
					X: p.x, Y: p.y, Vx: p.vx, Vy: p.vy, Grounded: p.grounded,
					Crouched: p.crouched, OnSlope: p.onSlope, OnPlatform: p.onPlatform,
					AcknowledgedInput: p.acknowledgedInput, AcknowledgedJump: p.jumpSequence,
					SceneTick: w.sceneTick, InZone: p.inZone, RespawnEpoch: p.respawnEpoch,
					AcknowledgedAttack: p.acknowledgedAttack, TargetHealth: w.practice.health,
					TargetInvulnerableUntil: w.practice.invulnerableUntil, TargetOffset: w.practice.offset,
					CoyoteTicks: p.movement.coyoteTicks, JumpBufferTicks: p.movement.jumpBufferTicks, Climbing: p.movement.climbing,
				},
			},
		}}
		// Prefer the latest state if a connection is still writing an older snapshot.
		select {
		case <-p.snapshots:
		default:
		}
		p.snapshots <- packet
	}
}

func advanceWorldPlayer(p *player, obstacles []aabb2, dt float64, horizontal, vertical int32, scene level, platform, previous aabb2) {
	var assist *characterAssist
	if len(scene.ladders) > 0 {
		assist = &p.movement
	}
	advanceCharacter(p, obstacles, dt, horizontal, vertical, scene, platform, previous, assist)
}

// Snapshots can be coalesced by the network worker, so retain recent events.
func (w *world) recordZone(id uint64, entered bool) {
	const eventHistory = 64
	w.zoneSequence++
	if len(w.zoneEvents) == eventHistory {
		copy(w.zoneEvents, w.zoneEvents[1:])
		w.zoneEvents = w.zoneEvents[:eventHistory-1]
	}
	w.zoneEvents = append(w.zoneEvents, &protocol.ZoneEvent{
		Sequence: w.zoneSequence, PlayerId: id, ZoneId: 1, Entered: entered, Transition: w.transition,
	})
}

func (p *player) motion() protocol.PlayerMotion {
	switch {
	case !p.grounded && p.vy > 0:
		return protocol.PlayerMotion_PLAYER_MOTION_JUMP
	case !p.grounded:
		return protocol.PlayerMotion_PLAYER_MOTION_FALL
	case p.walking:
		return protocol.PlayerMotion_PLAYER_MOTION_WALK
	default:
		return protocol.PlayerMotion_PLAYER_MOTION_IDLE
	}
}

func (w *world) progress() savedProgress {
	w.mu.Lock()
	defer w.mu.Unlock()
	return savedProgress{
		Version:    saveVersion,
		Level:      int(w.transition%uint64(len(levels))) + 1,
		Checkpoint: w.checkpoint,
	}
}

func (w *world) spawn(slot int) (float64, float64) {
	if w.checkpoint != 0 {
		return w.currentLevel().checkpointSpawn(slot)
	}
	return w.currentLevel().spawn(slot)
}

// The current slot is reserved. Find a clear body above its checkpoint spawn
// if another player occupies that spot when this player falls.
func (w *world) respawn(id uint64, p *player) {
	if p.inZone {
		w.recordZone(id, false)
	}
	x, y := w.spawn(p.slot)
	y = respawnHeight(x, y, func(body aabb2) bool {
		for otherID, other := range w.players {
			if otherID != id && body.overlaps(other.bounds()) {
				return true
			}
		}
		return false
	})
	p.resetRespawnPosition(x, y)
}

func (p *player) resetRespawnPosition(x, y float64) {
	*p = player{
		x: x, y: y, slot: p.slot, character: p.character, snapshots: p.snapshots,
		inputSequence: p.inputSequence, acknowledgedInput: p.acknowledgedInput,
		jumpSequence: p.jumpSequence, attackSequence: p.attackSequence,
		acknowledgedAttack: p.attackSequence, respawnEpoch: p.respawnEpoch + 1,
	}
}

func respawnHeight(x, y float64, occupied func(aabb2) bool) float64 {
	for occupied((&player{x: x, y: y}).bounds()) {
		y += 0.32
	}
	return y
}
