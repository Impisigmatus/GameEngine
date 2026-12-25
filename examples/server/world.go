package main

import (
	"math"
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
	x, y                 float64
	horizontal, vertical int32
	lastInput            time.Time
	slot                 int
	snapshots            chan *protocol.Packet
}

type world struct {
	mu      sync.Mutex
	players map[uint64]*player
	nextID  uint64
	tick    uint64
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
			p := &player{
				x:    float64(slot%4)*0.45 - 0.675,
				y:    float64(slot/4)*0.4 - 0.6,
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
	x, y := command.GetHorizontal(), command.GetVertical()
	if x < -1 || x > 1 || y < -1 || y > 1 {
		return false
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	p := w.players[id]
	p.horizontal, p.vertical, p.lastInput = x, y, now
	return true
}

func (w *world) advance(now time.Time) {
	w.mu.Lock()
	defer w.mu.Unlock()
	w.tick++
	states := make([]*protocol.PlayerState, 0, len(w.players))
	for id, p := range w.players {
		if now.Sub(p.lastInput) < inputTimeout {
			x, y := float64(p.horizontal), float64(p.vertical)
			if length := math.Hypot(x, y); length > 0 {
				step := tickInterval.Seconds() / length
				p.x = math.Max(-1.3, math.Min(1.3, p.x+x*step))
				p.y = math.Max(-0.75, math.Min(0.75, p.y+y*step))
			}
		}
		states = append(states, &protocol.PlayerState{Id: id, X: float32(p.x), Y: float32(p.y)})
	}
	sort.Slice(states, func(i, j int) bool { return states[i].GetId() < states[j].GetId() })
	packet := &protocol.Packet{Body: &protocol.Packet_WorldSnapshot{
		WorldSnapshot: &protocol.WorldSnapshot{Tick: w.tick, Players: states},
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
