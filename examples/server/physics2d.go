package main

import (
	"math"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

const (
	playerHalfExtent   = 0.14
	gravity            = -3.0
	jumpSpeed          = 2.1
	crouchedHalfHeight = 0.075
)

type aabb2 struct {
	minX, minY, maxX, maxY float64
}

type level struct {
	colliders []aabb2
	ladders   []aabb2
	tiles     *tilemap
	exit      aabb2
	spawns    [maxPlayers][2]float64
	slope     slope2
	moving    aabb2
	travel    float64
	zone      aabb2
}

func (l level) spawn(slot int) (float64, float64) {
	return l.spawns[slot][0], l.spawns[slot][1]
}

// Bring the first players back on the side of the moving-platform checkpoint.
func (l level) checkpointSpawn(slot int) (float64, float64) {
	// The first two positions are near the checkpoint zone on the spawn side.
	order := [...]int{2, 0, 4, 6, 3, 1, 5, 7}
	return l.spawn(order[slot%8] + slot/8*8)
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
		if math.Abs(box.maxY-l.exit.minY) <= contactTolerance && box.minX <= l.exit.minX && box.maxX >= l.exit.maxX {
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
	return supported && l.slope.leftX < l.slope.rightX &&
		l.moving.minX < l.moving.maxX && l.moving.minY < l.moving.maxY &&
		l.zone.minX < l.zone.maxX && l.zone.minY < l.zone.maxY
}

func (box aabb2) bounds() *protocol.StaticCollider2D {
	return &protocol.StaticCollider2D{
		MinX: float32(box.minX), MinY: float32(box.minY),
		MaxX: float32(box.maxX), MaxY: float32(box.maxY),
	}
}

func (l level) geometry(id uint32) *protocol.Scene {
	scene := &protocol.Scene{Id: id, PlayerHalfExtent: playerHalfExtent, Exit: l.exit.bounds(), Tilemap: l.tiles.wire()}
	scene.CrouchedHalfHeight = crouchedHalfHeight
	scene.Slopes = []*protocol.Slope{{
		LeftX: float32(l.slope.leftX), LeftY: float32(l.slope.leftY), RightX: float32(l.slope.rightX), RightY: float32(l.slope.rightY),
	}}
	scene.Zones = []*protocol.Zone{{Id: 1, Bounds: l.zone.bounds()}}
	for _, box := range l.colliders {
		scene.StaticColliders = append(scene.StaticColliders, box.bounds())
	}
	for _, ladder := range l.ladders {
		scene.Ladders = append(scene.Ladders, ladder.bounds())
	}
	scene.PlatformOrigin = l.moving.bounds()
	scene.PlatformTravel = float32(l.travel)
	return scene
}

// sweep stops the center at the first face along one axis. Expanding the face
// by the half extent keeps touching bodies outside the obstacle.
func sweep(center, perpendicular, delta float64, obstacles []aabb2, vertical bool, halfHeight float64) (float64, bool) {
	target := center + delta
	blocked := false
	for _, box := range obstacles {
		min, max := box.minX, box.maxX
		crossMin, crossMax := box.minY, box.maxY
		extent, crossExtent := playerHalfExtent, halfHeight
		if vertical {
			min, max, crossMin, crossMax = crossMin, crossMax, min, max
			extent, crossExtent = crossExtent, extent
		}
		if perpendicular <= crossMin-crossExtent+contactTolerance || perpendicular >= crossMax+crossExtent-contactTolerance {
			continue
		}
		near, far := min-extent, max+extent
		if delta > 0 && center <= near+contactTolerance && target >= near {
			target, blocked = near, true
		}
		if delta < 0 && center >= far-contactTolerance && target <= far {
			target, blocked = far, true
		}
	}
	return target, blocked
}

const contactTolerance = 1e-9

type slope2 struct{ leftX, leftY, rightX, rightY float64 }

func (s slope2) height(x float64) (float64, bool) {
	if s.leftX >= s.rightX || x < s.leftX || x > s.rightX {
		return 0, false
	}
	return s.leftY + (s.rightY-s.leftY)*(x-s.leftX)/(s.rightX-s.leftX), true
}

func (s slope2) edgeHeight(start, end float64) (float64, bool) {
	if s.leftX < s.rightX && start >= s.leftX && start <= s.rightX {
		if end < s.leftX {
			return s.leftY, true
		}
		if end > s.rightX {
			return s.rightY, true
		}
	}
	return 0, false
}

func (l level) platform(tick uint64) aabb2 {
	return l.platformAt(tick, 20)
}

func (l level) platformAt(tick, hz uint64) aabb2 {
	// A two-second trip in each direction, based entirely on the scene tick.
	phase := float64(tick%(hz*4)) / float64(hz*2)
	delta := l.travel * (1 - math.Abs(phase-1))
	box := l.moving
	box.minX += delta
	box.maxX += delta
	return box
}

func (p *player) halfHeight() float64 {
	if p.crouched {
		return crouchedHalfHeight
	}
	return playerHalfExtent
}

func (p *player) bounds() aabb2 {
	return aabb2{p.x - playerHalfExtent, p.y - p.halfHeight(), p.x + playerHalfExtent, p.y + p.halfHeight()}
}

func (box aabb2) overlaps(other aabb2) bool {
	return box.minX < other.maxX-contactTolerance && box.maxX > other.minX+contactTolerance &&
		box.minY < other.maxY-contactTolerance && box.maxY > other.minY+contactTolerance
}

func overlapsAny(box aabb2, obstacles []aabb2) bool {
	for _, obstacle := range obstacles {
		if box.overlaps(obstacle) {
			return true
		}
	}
	return false
}

func (p *player) setCrouch(wanted bool, obstacles []aabb2) {
	if p.crouched == wanted {
		return
	}
	old := p.halfHeight()
	p.crouched = wanted
	p.y += p.halfHeight() - old
	if !wanted && overlapsAny(p.bounds(), obstacles) {
		p.y += old - p.halfHeight()
		p.crouched = true
	}
}

type characterAssist struct {
	coyoteTicks, jumpBufferTicks uint32
	climbing                     bool
}

const (
	coyoteWindow     = 2
	jumpBufferWindow = 2
	climbSpeed       = 0.7
)

func advancePlayer(p *player, obstacles []aabb2, dt float64, horizontal int32, level level, platform, previous aabb2) {
	advanceCharacter(p, obstacles, dt, horizontal, 0, level, platform, previous, nil)
}

func advanceCharacter(p *player, obstacles []aabb2, dt float64, horizontal, vertical int32, level level, platform, previous aabb2, assist *characterAssist) {
	// The platform is one-way. Only an established rider is carried, and
	// a blocked displacement never pushes their collider through a solid.
	if p.onPlatform {
		p.x, _ = sweep(p.x, p.y, platform.minX-previous.minX, obstacles, false, p.halfHeight())
	}
	wasGrounded := p.grounded
	jumpPressed := p.jumpPending
	wantsJump, canJump := jumpPressed, p.grounded
	if assist != nil {
		if p.grounded {
			assist.coyoteTicks = coyoteWindow
		}
		if jumpPressed {
			assist.jumpBufferTicks = jumpBufferWindow
		}
		wantsJump = wantsJump || assist.jumpBufferTicks > 0
		canJump = canJump || assist.coyoteTicks > 0 || assist.climbing
	}
	jumped := wantsJump && canJump && !p.crouched
	if jumped {
		p.vy = jumpSpeed
		p.grounded = false
		p.onSlope = false
		if assist != nil {
			*assist = characterAssist{}
		}
	}
	p.jumpPending = false

	speed := 1.15
	if p.crouched {
		speed = 0.58
	}
	if assist != nil {
		horizontal = max(-1, min(1, horizontal))
	}
	desired := float64(horizontal) * speed
	// Apply acceleration with input and stronger braking on the ground.
	rate := 20.0
	if horizontal == 0 && p.grounded {
		rate = 28
	}
	p.vx += math.Max(-rate*dt, math.Min(rate*dt, desired-p.vx))

	startX := p.x
	nextX, blockedX := sweep(p.x, p.y, p.vx*dt, obstacles, false, p.halfHeight())
	if blockedX {
		p.vx = 0
	}
	half := p.halfHeight()
	nextSlopeY, slopeUnder := level.slope.height(nextX)

	wasOnSlope := p.onSlope
	p.onSlope = false
	supportY, hasSupport := nextSlopeY, slopeUnder
	if assist != nil && wasOnSlope && !slopeUnder && platform.minX < platform.maxX &&
		nextX > platform.minX-playerHalfExtent && nextX < platform.maxX+playerHalfExtent {
		if edge, ok := level.slope.edgeHeight(startX, nextX); ok && math.Abs(edge-platform.maxY) <= 1e-6 {
			supportY, hasSupport = edge, true
		}
	}
	if wasOnSlope && hasSupport {
		rise := supportY + half - p.y
		adjusted, stopped := sweep(p.y, nextX, rise, obstacles, true, half)
		if !stopped || math.Abs(adjusted-(supportY+half)) < contactTolerance {
			p.y = supportY + half
		} else {
			nextX = startX
			nextSlopeY, slopeUnder = level.slope.height(startX)
			p.vx = 0
		}
		p.onSlope = assist == nil || slopeUnder
	}
	p.x = nextX
	p.walking = nextX != startX

	var ladder *aabb2
	if assist != nil && !jumped && !p.crouched && (vertical != 0 || assist.climbing) {
		half := p.halfHeight()
		for i := range level.ladders {
			bounds := &level.ladders[i]
			if p.x >= bounds.minX && p.x <= bounds.maxX &&
				p.y >= bounds.minY-half && p.y <= bounds.maxY+half {
				ladder = bounds
				break
			}
		}
	}
	if assist != nil {
		assist.climbing = ladder != nil
	}
	if ladder != nil {
		p.vy = float64(max(-1, min(1, vertical))) * climbSpeed
	} else {
		p.vy += gravity * dt
	}
	nextY, blockedY := sweep(p.y, p.x, p.vy*dt, obstacles, true, half)
	reachedLadderEnd := false
	if ladder != nil {
		clamped := max(ladder.minY-half, min(ladder.maxY+half, nextY))
		reachedLadderEnd = clamped != nextY
		nextY = clamped
	}
	p.grounded = blockedY && p.vy < 0
	p.onPlatform = false
	if p.vy < 0 {
		if slopeUnder && (p.onSlope || p.y-half >= nextSlopeY-contactTolerance) &&
			nextY <= nextSlopeY+half {
			nextY, p.grounded, p.onSlope = nextSlopeY+half, true, true
		}
		if platform.minX < platform.maxX &&
			p.x > platform.minX-playerHalfExtent && p.x < platform.maxX+playerHalfExtent &&
			p.y-half >= platform.maxY-contactTolerance && nextY <= platform.maxY+half {
			nextY, p.grounded, p.onSlope, p.onPlatform = platform.maxY+half, true, false, true
		}
	}
	p.y = nextY
	if blockedY || p.grounded || reachedLadderEnd {
		p.vy = 0
	}
	if assist != nil {
		if !p.grounded && (!wasGrounded || jumped) && assist.coyoteTicks > 0 {
			assist.coyoteTicks--
		}
		if !jumpPressed && (wasGrounded || !p.grounded) && assist.jumpBufferTicks > 0 {
			assist.jumpBufferTicks--
		}
	}
}
