package main

const practiceHealth uint32 = 3

type practiceState struct {
	health            uint32
	invulnerableUntil uint64
	offset            float32
}

func newPracticeState() practiceState {
	return practiceState{health: practiceHealth}
}

func practiceBounds() aabb2 {
	return aabb2{-0.10, -0.40, 0.10, -0.14}
}

func (target *practiceState) update(tick uint64) {
	if target.health == 0 && tick >= target.invulnerableUntil {
		*target = newPracticeState()
	}
}

func (target *practiceState) attack(x, y float32, tick, hz uint64) {
	if target.health == 0 || tick < target.invulnerableUntil {
		return
	}
	bounds := practiceBounds()
	left, right := float32(bounds.minX)+target.offset, float32(bounds.maxX)+target.offset
	if x+0.48 <= left || x-0.48 >= right || y+0.15 <= float32(bounds.minY) || y-0.15 >= float32(bounds.maxY) {
		return
	}
	target.health--
	target.invulnerableUntil = tick + 4*(hz/20)
	if x <= target.offset {
		target.offset = min(target.offset+0.125, 0.25)
	} else {
		target.offset = max(target.offset-0.125, -0.25)
	}
}
