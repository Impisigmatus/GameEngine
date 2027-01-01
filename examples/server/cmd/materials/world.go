package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
)

const (
	side       = 256
	chunkSize  = 32
	across     = side / chunkSize
	chunkCount = across * across
	boundary   = 255
)

type rule struct {
	ID        *uint8
	Kind      string
	Viscosity *uint8
	Spread    *uint8
}

type catalog struct {
	revision uint32
	rules    [255]rule
}

func decodeStrict(data []byte, target any) error {
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(target); err != nil {
		return err
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return errors.New("trailing JSON")
	}
	return nil
}

func loadCatalog(data []byte) (catalog, error) {
	var doc struct {
		Version   uint32
		Revision  uint32
		Materials []rule
	}
	var result catalog
	if err := decodeStrict(data, &doc); err != nil {
		return result, err
	}
	if doc.Version != 1 || doc.Revision == 0 || len(doc.Materials) == 0 {
		return result, errors.New("unsupported catalog version, revision or empty catalog")
	}
	result.revision = doc.Revision
	for _, r := range doc.Materials {
		if r.ID == nil || r.Viscosity == nil || r.Spread == nil || *r.ID == 0 || *r.ID == boundary ||
			*r.Viscosity > 15 || *r.Spread > 15 || result.rules[*r.ID].ID != nil {
			return result, errors.New("invalid or duplicate material")
		}
		switch r.Kind {
		case "liquid", "granular":
		case "solid":
			if *r.Viscosity != 0 || *r.Spread != 0 {
				return result, errors.New("solid cannot move")
			}
		default:
			return result, errors.New("invalid material kind")
		}
		result.rules[*r.ID] = r
	}
	return result, nil
}

func (c *catalog) contains(id byte) bool {
	return id == 0 || (id != boundary && c.rules[id].ID != nil)
}

func (c *catalog) solid(id byte) bool {
	return id == boundary || c.rules[id].Kind == "solid"
}

type world struct {
	catalog  catalog
	seed     uint32
	tick     uint64
	cells    [side * side]byte
	quiet    [chunkCount]uint8
	unloaded [chunkCount]bool
}

func inside(x, y int) bool {
	return x > 0 && y > 0 && x < side-1 && y < side-1
}

func chunkAt(x, y int) int {
	return y/chunkSize*across + x/chunkSize
}

func chunkCell(chunk, offset int) int {
	x := chunk%across*chunkSize + offset%chunkSize
	y := chunk/across*chunkSize + offset/chunkSize
	return y*side + x
}

func (w *world) setCell(x, y int, id byte) bool {
	if !inside(x, y) || w.unloaded[chunkAt(x, y)] || !w.catalog.contains(id) {
		return false
	}
	index := y*side + x
	if w.cells[index] != id {
		w.cells[index] = id
		w.wake(chunkAt(x, y))
	}
	return true
}

func (w *world) wake(chunk int) {
	x, y := chunk%across, chunk/across
	for row := max(0, y-1); row <= min(across-1, y+1); row++ {
		for column := max(0, x-1); column <= min(across-1, x+1); column++ {
			w.quiet[row*across+column] = 0
		}
	}
}

func mix(value uint32) uint32 {
	value ^= value >> 16
	value *= 0x7feb352d
	value ^= value >> 15
	value *= 0x846ca68b
	return value ^ (value >> 16)
}

func (w *world) block(block [4]byte, noise uint32, optimistic bool) [4]byte {
	occupied := [2]bool{block[0] != 0, block[1] != 0}
	first := int(noise & 1)
	for _, column := range [2]int{first, first ^ 1} {
		id := block[column]
		if !occupied[column] || id == boundary {
			continue
		}
		r := &w.catalog.rules[id]
		if r.ID == nil || r.Kind == "solid" {
			continue
		}
		gravity := optimistic || (noise>>(16+column*4))&15 >= uint32(*r.Viscosity)
		spread := *r.Spread != 0 && (optimistic || (noise>>(4+column*4))&15 < uint32(*r.Spread))
		other := column ^ 1
		switch {
		case gravity && block[column+2] == 0:
			block[column], block[column+2] = block[column+2], block[column]
		case gravity && spread && block[other+2] == 0 && (!w.catalog.solid(block[column+2]) || !w.catalog.solid(block[other])):
			block[column], block[other+2] = block[other+2], block[column]
		case spread && r.Kind == "liquid" && block[column+2] != 0 && block[other] == 0:
			block[column], block[other] = block[other], block[column]
		}
	}
	return block
}

func (w *world) step() {
	w.tick++
	dx, dy := int(w.tick&1), int(w.tick>>1&1)
	var dirty [chunkCount]bool
	seed := w.seed ^ mix(uint32(w.tick))
	for owner, quiet := range w.quiet {
		left, top := owner%across*chunkSize, owner/across*chunkSize
		servicesBorder := w.unloaded[owner] &&
			((dx == 1 && left+chunkSize < side && !w.unloaded[owner+1]) ||
				(dy == 1 && top+chunkSize < side && !w.unloaded[owner+across]))
		if (w.unloaded[owner] && !servicesBorder) || (!w.unloaded[owner] && quiet >= 4) {
			continue
		}
		possible := false
		for y := top + dy; y < top+chunkSize && y+1 < side; y += 2 {
			for x := left + dx; x < left+chunkSize && x+1 < side; x += 2 {
				if servicesBorder && x+1 != left+chunkSize && y+1 != top+chunkSize {
					continue
				}
				indices := [4]int{y*side + x, y*side + x + 1, (y+1)*side + x, (y+1)*side + x + 1}
				before := [4]byte{w.cells[indices[0]], w.cells[indices[1]], w.cells[indices[2]], w.cells[indices[3]]}
				if servicesBorder || x == 0 || y == 0 || x+1 == side-1 || y+1 == side-1 ||
					x+1 == left+chunkSize || y+1 == top+chunkSize {
					for i, index := range indices {
						px, py := index%side, index/side
						if !inside(px, py) || w.unloaded[chunkAt(px, py)] {
							before[i] = boundary
						}
					}
				}
				after := w.block(before, mix(seed^uint32(indices[0])), false)
				if before != after {
					possible = true
					for i, value := range after {
						if before[i] != value {
							index := indices[i]
							w.cells[index] = value
							dirty[chunkAt(index%side, index/side)] = true
						}
					}
				} else if !possible {
					possible = w.block(before, 0, true) != before || w.block(before, 1, true) != before
				}
			}
		}
		if possible {
			w.quiet[owner] = 0
		} else {
			w.quiet[owner] = quiet + 1
		}
	}
	for index, changed := range dirty {
		if changed {
			w.wake(index)
		}
	}
}
