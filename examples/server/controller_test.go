package main

import (
	"math"
	"os"
	"strconv"
	"strings"
	"testing"
)

func TestCharacterControllerSharedCases(t *testing.T) {
	fixture, err := os.ReadFile("../../integration/proto/character-controller.tsv")
	if err != nil {
		t.Fatal(err)
	}
	for _, line := range strings.Split(strings.TrimSpace(string(fixture)), "\n") {
		if strings.HasPrefix(line, "#") {
			continue
		}
		fields := strings.Fields(line)
		t.Run(fields[0], func(t *testing.T) {
			number := func(i int) float64 {
				v, err := strconv.ParseFloat(fields[i], 64)
				if err != nil {
					t.Fatal(err)
				}
				return v
			}
			flags := uint32(number(6))
			p := player{
				x: number(2), y: number(3), vx: number(4), vy: number(5),
				grounded: flags&1 != 0, onSlope: flags&2 != 0, onPlatform: flags&4 != 0,
				jumpPending: fields[11] == "1", crouched: flags&16 != 0,
			}
			assist := characterAssist{
				coyoteTicks: uint32(number(7)), jumpBufferTicks: uint32(number(8)), climbing: flags&8 != 0,
			}
			var scene level
			switch fields[1] {
			case "empty":
			case "ladder":
				scene.ladders = []aabb2{{-0.1, -1, 0.1, 1}}
			case "floor":
				scene.colliders = []aabb2{{-1, -0.5, 1, 0}}
			case "platform":
				scene.moving = aabb2{-0.2, 0.4, 0.6, 0.5}
				scene.travel = 0.4
			case "seam":
				scene.slope = slope2{-1, -0.5, 0, 0}
				scene.moving = aabb2{-0.05, -0.1, 0.6, 0}
			default:
				t.Fatalf("unknown terrain %q", fields[1])
			}
			advanceCharacter(&p, scene.colliders, 0.05, int32(number(9)), int32(number(10)), scene, scene.platform(1), scene.platform(0), &assist)
			for index, actual := range [...]float64{p.x, p.y, p.vx, p.vy} {
				if expected := number(12 + index); math.Abs(actual-expected) > 1e-6 {
					t.Errorf("column %d: %v vs %v", index, actual, expected)
				}
			}
			flags = 0
			for i, set := range [...]bool{p.grounded, p.onSlope, p.onPlatform, assist.climbing, p.crouched} {
				if set {
					flags |= 1 << i
				}
			}
			if flags != uint32(number(16)) || assist.coyoteTicks != uint32(number(17)) || assist.jumpBufferTicks != uint32(number(18)) {
				t.Errorf("flags and timers: %d %d %d, want %s %s %s", flags, assist.coyoteTicks, assist.jumpBufferTicks, fields[16], fields[17], fields[18])
			}
		})
	}
}

func TestLegacyCharacterDoesNotJoinSlopeToPlatform(t *testing.T) {
	scene := level{
		slope:  slope2{-1, -0.5, 0, 0},
		moving: aabb2{-0.05, -0.1, 0.6, 0},
	}
	p := player{x: -0.01, y: 0.135, vx: 1.15, grounded: true, onSlope: true}
	advancePlayer(&p, nil, 0.05, 1, scene, scene.platform(1), scene.platform(0))
	if p.grounded || p.onPlatform || p.onSlope || math.Abs(p.y-0.1275) > 1e-6 {
		t.Fatalf("legacy character changed at slope endpoint: y=%v grounded=%v platform=%v slope=%v", p.y, p.grounded, p.onPlatform, p.onSlope)
	}
}
