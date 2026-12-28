package main

import (
	_ "embed"
	"encoding/json"
	"errors"
	"math"
)

//go:embed level.json
var mapJSON []byte

const (
	tileSize  = 0.25
	halfSize  = 0.085
	speed     = 1.65
	chunkSize = 8
)

type vec struct{ x, y float32 }
type box struct{ min, max vec }

type level struct {
	walls                  []box
	spawns                 []vec
	bounds                 box
	id                     string
	version, width, height int
	chunks                 map[chunkCoord]*mapChunk
	nav                    navGrid
	patrols                [][]int
}

func parseLevel(data []byte) (level, error) {
	var document struct {
		Version int
		ID      string
		Rows    []string
		Chests  []mapChest
		Patrols [][]patrolPoint
	}
	if err := json.Unmarshal(data, &document); err != nil {
		return level{}, err
	}
	invalid := errors.New("invalid top-down map")
	h := len(document.Rows)
	if document.Version != 1 || !validID(document.ID) || h < 3 || h > 64 {
		return level{}, invalid
	}
	w := len(document.Rows[0])
	if w < 3 || w > 64 {
		return level{}, invalid
	}
	left, top := -float32(w)*tileSize/2, float32(h)*tileSize/2
	result := level{bounds: box{vec{left, -top}, vec{-left, top}}, id: document.ID, version: document.Version, width: w, height: h, chunks: make(map[chunkCoord]*mapChunk)}
	result.nav = navGrid{width: w, height: h, costs: make([]byte, w*h), minimum: 1}
	for y, row := range document.Rows {
		if len(row) != w {
			return level{}, invalid
		}
		for x := range w {
			cellLeft, cellTop := left+float32(x)*tileSize, top-float32(y)*tileSize
			coord := chunkCoord{x / chunkSize, y / chunkSize}
			chunk := result.chunks[coord]
			if chunk == nil {
				chunk = &mapChunk{}
				result.chunks[coord] = chunk
			}
			index := (y%chunkSize)*chunkSize + x%chunkSize
			chunk.cells[index] = 1
			result.nav.costs[y*w+x] = 1
			switch row[x] {
			case '#':
				result.nav.costs[y*w+x] = 0
				wall := box{vec{cellLeft, cellTop - tileSize}, vec{cellLeft + tileSize, cellTop}}
				result.walls = append(result.walls, wall)
				chunk.walls = append(chunk.walls, wall)
				chunk.cells[index] = 2
			case 'S':
				result.spawns = append(result.spawns, vec{cellLeft + tileSize/2, cellTop - tileSize/2})
			case '.':
			case '~':
				result.nav.costs[y*w+x] = 3
			default:
				return level{}, invalid
			}
		}
	}
	if len(result.spawns) == 0 {
		return level{}, invalid
	}
	ids := make(map[string]bool)
	chestCells := make(map[[2]int]bool)
	for _, chest := range document.Chests {
		cell := [2]int{chest.Column, chest.Row}
		if !validID(chest.ID) || ids[chest.ID] || chestCells[cell] || chest.Column < 0 || chest.Column >= w ||
			chest.Row < 0 || chest.Row >= h || document.Rows[chest.Row][chest.Column] == '#' {
			return level{}, invalid
		}
		ids[chest.ID] = true
		chestCells[cell] = true
		chunk := result.chunks[chunkCoord{chest.Column / chunkSize, chest.Row / chunkSize}]
		chunk.chests = append(chunk.chests, chest)
	}
	if len(document.Patrols) > 16 {
		return level{}, invalid
	}
	for _, route := range document.Patrols {
		if len(route) < 2 || len(route) > 16 {
			return level{}, invalid
		}
		points := make([]int, 0, len(route))
		for _, point := range route {
			if point.Column == nil || point.Row == nil {
				return level{}, invalid
			}
			index := result.nav.index(navCell{*point.Column, *point.Row})
			if index < 0 || result.nav.costs[index] == 0 {
				return level{}, invalid
			}
			points = append(points, index)
		}
		result.patrols = append(result.patrols, points)
	}
	return result, nil
}

func (l level) move(p vec, x, y int32, seconds float32) vec {
	magnitude := max(1, float32(math.Sqrt(float64(x*x+y*y))))
	deltaX := float32(x) / magnitude * speed * seconds
	deltaY := float32(y) / magnitude * speed * seconds
	return l.moveDelta(p, deltaX, deltaY)
}

func (l level) moveDelta(p vec, deltaX, deltaY float32) vec {
	p.x = sweep(p.x, p.y, deltaX, l.bounds.min.x, l.bounds.max.x, l.walls, false)
	p.y = sweep(p.y, p.x, deltaY, l.bounds.min.y, l.bounds.max.y, l.walls, true)
	return p
}

func sweep(center, cross, delta, minBound, maxBound float32, walls []box, vertical bool) float32 {
	const epsilon = 1e-6
	target := min(max(center+delta, minBound+halfSize), maxBound-halfSize)
	for _, wall := range walls {
		lo, hi, crossLo, crossHi := wall.min.x, wall.max.x, wall.min.y, wall.max.y
		if vertical {
			lo, hi, crossLo, crossHi = crossLo, crossHi, lo, hi
		}
		if cross <= crossLo-halfSize+epsilon || cross >= crossHi+halfSize-epsilon {
			continue
		}
		if delta > 0 && center <= lo-halfSize+epsilon {
			target = min(target, lo-halfSize)
		}
		if delta < 0 && center >= hi+halfSize-epsilon {
			target = max(target, hi+halfSize)
		}
	}
	return target
}
