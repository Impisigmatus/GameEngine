package main

import (
	"math"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

const (
	sightRange          = 1.5
	sightCos            = 0.5 - 1e-6
	hearingRange        = 0.9
	stepDistance        = 0.16
	sightBudget         = 32
	sightCells          = 32
	confirmObservations = 2
	loseObservations    = 3
	rememberTicks       = 50
	heardTicks          = 12
)

type footstep struct{ position vec }

type sense struct {
	facing          vec
	listenDirection vec
	listenAt        uint64
	target          uint64
	phase           protocol.Awareness
	known           vec
	hits, misses    int
	lostAt          uint64
	heardAt         uint64
	heard           vec
}

func (s *sense) face(dx, dy float32) {
	length := float32(math.Sqrt(float64(dx*dx + dy*dy)))
	if length > 0 {
		s.facing = vec{dx / length, dy / length}
	}
}

func (s *sense) direction() vec {
	if s.listenAt != 0 {
		return s.listenDirection
	}
	if s.facing == (vec{}) {
		return vec{1, 0}
	}
	return s.facing
}

func (s *sense) inCone(origin, target vec) bool {
	face := s.direction()
	dx, dy := target.x-origin.x, target.y-origin.y
	length2 := dx*dx + dy*dy
	dot := face.x*dx + face.y*dy
	return length2 <= sightRange*sightRange && dot >= 0 && dot*dot >= sightCos*sightCos*length2
}

type sightResult uint8

const (
	sightUnknown sightResult = iota
	sightBlocked
	sightClear
)

func traceGrid(start, end vec, budget int, blocked func(int, int) bool) sightResult {
	const maxCoordinate = 1_000_000
	for _, v := range [4]float32{start.x, start.y, end.x, end.y} {
		if !(v >= -maxCoordinate && v <= maxCoordinate) {
			return sightUnknown
		}
	}
	x, y := int(math.Floor(float64(start.x))), int(math.Floor(float64(start.y)))
	ex, ey := int(math.Floor(float64(end.x))), int(math.Floor(float64(end.y)))
	test := func(x, y int) sightResult {
		if budget == 0 {
			return sightUnknown
		}
		budget--
		if blocked(x, y) {
			return sightBlocked
		}
		return sightClear
	}
	if result := test(x, y); result != sightClear {
		return result
	}
	axis := func(value float32, cell int, delta float32) (int, float32, float32) {
		switch {
		case delta > 0:
			return 1, (float32(cell) + 1 - value) / delta, 1 / delta
		case delta < 0:
			return -1, (value - float32(cell)) / -delta, 1 / -delta
		default:
			return 0, float32(math.Inf(1)), float32(math.Inf(1))
		}
	}
	sx, tx, dx := axis(start.x, x, end.x-start.x)
	sy, ty, dy := axis(start.y, y, end.y-start.y)
	for x != ex || y != ey {
		if x != ex && y != ey && abs32(tx-ty) <= 1e-6 {
			if result := test(x+sx, y); result != sightClear {
				return result
			}
			if result := test(x, y+sy); result != sightClear {
				return result
			}
			x += sx
			y += sy
			tx += dx
			ty += dy
		} else if y == ey || (x != ex && tx < ty) {
			x += sx
			tx += dx
		} else {
			y += sy
			ty += dy
		}
		if result := test(x, y); result != sightClear {
			return result
		}
	}
	return sightClear
}

func (s *simulation) sight(origin, target vec) sightResult {
	grid := func(p vec) vec {
		return vec{(p.x - s.level.bounds.min.x) / tileSize, (s.level.bounds.max.y - p.y) / tileSize}
	}
	return traceGrid(grid(origin), grid(target), sightCells, func(x, y int) bool {
		if x < 0 || y < 0 || x >= s.level.width || y >= s.level.height {
			return true
		}
		chunk := s.active[chunkCoord{x / chunkSize, y / chunkSize}]
		return chunk == nil || chunk.cells[y%chunkSize*chunkSize+x%chunkSize] != 1
	})
}

type observation struct {
	result sightResult
	player *actor
}

func (sense *sense) observe(tick uint64, check observation) {
	if sense.phase == protocol.Awareness_AWARENESS_LOST && tick-sense.lostAt >= rememberTicks {
		if sense.hits == 0 {
			sense.phase = protocol.Awareness_AWARENESS_IDLE
			sense.target = 0
		} else {
			sense.phase = protocol.Awareness_AWARENESS_SUSPICIOUS
		}
	}
	switch check.result {
	case sightClear:
		if sense.target != check.player.id {
			sense.hits = 0
		}
		sense.target = check.player.id
		sense.hits = min(sense.hits+1, confirmObservations)
		sense.misses = 0
		if sense.phase == protocol.Awareness_AWARENESS_DETECTED || sense.hits >= confirmObservations {
			sense.phase = protocol.Awareness_AWARENESS_DETECTED
			sense.known = check.player.p
		} else if sense.phase != protocol.Awareness_AWARENESS_LOST {
			sense.phase = protocol.Awareness_AWARENESS_SUSPICIOUS
		}
	case sightBlocked:
		sense.hits = 0
		if sense.phase == protocol.Awareness_AWARENESS_DETECTED {
			sense.misses++
			if sense.misses >= loseObservations {
				sense.phase = protocol.Awareness_AWARENESS_LOST
				sense.lostAt = tick
				sense.target = 0
			}
		} else {
			sense.target = 0
			if sense.phase == protocol.Awareness_AWARENESS_SUSPICIOUS {
				sense.phase = protocol.Awareness_AWARENESS_IDLE
			}
		}
	}
}

func (sense *sense) listen(tick uint64, origin vec, sounds []footstep) {
	if sense.heardAt != 0 && tick-sense.heardAt >= heardTicks {
		sense.heardAt = 0
	}
	if sense.listenAt != 0 && tick-sense.listenAt >= heardTicks {
		sense.listenAt = 0
	}
	best := float32(hearingRange * hearingRange)
	for _, sound := range sounds {
		dx, dy := sound.position.x-origin.x, sound.position.y-origin.y
		distance := dx*dx + dy*dy
		if distance < best || (distance == best && sense.heardAt != tick) {
			best = distance
			sense.heardAt = tick
			sense.heard = sound.position
		}
	}
	if sense.heardAt == tick && sense.phase != protocol.Awareness_AWARENESS_DETECTED {
		dx, dy := sense.heard.x-origin.x, sense.heard.y-origin.y
		length := float32(math.Sqrt(float64(dx*dx + dy*dy)))
		if length > 0 {
			sense.listenDirection, sense.listenAt = vec{dx / length, dy / length}, tick
		}
	}
}

// Visit a bounded number of eligible pairs in stable order. A tracked target
// inside the cone is marked skipped until its own ray is tested.
func (s *simulation) perceive(players []*actor, sounds []footstep) {
	var checks [maxNPCs]observation
	var active [maxNPCs]bool
	for i := range s.npcs {
		n := &s.npcs[i]
		active[i] = s.active[s.level.chunkAt(n.p)] != nil
		if active[i] {
			n.sense.listen(s.tick, n.p, sounds)
		} else {
			n.sense.heardAt, n.sense.listenAt = 0, 0
		}
		checks[i].result = sightBlocked
		if !active[i] || n.sense.target == 0 {
			continue
		}
		for _, player := range players {
			if player.id == n.sense.target && n.sense.inCone(n.p, player.p) {
				checks[i].result = sightUnknown
				break
			}
		}
	}
	s.sightWork = 0
	pairs := len(s.npcs) * len(players)
	for scanned := 0; scanned < pairs && s.sightWork < sightBudget; scanned++ {
		pair := s.sightCursor % pairs
		s.sightCursor = (pair + 1) % pairs
		i, j := pair/len(players), pair%len(players)
		n := &s.npcs[i]
		player := players[j]
		if !active[i] || checks[i].result == sightClear ||
			(n.sense.target != 0 && n.sense.target != player.id) || !n.sense.inCone(n.p, player.p) {
			continue
		}
		s.sightWork++
		checks[i] = observation{result: s.sight(n.p, player.p), player: player}
	}
	for i := range s.npcs {
		n := &s.npcs[i]
		n.sense.observe(s.tick, checks[i])
	}
}

func (n *npc) snapshot(id uint64) *protocol.Npc {
	facing := n.sense.direction()
	result := &protocol.Npc{Id: id, X: n.p.x, Y: n.p.y, Waiting: n.waiting, Resting: n.resting,
		FacingX: facing.x, FacingY: facing.y, Awareness: n.sense.phase}
	if n.sense.phase == protocol.Awareness_AWARENESS_DETECTED || n.sense.phase == protocol.Awareness_AWARENESS_LOST {
		result.LastKnown = &protocol.PerceivedPoint{X: n.sense.known.x, Y: n.sense.known.y}
	}
	if n.sense.heardAt != 0 {
		result.HeardAt = &protocol.PerceivedPoint{X: n.sense.heard.x, Y: n.sense.heard.y}
	}
	return result
}
