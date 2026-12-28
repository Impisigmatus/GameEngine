package main

import "github.com/Impisigmatus/GameEngine/examples/server/protocol"

const (
	mapColumns = 64
	mapRows    = 33
	tileUnits  = 20
)

type tileRect struct{ left, top, right, bottom int }

type tilemap struct {
	background [mapColumns * mapRows]byte
	solids     [mapColumns * mapRows]byte
}

func (m *tilemap) fill(rect tileRect, tile byte) {
	for row := rect.top; row < rect.bottom; row++ {
		for column := rect.left; column < rect.right; column++ {
			m.solids[row*mapColumns+column] = tile
		}
	}
}

func (rect tileRect) bounds() aabb2 {
	return aabb2{
		float64(rect.left-32) / tileUnits,
		float64(16-rect.bottom) / tileUnits,
		float64(rect.right-32) / tileUnits,
		float64(16-rect.top) / tileUnits,
	}
}

// Greedily merge solid cells into disjoint rectangles, starting from the floor.
func (m tilemap) colliders() []aabb2 {
	var colliders []aabb2
	solid := func(row, col int) bool { return m.solids[row*mapColumns+col] != 0 }
	for row := mapRows - 1; row >= 0; row-- {
		for column := range mapColumns {
			if !solid(row, column) {
				continue
			}
			right := column + 1
			for right < mapColumns && solid(row, right) {
				right++
			}
			top := row
			for top > 0 {
				full := true
				for candidate := column; candidate < right; candidate++ {
					if !solid(top-1, candidate) {
						full = false
						break
					}
				}
				if !full {
					break
				}
				top--
			}
			rect := tileRect{column, top, right, row + 1}
			m.fill(rect, 0)
			colliders = append(colliders, rect.bounds())
		}
	}
	return colliders
}

func (m *tilemap) wire() *protocol.Tilemap {
	return &protocol.Tilemap{
		Columns: mapColumns, Rows: mapRows,
		OriginX: -32.0 / tileUnits, OriginY: 16.0 / tileUnits, TileSize: 1.0 / tileUnits,
		Layers: []*protocol.TileLayer{
			{Order: -20, Cells: m.background[:]},
			{Order: -10, Cells: m.solids[:], Solid: true},
		},
	}
}
