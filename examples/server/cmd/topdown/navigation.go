package main

import (
	"container/heap"
	"math"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

const (
	navigationBudget = 32
	npcSpeed         = 0.85
	npcWaitTicks     = 10
)

type navCell struct{ x, y int }

type navGrid struct {
	width, height int
	costs         []byte
	minimum       int
}

func (g navGrid) index(c navCell) int {
	if c.x < 0 || c.x >= g.width || c.y < 0 || c.y >= g.height {
		return -1
	}
	return c.y*g.width + c.x
}

func (g navGrid) point(i int) navCell { return navCell{i % g.width, i / g.width} }

func (g navGrid) distance(a, b int) int {
	left, right := g.point(a), g.point(b)
	x, y := left.x-right.x, left.y-right.y
	x, y = max(x, -x), max(y, -y)
	return (10*max(x, y) + 4*min(x, y)) * g.minimum
}

type navEntry struct{ total, cell, cost int }
type navHeap []navEntry

func (h navHeap) Len() int { return len(h) }
func (h navHeap) Less(i, j int) bool {
	a, b := h[i], h[j]
	if a.total != b.total {
		return a.total < b.total
	}
	if a.cell != b.cell {
		return a.cell < b.cell
	}
	return a.cost < b.cost
}
func (h navHeap) Swap(i, j int)   { h[i], h[j] = h[j], h[i] }
func (h *navHeap) Push(value any) { *h = append(*h, value.(navEntry)) }
func (h *navHeap) Pop() any {
	last := len(*h) - 1
	entry := (*h)[last]
	*h = (*h)[:last]
	return entry
}

type navSearch struct {
	origin, goal, blocked int
	open                  navHeap
	costs, previous       []int
	trace                 []int
}

func newNavSearch(g navGrid, origin, goal, blocked int) *navSearch {
	s := &navSearch{origin: origin, goal: goal, blocked: blocked, costs: make([]int, len(g.costs)), previous: make([]int, len(g.costs))}
	if origin >= 0 && origin < len(g.costs) && goal >= 0 && goal < len(g.costs) && g.costs[origin] != 0 && g.costs[goal] != 0 && blocked != goal {
		s.costs[origin] = 1 // Zero marks an unvisited cell.
		heap.Push(&s.open, navEntry{g.distance(origin, goal), origin, 1})
	}
	return s
}

// Each heap pop consumes one unit, including stale entries. A nil path with
// done=true denotes an unreachable goal.
func (s *navSearch) advance(g navGrid, budget *int) (path []int, done bool) {
	return s.advanceInner(g, budget, false)
}

func (s *navSearch) advanceInner(g navGrid, budget *int, bounded bool) (path []int, done bool) {
	if s.trace != nil {
		return s.tracePath(budget, bounded)
	}
	for *budget > 0 && len(s.open) > 0 {
		entry := heap.Pop(&s.open).(navEntry)
		*budget--
		if s.costs[entry.cell] != entry.cost {
			continue
		}
		if entry.cell == s.goal {
			s.trace = []int{entry.cell}
			return s.tracePath(budget, bounded)
		}
		c := g.point(entry.cell)
		walkable := func(dx, dy int) int {
			next := g.index(navCell{c.x + dx, c.y + dy})
			if next < 0 || next == s.blocked || g.costs[next] == 0 {
				return -1
			}
			return next
		}
		for dy := -1; dy <= 1; dy++ {
			for dx := -1; dx <= 1; dx++ {
				if dx == 0 && dy == 0 {
					continue
				}
				next := walkable(dx, dy)
				if next < 0 {
					continue
				}
				weight := 10
				terrain := g.costs[next]
				if dx != 0 && dy != 0 {
					sideX, sideY := walkable(dx, 0), walkable(0, dy)
					if sideX < 0 || sideY < 0 {
						continue
					}
					if bounded {
						terrain = max(terrain, g.costs[sideX], g.costs[sideY])
					}
					weight = 14
				}
				cost := entry.cost + weight*int(terrain)
				if s.costs[next] == 0 || cost < s.costs[next] {
					s.costs[next], s.previous[next] = cost, entry.cell
					heap.Push(&s.open, navEntry{cost + g.distance(next, s.goal), next, cost})
				}
			}
		}
	}
	return nil, len(s.open) == 0
}

func (s *navSearch) tracePath(budget *int, bounded bool) ([]int, bool) {
	for s.trace[len(s.trace)-1] != s.origin {
		if bounded {
			if *budget == 0 {
				return nil, false
			}
			*budget--
		}
		s.trace = append(s.trace, s.previous[s.trace[len(s.trace)-1]])
	}
	path := s.trace
	for a, b := 0, len(path)-1; a < b; a, b = a+1, b-1 {
		path[a], path[b] = path[b], path[a]
	}
	return path, true
}

type npc struct {
	sense                           sense
	p                               vec
	patrol                          []int
	goal                            int
	search                          *navSearch
	path                            []int
	blocked, waitingTicks, cooldown int
	waiting, resting                bool
}

type patrolPoint struct{ Column, Row *int }

func (l level) cellAt(p vec) int {
	return l.nav.index(navCell{int((p.x - l.bounds.min.x) / tileSize), int((l.bounds.max.y - p.y) / tileSize)})
}

func (l level) navCenter(cell int) vec {
	c := l.nav.point(cell)
	return l.cellCenter(c.x, c.y)
}

func (s *simulation) initNPCs() {
	s.npcs = make([]npc, len(s.level.patrols))
	for i, route := range s.level.patrols {
		s.npcs[i] = npc{p: s.level.navCenter(route[0]), patrol: route, goal: 1, blocked: -1, waiting: true}
	}
}

func (s *simulation) planNPCs(night bool) {
	if s.npcs == nil {
		s.initNPCs()
	}
	if night != s.night {
		s.night = night
		for i := range s.npcs {
			n := &s.npcs[i]
			n.goal = 1
			if night {
				n.goal = 0
			}
			n.search, n.path = nil, nil
			n.blocked, n.waitingTicks, n.cooldown = -1, 0, 0
			n.resting = false
		}
	}
	for i := range s.npcs {
		n := &s.npcs[i]
		n.waiting = true
		if n.resting || s.active[s.level.chunkAt(n.p)] == nil {
			continue
		}
		if n.cooldown > 0 {
			n.cooldown--
			continue
		}
		if n.search == nil && len(n.path) == 0 {
			n.search = newNavSearch(s.level.nav, s.level.cellAt(n.p), n.patrol[n.goal], n.blocked)
			n.blocked = -1
		}
	}
	s.navWork = 0
	if len(s.npcs) == 0 {
		return
	}
	for remaining := navigationBudget; remaining > 0; {
		advanced := false
		for range len(s.npcs) {
			index := s.navCursor
			n := &s.npcs[index]
			s.navCursor = (s.navCursor + 1) % len(s.npcs)
			if n.search == nil || s.active[s.level.chunkAt(n.p)] == nil {
				continue
			}
			one := 1
			path, done := n.search.advance(s.level.nav, &one)
			used := 1 - one
			remaining -= used
			s.navWork += used
			if done {
				n.search = nil
				n.path = path
				if path == nil {
					n.cooldown = npcWaitTicks
				}
			}
			advanced = true
			break
		}
		if !advanced {
			break
		}
	}
}

func (s *simulation) moveNPC(index int, players []*actor) {
	n := &s.npcs[index]
	n.waiting = true
	if len(n.path) == 0 || s.active[s.level.chunkAt(n.p)] == nil {
		return
	}
	target := s.level.navCenter(n.path[0])
	dx, dy := target.x-n.p.x, target.y-n.p.y
	dist := float32(math.Hypot(float64(dx), float64(dy)))
	if dist <= 1e-5 {
		n.path = n.path[1:]
		if len(n.path) == 0 {
			if s.night {
				n.resting = true
			} else {
				n.goal = (n.goal + 1) % len(n.patrol)
			}
			return
		}
		target = s.level.navCenter(n.path[0])
		dx, dy = target.x-n.p.x, target.y-n.p.y
		dist = float32(math.Hypot(float64(dx), float64(dy)))
	}
	if s.active[s.level.chunkAt(target)] == nil {
		return
	}
	scale := min(1, npcSpeed*float32(tickInterval.Seconds())/dist)
	scene := s.collisionAt(n.p)
	next := scene.moveDelta(n.p, dx*scale, dy*scale)
	if s.active[s.level.chunkAt(next)] == nil {
		return
	}
	overlaps := func(p vec) bool {
		// If a player walks into an NPC, allow it to move out of the overlap.
		distance := func(a vec) float32 {
			dx, dy := a.x-p.x, a.y-p.y
			return dx*dx + dy*dy
		}
		return abs32(next.x-p.x) < 2*halfSize && abs32(next.y-p.y) < 2*halfSize && distance(next) <= distance(n.p)
	}
	wait := func(blocker vec) {
		n.waitingTicks++
		if n.waitingTicks >= npcWaitTicks {
			n.waitingTicks = 0
			n.blocked = s.level.cellAt(blocker)
			n.path = nil
		}
	}
	for _, player := range players {
		if overlaps(player.p) {
			wait(player.p)
			return
		}
	}
	for i, other := range s.npcs {
		if i != index && overlaps(other.p) {
			wait(other.p)
			return
		}
	}
	if next == n.p {
		wait(target)
		return
	}
	n.sense.face(next.x-n.p.x, next.y-n.p.y)
	n.p = next
	n.waiting = false
	n.waitingTicks = 0
}

func abs32(v float32) float32 { return max(v, -v) }

func (s *simulation) visibleNPCs(visible map[chunkCoord]bool) []*protocol.Npc {
	var result []*protocol.Npc
	for i, n := range s.npcs {
		if visible[s.level.chunkAt(n.p)] {
			wire := n.snapshot(uint64(i + 1))
			if point := wire.LastKnown; point != nil && !visible[s.level.chunkAt(vec{point.X, point.Y})] {
				wire.LastKnown = nil
			}
			if point := wire.HeardAt; point != nil && !visible[s.level.chunkAt(vec{point.X, point.Y})] {
				wire.HeardAt = nil
			}
			result = append(result, wire)
		}
	}
	return result
}
