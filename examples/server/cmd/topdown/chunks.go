package main

import (
	"sort"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

const chunkLoadsPerTick = 4

type chunkCoord struct{ column, row int }

type mapChest struct {
	ID          string
	Column, Row int
}

type mapChunk struct {
	cells  [chunkSize * chunkSize]byte
	walls  []box
	chests []mapChest
}

func validID(id string) bool {
	if len(id) == 0 || len(id) > 48 {
		return false
	}
	for _, c := range id {
		if !(c >= 'a' && c <= 'z' || c >= '0' && c <= '9' || c == '-') {
			return false
		}
	}
	return true
}

func (l level) containsChunk(c chunkCoord) bool {
	return c.column >= 0 && c.column < (l.width+chunkSize-1)/chunkSize &&
		c.row >= 0 && c.row < (l.height+chunkSize-1)/chunkSize
}

// Both authored and generated levels use the same immutable navigation data.
// Materialize wire tiles and collision boxes only when a chunk is activated.
func (l level) loadChunk(c chunkCoord) *mapChunk {
	if !l.containsChunk(c) {
		return nil
	}
	chunk := &mapChunk{chests: l.chests[c]}
	for y := range chunkSize {
		for x := range chunkSize {
			column, row := c.column*chunkSize+x, c.row*chunkSize+y
			index := l.nav.index(navCell{column, row})
			if index < 0 {
				continue
			}
			tile := y*chunkSize + x
			chunk.cells[tile] = 1
			if l.nav.costs[index] == 0 {
				chunk.cells[tile] = 2
				center := l.cellCenter(column, row)
				const half = tileSize / 2
				chunk.walls = append(chunk.walls, box{
					vec{center.x - half, center.y - half},
					vec{center.x + half, center.y + half},
				})
			}
		}
	}
	return chunk
}

func (l level) chunkAt(p vec) chunkCoord {
	return chunkCoord{
		int((p.x - l.bounds.min.x) / (tileSize * chunkSize)),
		int((l.bounds.max.y - p.y) / (tileSize * chunkSize)),
	}
}

func (l level) area(center chunkCoord) []chunkCoord {
	coords := []chunkCoord{center}
	for _, d := range []chunkCoord{{-1, 0}, {1, 0}, {0, -1}, {0, 1}} {
		c := chunkCoord{center.column + d.column, center.row + d.row}
		if l.containsChunk(c) {
			coords = append(coords, c)
		}
	}
	return coords
}

func (l level) chunkBounds(c chunkCoord) box {
	left := l.bounds.min.x + float32(c.column*chunkSize)*tileSize
	top := l.bounds.max.y - float32(c.row*chunkSize)*tileSize
	return box{
		min: vec{left, max(l.bounds.min.y, top-chunkSize*tileSize)},
		max: vec{min(l.bounds.max.x, left+chunkSize*tileSize), top},
	}
}

func (l level) cellCenter(column, row int) vec {
	return vec{
		l.bounds.min.x + (float32(column)+0.5)*tileSize,
		l.bounds.max.y - (float32(row)+0.5)*tileSize,
	}
}

func (s *simulation) refreshChunks(players []*actor) {
	if s.active == nil {
		s.active = make(map[chunkCoord]*mapChunk)
	}
	wanted := make(map[chunkCoord]bool)
	order := make([]chunkCoord, 0)
	add := func(c chunkCoord) {
		if s.level.containsChunk(c) && !wanted[c] {
			wanted[c] = true
			order = append(order, c)
		}
	}
	for _, player := range players {
		add(s.level.chunkAt(player.p))
	}
	for _, player := range players {
		for _, c := range s.level.area(s.level.chunkAt(player.p)) {
			add(c)
		}
	}
	for _, player := range players {
		if len(player.order.path) > 0 {
			add(s.level.chunkAt(s.level.navCenter(player.order.path[0])))
		}
	}
	for c := range s.active {
		if !wanted[c] {
			delete(s.active, c)
		}
	}
	budget := chunkLoadsPerTick
	for _, c := range order {
		if s.active[c] == nil && budget > 0 {
			s.active[c] = s.level.loadChunk(c)
			budget--
		}
	}
}

func (s *simulation) orderedActors() []*actor {
	players := make([]*actor, 0, len(s.actors))
	for _, player := range s.actors {
		players = append(players, player)
	}
	sort.Slice(players, func(i, j int) bool { return players[i].id < players[j].id })
	return players
}

func (s *simulation) collisionAt(position vec) level {
	center := s.level.chunkAt(position)
	// Include diagonal neighbors for swept corners. Unavailable chunks are
	// closed until their collision data is active.
	scene := s.level
	scene.walls = nil
	for dy := -1; dy <= 1; dy++ {
		for dx := -1; dx <= 1; dx++ {
			coord := chunkCoord{center.column + dx, center.row + dy}
			if chunk := s.active[coord]; chunk != nil {
				scene.walls = append(scene.walls, chunk.walls...)
			} else if s.level.containsChunk(coord) {
				scene.walls = append(scene.walls, s.level.chunkBounds(coord))
			}
		}
	}
	return scene
}

func (s *simulation) movePlayer(player *actor) {
	if s.active[s.level.chunkAt(player.p)] != nil {
		player.p = s.collisionAt(player.p).move(player.p, player.x, player.y, float32(tickInterval.Seconds()))
	}
}

func (s *simulation) openNearby(player *actor) {
	const interactionRadius = float32(0.35)
	best := interactionRadius * interactionRadius
	var selected string
	for _, coord := range s.level.area(s.level.chunkAt(player.p)) {
		chunk := s.active[coord]
		if chunk == nil {
			continue
		}
		for _, chest := range chunk.chests {
			center := s.level.cellCenter(chest.Column, chest.Row)
			dx, dy := center.x-player.p.x, center.y-player.p.y
			distance := dx*dx + dy*dy
			if !s.opened[chest.ID] && distance <= best {
				best, selected = distance, chest.ID
			}
		}
	}
	if selected == "" || !player.inventory.tryAdd(chestItem, chestQuantity) {
		return
	}
	if s.opened == nil {
		s.opened = make(map[string]bool)
	}
	s.opened[selected] = true
	s.saveInventory(player)
}

func (s *simulation) snapshotFor(player *actor, players []*actor) *protocol.Snapshot {
	snapshot := &protocol.Snapshot{Tick: s.tick, Clock: s.clock.reading(), Inventory: player.inventorySnapshot()}
	visible := make(map[chunkCoord]bool)
	for _, coord := range s.level.area(s.level.chunkAt(player.p)) {
		chunk := s.active[coord]
		if chunk == nil {
			continue
		}
		visible[coord] = true
		wire := &protocol.Chunk{Column: uint32(coord.column), Row: uint32(coord.row), Cells: chunk.cells[:]}
		for _, chest := range chunk.chests {
			wire.Chests = append(wire.Chests, &protocol.Chest{
				Id: chest.ID, Column: uint32(chest.Column), Row: uint32(chest.Row), Opened: s.opened[chest.ID],
			})
		}
		snapshot.Chunks = append(snapshot.Chunks, wire)
	}
	for _, peer := range players {
		if peer == player || visible[s.level.chunkAt(peer.p)] {
			snapshot.Players = append(snapshot.Players, &protocol.Player{Id: peer.id, X: peer.p.x, Y: peer.p.y, MoveResult: peer.order.result()})
		}
	}
	snapshot.Npcs = s.visibleNPCs(visible)
	return snapshot
}
