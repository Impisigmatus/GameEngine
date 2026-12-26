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
)

type player struct {
	x, y                  float64
	horizontal            int32
	vy                    float64
	grounded, jumpPending bool
	walking               bool
	jumpSequence          uint64
	lastInput             time.Time
	slot                  int
	snapshots             chan *protocol.Packet
}

type world struct {
	mu         sync.Mutex
	players    map[uint64]*player
	nextID     uint64
	tick       uint64
	transition uint64
}

func (w *world) join() (uint64, <-chan *protocol.Packet) {
	w.mu.Lock()
	defer w.mu.Unlock()
	var occupied [maxPlayers]bool
	for _, p := range w.players {
		occupied[p.slot] = true
	}
	for slot, used := range occupied {
		if !used {
			w.nextID++
			x, y := w.currentLevel().spawn(slot)
			p := &player{
				x: x, y: y,
				slot: slot, snapshots: make(chan *protocol.Packet, 1),
			}
			w.players[w.nextID] = p
			return w.nextID, p.snapshots
		}
	}
	return 0, nil
}

func (w *world) leave(id uint64) {
	w.mu.Lock()
	defer w.mu.Unlock()
	delete(w.players, id)
}

func (w *world) input(id uint64, command *protocol.InputCommand, now time.Time) bool {
	x := command.GetHorizontal()
	if x < -1 || x > 1 {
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
	if sequence := command.GetJumpSequence(); sequence > p.jumpSequence {
		p.jumpSequence = sequence
		p.jumpPending = true
	}
	p.horizontal, p.lastInput = x, now
	return true
}

func (w *world) currentLevel() level {
	return levels[w.transition%uint64(len(levels))]
}

func (w *world) switchLevel(next level) bool {
	if !next.valid() {
		return false
	}
	w.transition++
	for _, p := range w.players {
		x, y := next.spawn(p.slot)
		*p = player{x: x, y: y, slot: p.slot, snapshots: p.snapshots}
	}
	return true
}

func (w *world) advance(now time.Time) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.tick++
	scene := w.currentLevel()
	reachedExit := false
	for _, p := range w.players {
		var horizontal int32
		if now.Sub(p.lastInput) < inputTimeout {
			horizontal = p.horizontal
		} else {
			p.jumpPending = false
		}
		advancePlayer(p, scene.colliders, tickInterval.Seconds(), horizontal)
		if p.grounded && p.y == scene.exit.minY+playerHalfExtent &&
			p.x >= scene.exit.minX && p.x <= scene.exit.maxX {
			reachedExit = true
		}
	}
	if reachedExit {
		next := levels[(w.transition+1)%uint64(len(levels))]
		if w.switchLevel(next) {
			scene = next
		}
	}

	states := make([]*protocol.PlayerState, 0, len(w.players))
	for id, p := range w.players {
		states = append(states, &protocol.PlayerState{
			Id: id, X: float32(p.x), Y: float32(p.y), Motion: p.motion(),
		})
	}
	sort.Slice(states, func(i, j int) bool { return states[i].GetId() < states[j].GetId() })
	packet := &protocol.Packet{Body: &protocol.Packet_WorldSnapshot{
		WorldSnapshot: &protocol.WorldSnapshot{
			Tick: w.tick, Players: states, Transition: w.transition,
			Scene: scene.geometry(uint32(w.transition%uint64(len(levels))) + 1),
		},
	}}
	for _, p := range w.players {
		// Prefer the latest state if a connection is still writing an older snapshot.
		select {
		case <-p.snapshots:
		default:
		}
		p.snapshots <- packet
	}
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
