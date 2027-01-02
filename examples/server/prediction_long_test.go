package main

import (
	"fmt"
	"math"
	"os"
	"strconv"
	"strings"
	"testing"
)

const paritySteps = 3000

func longPredictionCase(scenario int, hz uint64, seed uint32, visit func(int, player)) {
	wire := func(value float32) float64 { return float64(value) }
	scene := level{colliders: []aabb2{{-1, wire(-.85), 1, -.75}}}
	spawn := func() player { return player{x: -.6, y: -.2} }
	switch scenario {
	case 1:
		scene.slope = slope2{-.5, -.5, .5, wire(-.3)}
	case 2:
		scene.moving = aabb2{wire(-.2), wire(.06), wire(.2), wire(.1)}
		scene.travel = wire(.1)
		spawn = func() player { return player{y: .4} }
	case 3:
		scene.colliders = append(scene.colliders, aabb2{wire(-.2), wire(-.54), wire(.2), wire(-.52)})
	}
	p := spawn()
	var horizontal int32
	var crouch bool
	for tick := 1; tick <= paritySteps; tick++ {
		seed ^= seed << 13
		seed ^= seed >> 17
		seed ^= seed << 5
		if tick%int(hz/5) == 1 {
			horizontal = int32(seed%3) - 1
			crouch = seed>>8&3 == 0
		}
		p.jumpPending = seed>>16&31 == 0
		platform := scene.platformAt(uint64(tick), hz)
		obstacles := scene.colliders
		if scenario == 2 {
			obstacles = append(obstacles, platform)
		}
		p.setCrouch(crouch, obstacles)
		advancePlayer(&p, scene.colliders, 1/float64(hz), horizontal, scene, platform, scene.platformAt(uint64(tick-1), hz))
		if p.y < respawnY {
			epoch := p.respawnEpoch + 1
			healthy := spawn()
			healthy.respawnEpoch = epoch
			p = healthy
		}
		visit(tick, p)
	}
}

func parityFlags(p player) int {
	flags := 0
	for bit, set := range []bool{p.grounded, p.crouched, p.onSlope, p.onPlatform} {
		if set {
			flags |= 1 << bit
		}
	}
	return flags
}

func TestLongPredictionParity(t *testing.T) {
	file, err := os.ReadFile("../../integration/proto/prediction-long.tsv")
	if err != nil {
		t.Fatal(err)
	}
	cases := make(map[[3]uint64][][]string)
	for line := range strings.SplitSeq(string(file), "\n") {
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		values := strings.Fields(line)
		if len(values) != 10 {
			t.Fatalf("invalid fixture: %q", line)
		}
		var key [3]uint64
		for i := range key {
			key[i], err = strconv.ParseUint(values[i], 10, 64)
			if err != nil {
				t.Fatal(err)
			}
		}
		cases[key] = append(cases[key], values[3:])
	}
	if len(cases) != 8 {
		t.Fatalf("expected 8 scenarios, have %d", len(cases))
	}
	for key, checkpoints := range cases {
		t.Run(fmt.Sprint(key), func(t *testing.T) {
			n := 0
			longPredictionCase(int(key[0]), key[1], uint32(key[2]), func(tick int, p player) {
				if tick%60 != 0 {
					return
				}
				if n == len(checkpoints) || checkpoints[n][0] != strconv.Itoa(tick) {
					t.Fatalf("missing checkpoint at tick %d", tick)
				}
				expected := checkpoints[n]
				n++
				for i, value := range []float64{p.x, p.y, p.vx, p.vy} {
					target, err := strconv.ParseFloat(expected[i+1], 64)
					if err != nil || math.Abs(target-value) > replayTolerance {
						t.Fatalf("tick %d, field %d: got %g, expected %q", tick, i, value, expected[i+1])
					}
				}
				if strconv.Itoa(parityFlags(p)) != expected[5] || strconv.FormatUint(p.respawnEpoch, 10) != expected[6] {
					t.Fatalf("tick %d: flags=%d epoch=%d, expected %v", tick, parityFlags(p), p.respawnEpoch, expected[5:])
				}
			})
			if n != len(checkpoints) {
				t.Fatal("extra checkpoints")
			}
		})
	}
}
