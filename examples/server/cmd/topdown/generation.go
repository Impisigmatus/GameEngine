package main

import (
	"errors"
	"fmt"
)

const generatorVersion = 1
const generatedSize = 64

type generationKey struct {
	Seed    uint64 `json:"seed"`
	Version uint32 `json:"version"`
}

func (key generationKey) mapID() string {
	return fmt.Sprintf("generated-v%d-%016x", key.Version, key.Seed)
}

// Fixed-width, unsigned operations must match the Rust generator. Each room's
// shape depends only on the seed and its chunk coordinates.
func roomShape(seed uint64, column, row int) uint64 {
	index := uint64(row*(generatedSize/chunkSize) + column + 1)
	value := seed + index*0x9e3779b97f4a7c15
	value = (value ^ (value >> 30)) * 0xbf58476d1ce4e5b9
	value = (value ^ (value >> 27)) * 0x94d049bb133111eb
	return value ^ (value >> 31)
}

func generatedCell(shape uint64, column, row int) byte {
	if column == 0 || row == 0 || column == generatedSize-1 || row == generatedSize-1 {
		return '#'
	}
	x, y := column%chunkSize, row%chunkSize
	const center = chunkSize / 2
	if x == center || y == center {
		if (column == center && (row == center-1 || row == center+1)) ||
			(row == center && (column == center-1 || column == center+1)) {
			return 'S'
		}
		return '.'
	}
	extent := func(shift uint) int { return 1 + int((shape>>shift)&3)%3 }
	if x < center-extent(0) || x > center+extent(2) ||
		y < center-extent(4) || y > center+extent(6) {
		return '#'
	}
	if (uint64(x+3*y)+(shape>>8))%5 == 0 {
		return '~'
	}
	return '.'
}

func generateLevel(seed uint64) (level, error) {
	key := generationKey{Seed: seed, Version: generatorVersion}
	document := mapDocument{Version: 1, ID: key.mapID()}
	for row := range generatedSize {
		cells := make([]byte, generatedSize)
		for column := range cells {
			cells[column] = generatedCell(roomShape(seed, column/chunkSize, row/chunkSize), column, row)
		}
		document.Rows = append(document.Rows, string(cells))
	}
	for row := range generatedSize / chunkSize {
		for column := range generatedSize / chunkSize {
			x, y := column*chunkSize+chunkSize/2, row*chunkSize+chunkSize/2
			document.Chests = append(document.Chests, mapChest{ID: fmt.Sprintf("chest-%d-%d", x, y), Column: x, Row: y})
		}
	}
	// The horizontal corridor through these points crosses a chunk boundary.
	left, right, row := 6, 12, 4
	document.Patrols = [][]patrolPoint{{{Column: &left, Row: &row}, {Column: &right, Row: &row}}}
	scene, err := buildLevel(document)
	if err != nil {
		return level{}, err
	}
	if !allWalkableCellsConnected(scene.nav, chunkSize/2, chunkSize/2) {
		return level{}, errors.New("generated world contains unreachable cells")
	}
	scene.generation = &key
	return scene, nil
}

func allWalkableCellsConnected(grid navGrid, column, row int) bool {
	start := grid.index(navCell{column, row})
	if start < 0 || grid.costs[start] == 0 {
		return false
	}
	visited := make([]bool, len(grid.costs))
	visited[start] = true
	queue := []int{start}
	for head := 0; head < len(queue); head++ {
		x, y := queue[head]%grid.width, queue[head]/grid.width
		for _, offset := range [...]navCell{{-1, 0}, {1, 0}, {0, -1}, {0, 1}} {
			next := grid.index(navCell{x + offset.x, y + offset.y})
			if next >= 0 && !visited[next] && grid.costs[next] != 0 {
				visited[next] = true
				queue = append(queue, next)
			}
		}
	}
	for i, cost := range grid.costs {
		if cost != 0 && !visited[i] {
			return false
		}
	}
	return true
}
