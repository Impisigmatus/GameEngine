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
	tileSize = 0.25
	halfSize = 0.085
	speed    = 1.65
)

type vec struct{ x, y float32 }
type box struct{ min, max vec }

type level struct {
	walls   []box
	spawns  []vec
	bounds  box
	encoded []byte
}

func parseLevel(data []byte) (level, error) {
	var document struct {
		Version int
		Rows    []string
	}
	if err := json.Unmarshal(data, &document); err != nil {
		return level{}, err
	}
	invalid := errors.New("invalid top-down map")
	h := len(document.Rows)
	if document.Version != 1 || h < 3 || h > 64 {
		return level{}, invalid
	}
	w := len(document.Rows[0])
	if w < 3 || w > 64 {
		return level{}, invalid
	}
	left, top := -float32(w)*tileSize/2, float32(h)*tileSize/2
	result := level{bounds: box{vec{left, -top}, vec{-left, top}}, encoded: data}
	for y, row := range document.Rows {
		if len(row) != w {
			return level{}, invalid
		}
		for x := range w {
			cellLeft, cellTop := left+float32(x)*tileSize, top-float32(y)*tileSize
			switch row[x] {
			case '#':
				result.walls = append(result.walls, box{vec{cellLeft, cellTop - tileSize}, vec{cellLeft + tileSize, cellTop}})
			case 'S':
				result.spawns = append(result.spawns, vec{cellLeft + tileSize/2, cellTop - tileSize/2})
			case '.':
			default:
				return level{}, invalid
			}
		}
	}
	if len(result.spawns) == 0 {
		return level{}, invalid
	}
	return result, nil
}

func (l level) move(p vec, x, y int32, seconds float32) vec {
	magnitude := max(1, float32(math.Sqrt(float64(x*x+y*y))))
	deltaX := float32(x) / magnitude * speed * seconds
	deltaY := float32(y) / magnitude * speed * seconds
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
