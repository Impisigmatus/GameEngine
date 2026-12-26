package main

import "github.com/Impisigmatus/GameEngine/examples/server/protocol"

const (
	playerHalfExtent = 0.14
	gravity          = -3.0
	jumpSpeed        = 2.1
)

type aabb2 struct {
	minX, minY, maxX, maxY float64
}

type level struct {
	colliders []aabb2
	tiles     *tilemap
	exit      aabb2
	spawnSide float64
}

var levels = [...]level{
	newLevel(tileRect{38, 23, 53, 25}, 0.36, 1.05, -1),
	newLevel(tileRect{11, 21, 26, 23}, -0.98, -0.36, 1),
}

func newLevel(platform tileRect, exitLeft, exitRight, spawnSide float64) level {
	tiles := makeTilemap(platform)
	platformTop := platform.bounds().maxY
	return level{
		colliders: tiles.colliders(),
		tiles:     &tiles,
		exit:      aabb2{exitLeft, platformTop, exitRight, platformTop + 0.39},
		spawnSide: spawnSide,
	}
}

func (l level) spawn(slot int) (float64, float64) {
	return l.spawnSide * (1.26 - float64(slot%4)*0.36), 0.25 + float64(slot/4)*0.17
}

func (l level) valid() bool {
	if len(l.colliders) == 0 || len(l.colliders) > 64 || l.exit.minX >= l.exit.maxX || l.exit.minY >= l.exit.maxY {
		return false
	}
	supported := false
	for _, box := range l.colliders {
		if !(box.minX < box.maxX && box.minY < box.maxY) {
			return false
		}
		if box.maxY == l.exit.minY && box.minX <= l.exit.minX && box.maxX >= l.exit.maxX {
			supported = true
		}
		for slot := range maxPlayers {
			x, y := l.spawn(slot)
			if x > box.minX-playerHalfExtent && x < box.maxX+playerHalfExtent &&
				y > box.minY-playerHalfExtent && y < box.maxY+playerHalfExtent {
				return false
			}
		}
	}
	return supported
}

func (box aabb2) bounds() *protocol.StaticCollider2D {
	return &protocol.StaticCollider2D{
		MinX: float32(box.minX), MinY: float32(box.minY),
		MaxX: float32(box.maxX), MaxY: float32(box.maxY),
	}
}

func (l level) geometry(id uint32) *protocol.Scene {
	scene := &protocol.Scene{Id: id, PlayerHalfExtent: playerHalfExtent, Exit: l.exit.bounds(), Tilemap: l.tiles.wire()}
	for _, box := range l.colliders {
		scene.StaticColliders = append(scene.StaticColliders, box.bounds())
	}
	return scene
}

// sweep stops the center at the first face along one axis. Expanding the face
// by the half extent keeps touching bodies outside the obstacle.
func sweep(center, perpendicular, delta float64, obstacles []aabb2, vertical bool) (float64, bool) {
	target := center + delta
	blocked := false
	for _, box := range obstacles {
		min, max := box.minX, box.maxX
		crossMin, crossMax := box.minY, box.maxY
		if vertical {
			min, max, crossMin, crossMax = crossMin, crossMax, min, max
		}
		if perpendicular <= crossMin-playerHalfExtent || perpendicular >= crossMax+playerHalfExtent {
			continue
		}
		near, far := min-playerHalfExtent, max+playerHalfExtent
		if delta > 0 && center <= near && target >= near {
			target, blocked = near, true
		}
		if delta < 0 && center >= far && target <= far {
			target, blocked = far, true
		}
	}
	return target, blocked
}

func advancePlayer(p *player, obstacles []aabb2, dt float64, horizontal int32) {
	if p.jumpPending && p.grounded {
		p.vy = jumpSpeed
	}
	p.jumpPending = false
	nextX, _ := sweep(p.x, p.y, float64(horizontal)*dt, obstacles, false)
	p.walking = nextX != p.x
	p.x = nextX
	p.vy += gravity * dt
	var blocked bool
	p.y, blocked = sweep(p.y, p.x, p.vy*dt, obstacles, true)
	p.grounded = blocked && p.vy < 0
	if blocked {
		p.vy = 0
	}
}
