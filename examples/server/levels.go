package main

import (
	"bytes"
	_ "embed"
	"encoding/json"
	"fmt"
	"io"
)

//go:embed levels/platformer.v1.json
var platformerLevels []byte

var levels = loadEmbeddedLevels()

type levelBounds struct {
	MinX *float64 `json:"min_x"`
	MinY *float64 `json:"min_y"`
	MaxX *float64 `json:"max_x"`
	MaxY *float64 `json:"max_y"`
}

func (b levelBounds) bounds() (aabb2, bool) {
	if !validCoordinate(b.MinX) || !validCoordinate(b.MinY) || !validCoordinate(b.MaxX) || !validCoordinate(b.MaxY) {
		return aabb2{}, false
	}
	return aabb2{*b.MinX, *b.MinY, *b.MaxX, *b.MaxY}, true
}

type levelExport struct {
	ID         int          `json:"id"`
	Background []*uint8     `json:"background"`
	Solids     []*uint8     `json:"solids"`
	Exit       levelBounds  `json:"exit"`
	Checkpoint levelBounds  `json:"checkpoint"`
	Platform   levelBounds  `json:"platform"`
	Travel     *float64     `json:"platform_travel_x"`
	Slope      [][]*float64 `json:"slope"`
	Spawns     [][]*float64 `json:"spawns"`
}

func loadEmbeddedLevels() [2]level {
	decoded, err := decodeLevels(platformerLevels)
	if err != nil {
		panic(fmt.Errorf("embedded platformer levels: %w", err))
	}
	return decoded
}

func decodeLevels(data []byte) ([2]level, error) {
	var document struct {
		Version int           `json:"version"`
		Levels  []levelExport `json:"levels"`
	}
	var decoded [2]level
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err := decoder.Decode(&document); err != nil {
		return decoded, err
	}
	if err := decoder.Decode(new(any)); err != io.EOF {
		return decoded, fmt.Errorf("unexpected data after platformer document")
	}
	if document.Version != 1 || len(document.Levels) != len(decoded) {
		return decoded, fmt.Errorf("expected version 1 and two platformer levels")
	}
	for index, source := range document.Levels {
		if source.ID != index+1 {
			return decoded, fmt.Errorf("expected level ID %d, got %d", index+1, source.ID)
		}
		l, err := source.level()
		if err != nil {
			return decoded, fmt.Errorf("level %d: %w", source.ID, err)
		}
		decoded[index] = l
	}
	return decoded, nil
}

const maxSpawnX = float64(mapColumns/2)/tileUnits - playerHalfExtent

func (source levelExport) level() (level, error) {
	var l level
	tiles := new(tilemap)
	if len(source.Background) != len(tiles.background) || len(source.Solids) != len(tiles.solids) {
		return l, fmt.Errorf("invalid tile layer length")
	}
	for i, tile := range source.Background {
		if tile == nil || (*tile != 0 && *tile != 4) {
			return l, fmt.Errorf("invalid background tile at index %d", i)
		}
		tiles.background[i] = *tile
	}
	for i, tile := range source.Solids {
		if tile == nil || *tile > 3 {
			return l, fmt.Errorf("invalid solid tile at index %d", i)
		}
		tiles.solids[i] = *tile
	}

	if len(source.Slope) != 2 || !validPoint(source.Slope[0]) || !validPoint(source.Slope[1]) {
		return l, fmt.Errorf("expected two slope endpoints")
	}
	if len(source.Spawns) != len(l.spawns) {
		return l, fmt.Errorf("invalid spawn count")
	}
	for slot, spawn := range source.Spawns {
		if !validPoint(spawn) || *spawn[0] < -maxSpawnX || *spawn[0] > maxSpawnX || *spawn[1] <= respawnY {
			return l, fmt.Errorf("invalid spawn at slot %d", slot)
		}
		l.spawns[slot] = [2]float64{*spawn[0], *spawn[1]}
	}

	exit, exitOK := source.Exit.bounds()
	checkpoint, checkpointOK := source.Checkpoint.bounds()
	platform, platformOK := source.Platform.bounds()
	if !exitOK || !checkpointOK || !platformOK || !validCoordinate(source.Travel) {
		return l, fmt.Errorf("missing exit, checkpoint or moving-platform geometry")
	}
	l.exit = exit
	l.zone = checkpoint
	l.moving = platform
	l.ladders = []aabb2{l.ladder()}
	l.travel = *source.Travel
	l.slope = slope2{*source.Slope[0][0], *source.Slope[0][1], *source.Slope[1][0], *source.Slope[1][1]}
	l.tiles = tiles
	l.colliders = tiles.colliders()
	if !l.valid() {
		return l, fmt.Errorf("invalid colliders, exit support, spawn positions or platform geometry")
	}
	if !validWireBounds(l.exit) || !validWireBounds(l.zone) || float32(l.slope.leftX) >= float32(l.slope.rightX) {
		return l, fmt.Errorf("exit, checkpoint or slope collapses at network precision")
	}
	for tick := uint64(0); tick < 80; tick++ {
		if !validWireBounds(l.platform(tick)) {
			return l, fmt.Errorf("moving platform collapses at network precision at tick %d", tick)
		}
	}
	return l, nil
}

func validPoint(point []*float64) bool {
	return len(point) == 2 && validCoordinate(point[0]) && validCoordinate(point[1])
}

func validCoordinate(coordinate *float64) bool {
	return coordinate != nil && *coordinate >= -4000 && *coordinate <= 4000
}

func validWireBounds(box aabb2) bool {
	return float32(box.minX) < float32(box.maxX) && float32(box.minY) < float32(box.maxY)
}

func (l level) ladder() aabb2 {
	center := (l.moving.minX + l.moving.maxX) * 0.5
	// Canonicalize the authoritative bounds to the precision of the wire.
	wire := func(value float64) float64 { return float64(float32(value)) }
	return aabb2{wire(center - 0.09), wire(-0.40), wire(center + 0.09), wire(l.moving.maxY + 0.10)}
}
