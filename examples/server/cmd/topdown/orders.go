package main

import (
	"math"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

const orderBudget = 64
const routeLookahead = 4

type routeSearch struct {
	search    *navSearch
	raw, path []int
	cursor    int
}

func (s *routeSearch) advance(g navGrid, budget *int) ([]int, bool) {
	if s.search != nil {
		raw, done := s.search.advanceInner(g, budget, true)
		if !done || raw == nil {
			return nil, done
		}
		s.search = nil
		s.raw, s.path = raw, []int{raw[0]}
	}
	for s.cursor+1 < len(s.raw) && *budget > 0 {
		*budget--
		previous := s.cursor
		s.cursor++
		for end := min(previous+routeLookahead, len(s.raw)-1); end > s.cursor; end-- {
			if shortcut(g, s.raw[previous], s.raw[end]) {
				s.cursor = end
				break
			}
		}
		s.path = append(s.path, s.raw[s.cursor])
	}
	if s.cursor+1 == len(s.raw) {
		return s.path, true
	}
	return nil, false
}

func shortcut(g navGrid, a, b int) bool {
	start, end := g.point(a), g.point(b)
	for y := min(start.y, end.y); y <= max(start.y, end.y); y++ {
		for x := min(start.x, end.x); x <= max(start.x, end.x); x++ {
			if int(g.costs[g.index(navCell{x, y})]) != g.minimum &&
				segmentTouches(start, end, navCell{x, y}) {
				return false
			}
		}
	}
	return true
}

func segmentTouches(start, end, cell navCell) bool {
	const half = float32(halfSize / tileSize)
	lo, hi := float32(0), float32(1)
	for _, axis := range [2][3]int{{start.x, end.x, cell.x}, {start.y, end.y, cell.y}} {
		from := float32(axis[0]) + 0.5
		delta := float32(axis[1] - axis[0])
		low, high := float32(axis[2])-half, float32(axis[2])+1+half
		if delta == 0 {
			if from < low || from > high {
				return false
			}
		} else {
			a, b := (low-from)/delta, (high-from)/delta
			lo, hi = max(lo, min(a, b)), min(hi, max(a, b))
			if lo > hi {
				return false
			}
		}
	}
	return true
}

type moveOrder struct {
	pending            *protocol.MoveOrder
	sequence           uint64
	target             *protocol.MoveTarget
	status             protocol.MoveStatus
	search             *routeSearch
	path               []int
	waitTicks, replans int
}

func (o *moveOrder) queue(order *protocol.MoveOrder) {
	if order != nil && order.Sequence > o.sequence &&
		(o.pending == nil || order.Sequence > o.pending.Sequence) {
		pending := &protocol.MoveOrder{Sequence: order.Sequence}
		if target := order.Target; target != nil {
			pending.Target = &protocol.MoveTarget{Column: target.Column, Row: target.Row}
		}
		o.pending = pending
	}
}

func (o *moveOrder) stop(status protocol.MoveStatus) {
	o.status = status
	if status == protocol.MoveStatus_MOVE_STATUS_CANCELLED {
		o.target = nil
	}
	o.search, o.path = nil, nil
}

func (o *moveOrder) result() *protocol.MoveResult {
	if o.sequence == 0 {
		return nil
	}
	return &protocol.MoveResult{Sequence: o.sequence, Target: o.target, Status: o.status}
}

func (s *simulation) acceptOrders(players []*actor) {
	for _, player := range players {
		o := &player.order
		manual := player.x != 0 || player.y != 0
		if pending := o.pending; pending != nil {
			o.pending = nil
			o.sequence, o.target, o.waitTicks, o.replans = pending.Sequence, nil, 0, 0
			o.stop(protocol.MoveStatus_MOVE_STATUS_CANCELLED)
			if manual || pending.Target == nil {
				continue
			}
			target := pending.Target
			if target.Column >= uint32(s.level.width) || target.Row >= uint32(s.level.height) {
				o.stop(protocol.MoveStatus_MOVE_STATUS_REJECTED)
				continue
			}
			o.target = target
			o.status = protocol.MoveStatus_MOVE_STATUS_PLANNING
		}
		if manual && (o.search != nil || len(o.path) != 0 || o.status == protocol.MoveStatus_MOVE_STATUS_PLANNING) {
			o.stop(protocol.MoveStatus_MOVE_STATUS_CANCELLED)
		}
	}
}

func (s *simulation) planOrders(players []*actor) {
	s.orderWork = 0
	for remaining := orderBudget; remaining > 0 && len(players) > 0; {
		advanced := false
		for range len(players) {
			s.orderCursor %= len(players)
			player := players[s.orderCursor]
			s.orderCursor++
			o := &player.order
			if o.status != protocol.MoveStatus_MOVE_STATUS_PLANNING {
				continue
			}
			one := 1
			if o.search == nil {
				target := o.target
				goal := s.level.nav.index(navCell{int(target.Column), int(target.Row)})
				o.search = &routeSearch{search: newNavSearch(s.level.nav, s.level.cellAt(player.p), goal, -1)}
				one = 0
			} else if path, done := o.search.advance(s.level.nav, &one); done {
				o.search = nil
				if path == nil {
					o.stop(protocol.MoveStatus_MOVE_STATUS_REJECTED)
				} else {
					o.path, o.status = path, protocol.MoveStatus_MOVE_STATUS_MOVING
				}
			}
			used := 1 - one
			remaining -= used
			s.orderWork += used
			advanced = true
			break
		}
		if !advanced {
			break
		}
	}
}

func (s *simulation) moveOrdered(player *actor) {
	o := &player.order
	s.reachWaypoint(player)
	if len(o.path) == 0 {
		return
	}
	target := s.level.navCenter(o.path[0])
	dx, dy := target.x-player.p.x, target.y-player.p.y
	dist := float32(math.Hypot(float64(dx), float64(dy)))
	if s.active[s.level.chunkAt(player.p)] == nil || s.active[s.level.chunkAt(target)] == nil {
		o.wait()
		return
	}
	scale := min(1, speed*float32(tickInterval.Seconds())/dist)
	next := s.collisionAt(player.p).moveDelta(player.p, dx*scale, dy*scale)
	remaining := math.Hypot(float64(target.x-next.x), float64(target.y-next.y))
	if remaining >= float64(dist)-1e-6 {
		o.wait()
		return
	}
	player.p = next
	o.status, o.waitTicks = protocol.MoveStatus_MOVE_STATUS_MOVING, 0
	s.reachWaypoint(player)
}

func (s *simulation) reachWaypoint(player *actor) {
	o := &player.order
	if len(o.path) == 0 {
		return
	}
	target := s.level.navCenter(o.path[0])
	dist := math.Hypot(float64(target.x-player.p.x), float64(target.y-player.p.y))
	if dist <= 1e-5 {
		o.path = o.path[1:]
		o.waitTicks = 0
		if len(o.path) == 0 {
			o.stop(protocol.MoveStatus_MOVE_STATUS_ARRIVED)
		}
	}
}

func (o *moveOrder) wait() {
	o.status = protocol.MoveStatus_MOVE_STATUS_WAITING
	o.waitTicks++
	if o.waitTicks < 20 {
		return
	}
	o.waitTicks = 0
	o.replans++
	if o.replans > 3 {
		o.stop(protocol.MoveStatus_MOVE_STATUS_REJECTED)
	} else {
		o.stop(protocol.MoveStatus_MOVE_STATUS_PLANNING)
	}
}
