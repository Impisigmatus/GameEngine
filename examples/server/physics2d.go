package main

import "github.com/Impisigmatus/GameEngine/examples/server/protocol"

const (
	playerHalfExtent = 0.14
	gravity          = -3.0
)

type aabb2 struct {
	minX, minY, maxX, maxY float64
}

var sceneColliders = [...]aabb2{
	{-1.6, -0.85, 1.6, -0.75},
	{-1.6, -0.75, -1.45, 0.8},
	{1.45, -0.75, 1.6, 0.8},
	{-0.3, -0.45, 0.3, -0.35},
}

func sceneGeometry() []*protocol.StaticCollider2D {
	geometry := make([]*protocol.StaticCollider2D, 0, len(sceneColliders))
	for _, box := range sceneColliders {
		geometry = append(geometry, &protocol.StaticCollider2D{
			MinX: float32(box.minX), MinY: float32(box.minY),
			MaxX: float32(box.maxX), MaxY: float32(box.maxY),
		})
	}
	return geometry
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
	p.x, _ = sweep(p.x, p.y, float64(horizontal)*dt, obstacles, false)
	p.vy += gravity * dt
	var blocked bool
	p.y, blocked = sweep(p.y, p.x, p.vy*dt, obstacles, true)
	if blocked {
		p.vy = 0
	}
}
