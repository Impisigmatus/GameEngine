package main

import (
	"bufio"
	"encoding/json"
	"errors"
	"fmt"
	"hash/fnv"
	"io"
	"math"
	"time"
)

const replayTolerance = 1e-6

type traceHeader struct {
	Version int    `json:"version"`
	Hz      uint64 `json:"simulation_hz"`
	LevelID uint64 `json:"level_digest"`
}

type traceState struct {
	X, Y, VX, VY                            float64
	Grounded, Crouched, OnSlope, OnPlatform bool
	Jump                                    bool
	RespawnEpoch                            uint64
	CoyoteTicks, JumpBufferTicks            uint32
	Climbing                                bool
}

type traceTarget struct {
	Health            uint32
	InvulnerableUntil uint64
	Offset            float32
}

func captureTarget(target practiceState) traceTarget {
	return traceTarget{target.health, target.invulnerableUntil, target.offset}
}

type traceStep struct {
	Room, Player, Tick, Transition, SceneTick uint64
	AtNS, FirstInputAtNS                      int64
	Sequence                                  uint64
	Horizontal, Vertical                      int32
	Crouch                                    bool
	Slot, Checkpoint                          int
	Reset                                     bool
	Before, After                             traceState
	Attack                                    bool
	TargetBefore, TargetAfter                 traceTarget
	Obstacles                                 [][4]float64
}

type tickMeasurement struct {
	AtNS, CPUTimeNS int64
}

type traceRecord struct {
	Step *traceStep       `json:"step,omitempty"`
	Tick *tickMeasurement `json:"tick,omitempty"`
}

// Collect bounded in-memory samples so file I/O does not run on the simulation tick.
type traceWriter struct {
	hz       uint64
	records  []traceRecord
	overflow bool
}

func (w *traceWriter) add(r traceRecord) {
	if len(w.records) >= 100_000 {
		w.overflow = true
		return
	}
	w.records = append(w.records, r)
}

func digestLevels() uint64 {
	h := fnv.New64a()
	_, _ = h.Write(platformerLevels)
	return h.Sum64()
}

func captureState(p *player) traceState {
	return traceState{p.x, p.y, p.vx, p.vy, p.grounded, p.crouched, p.onSlope, p.onPlatform, p.jumpPending, p.respawnEpoch, p.movement.coyoteTicks, p.movement.jumpBufferTicks, p.movement.climbing}
}

func (w *traceWriter) capture(sim *world, room, id uint64, now time.Time, horizontal, vertical int32, crouch bool, p *player, obstacles []aabb2) traceStep {
	t := traceStep{
		Room: room, Player: id, Tick: sim.tick, Transition: sim.transition, SceneTick: sim.sceneTick,
		AtNS: now.UnixNano(), Sequence: p.inputSequence, Horizontal: horizontal, Vertical: vertical, Crouch: crouch, Before: captureState(p),
		Attack: p.attackSequence > p.acknowledgedAttack, TargetBefore: captureTarget(sim.practice),
		Obstacles: make([][4]float64, len(obstacles)), Slot: p.slot, Checkpoint: sim.checkpoint, Reset: p.traceReset,
	}
	p.traceReset = false
	if p.acknowledgedInput != p.inputSequence {
		t.FirstInputAtNS = p.lastInput.UnixNano()
	}
	for i, box := range obstacles {
		t.Obstacles[i] = [4]float64{box.minX, box.minY, box.maxX, box.maxY}
	}
	return t
}

func (w *traceWriter) complete(t traceStep, p *player, target practiceState) {
	t.After = captureState(p)
	t.TargetAfter = captureTarget(target)
	w.add(traceRecord{Step: &t})
}

func (w *traceWriter) tick(at time.Time, elapsed time.Duration) {
	w.add(traceRecord{Tick: &tickMeasurement{at.UnixNano(), elapsed.Nanoseconds()}})
}

func (w *traceWriter) write(output io.Writer) error {
	if w.overflow {
		return errors.New("replay trace exceeded 100000 records")
	}
	buffer := bufio.NewWriter(output)
	encoder := json.NewEncoder(buffer)
	if err := encoder.Encode(traceHeader{3, w.hz, digestLevels()}); err != nil {
		return err
	}
	for _, record := range w.records {
		if err := encoder.Encode(record); err != nil {
			return err
		}
	}
	return buffer.Flush()
}

func replay(input io.Reader) (int, error) {
	scanner := bufio.NewScanner(input)
	if !scanner.Scan() {
		return 0, errors.New("missing replay header")
	}
	var header traceHeader
	if err := json.Unmarshal(scanner.Bytes(), &header); err != nil {
		return 0, err
	}
	if (header.Version != 2 && header.Version != 3) || (header.Hz != 20 && header.Hz != 60) || header.LevelID != digestLevels() {
		return 0, errors.New("incompatible replay version, frequency, or level digest")
	}
	type cursor struct {
		tick, transition, sceneTick uint64
		state                       traceState
	}
	previousSteps := make(map[[2]uint64]cursor)
	type targetCursor struct {
		tick, transition uint64
		state            practiceState
	}
	targets := make(map[uint64]targetCursor)
	count := 0
	for line := 2; scanner.Scan(); line++ {
		var record traceRecord
		if err := json.Unmarshal(scanner.Bytes(), &record); err != nil {
			return count, fmt.Errorf("line %d: %w", line, err)
		}
		if (record.Step == nil) == (record.Tick == nil) {
			return count, fmt.Errorf("line %d: expected exactly one record type", line)
		}
		if record.Step == nil {
			continue
		}
		t := record.Step
		if t.SceneTick == 0 || t.Tick == 0 || t.Horizontal < -1 || t.Horizontal > 1 || t.Vertical < -1 || t.Vertical > 1 || t.Slot < 0 || t.Slot >= maxPlayers || t.Checkpoint < 0 || t.Checkpoint > 1 {
			return count, fmt.Errorf("line %d: invalid tick or input", line)
		}
		scene := levels[t.Transition%uint64(len(levels))]
		platform := scene.platformAt(t.SceneTick, header.Hz)
		previous := scene.platformAt(t.SceneTick-1, header.Hz)
		obstacles := make([]aabb2, 0, len(t.Obstacles)+1)
		for _, box := range t.Obstacles {
			obstacles = append(obstacles, aabb2{box[0], box[1], box[2], box[3]})
		}
		if len(obstacles) < len(scene.colliders) {
			return count, fmt.Errorf("line %d: missing level colliders", line)
		}
		key := [2]uint64{t.Room, t.Player}
		s := t.Before
		if prior, exists := previousSteps[key]; exists {
			if prior.tick >= t.Tick {
				return count, fmt.Errorf("line %d: unordered player ticks", line)
			}
			if !t.Reset && t.Transition == prior.transition {
				if t.Tick != prior.tick+1 || t.SceneTick != prior.sceneTick+1 {
					return count, fmt.Errorf("line %d: missing player ticks without an explicit reset", line)
				}
				state := prior.state
				state.Jump = s.Jump // A newly accepted input may set a jump edge.
				if !sameTraceState(s, state) {
					return count, fmt.Errorf("tick %d, player %d: pre-step checkpoint diverged: recorded %+v, reproduced %+v", t.Tick, t.Player, s, state)
				}
				s = state
			}
		} else if !t.Reset {
			return count, fmt.Errorf("line %d: missing initial player checkpoint", line)
		}
		p := player{x: s.X, y: s.Y, vx: s.VX, vy: s.VY, grounded: s.Grounded, crouched: s.Crouched,
			onSlope: s.OnSlope, onPlatform: s.OnPlatform, jumpPending: s.Jump, slot: t.Slot, respawnEpoch: s.RespawnEpoch,
			movement: characterAssist{coyoteTicks: s.CoyoteTicks, jumpBufferTicks: s.JumpBufferTicks, climbing: s.Climbing}}
		p.setCrouch(t.Crouch, append(obstacles, platform))
		if header.Version == 2 {
			advancePlayer(&p, obstacles, 1/float64(header.Hz), t.Horizontal, scene, platform, previous)
		} else {
			advanceWorldPlayer(&p, obstacles, 1/float64(header.Hz), t.Horizontal, t.Vertical, scene, platform, previous)
			prior, exists := targets[t.Room]
			target := prior.state
			if exists && (t.Tick < prior.tick || t.Transition < prior.transition || (t.Tick == prior.tick && t.Transition != prior.transition)) {
				return count, fmt.Errorf("line %d: unordered practice target checkpoint", line)
			}
			if !exists || t.Transition != prior.transition {
				target = newPracticeState()
			} else if t.Tick != prior.tick {
				target.update(t.SceneTick)
			}
			if captureTarget(target) != t.TargetBefore {
				return count, fmt.Errorf("tick %d, player %d: pre-step practice target diverged", t.Tick, t.Player)
			}
			if t.Attack && p.y >= respawnY {
				target.attack(float32(p.x), float32(p.y), t.SceneTick, header.Hz)
			}
			if captureTarget(target) != t.TargetAfter {
				return count, fmt.Errorf("tick %d, player %d: practice target diverged", t.Tick, t.Player)
			}
			targets[t.Room] = targetCursor{t.Tick, t.Transition, target}
		}
		if p.y < respawnY {
			w := world{transition: t.Transition, checkpoint: t.Checkpoint}
			x, y := w.spawn(t.Slot)
			y = respawnHeight(x, y, func(body aabb2) bool {
				return overlapsAny(body, obstacles[len(scene.colliders):])
			})
			p.resetRespawnPosition(x, y)
		}
		actual, expected := captureState(&p), t.After
		if !sameTraceState(actual, expected) {
			return count, fmt.Errorf("divergence at room %d, player %d, tick %d, input %d (horizontal=%d crouch=%t): got %+v, want %+v",
				t.Room, t.Player, t.Tick, t.Sequence, t.Horizontal, t.Crouch, actual, expected)
		}
		previousSteps[key] = cursor{t.Tick, t.Transition, t.SceneTick, actual}
		count++
	}
	if err := scanner.Err(); err != nil {
		return count, err
	}
	if count == 0 {
		return 0, errors.New("replay contains no player steps")
	}
	return count, nil
}

func sameTraceState(actual, expected traceState) bool {
	return math.Abs(actual.X-expected.X) <= replayTolerance && math.Abs(actual.Y-expected.Y) <= replayTolerance &&
		math.Abs(actual.VX-expected.VX) <= replayTolerance && math.Abs(actual.VY-expected.VY) <= replayTolerance &&
		actual.Grounded == expected.Grounded && actual.Crouched == expected.Crouched &&
		actual.OnSlope == expected.OnSlope && actual.OnPlatform == expected.OnPlatform &&
		actual.Jump == expected.Jump && actual.RespawnEpoch == expected.RespawnEpoch &&
		actual.CoyoteTicks == expected.CoyoteTicks && actual.JumpBufferTicks == expected.JumpBufferTicks &&
		actual.Climbing == expected.Climbing
}
