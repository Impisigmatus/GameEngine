package main

import (
	"math"
	"os"
	"strconv"
	"strings"
	"testing"
)

func TestPredictionPhysicsCases(t *testing.T) {
	data, err := os.ReadFile("../../integration/proto/prediction-cases.txt")
	if err != nil {
		t.Fatal(err)
	}
	for _, line := range strings.Split(string(data), "\n") {
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		fields := strings.Fields(line)
		t.Run(fields[0], func(t *testing.T) {
			number := func(i int) float64 {
				value, err := strconv.ParseFloat(fields[i], 64)
				if err != nil {
					t.Fatal(err)
				}
				return value
			}
			flag := func(i int) bool { return fields[i] == "1" }
			scene := level{colliders: []aabb2{{-1, -.85, 1, -.75}}}
			switch fields[1] {
			case "ceiling":
				scene.colliders = append(scene.colliders, aabb2{-.2, -.54, .2, -.52})
			case "slope":
				scene.slope = slope2{-.5, -.5, .5, -.3}
			case "platform":
				scene.moving = aabb2{-.2, .06, .2, .1}
				scene.travel = .1
			}
			p := player{
				x: number(2), y: number(3), vx: number(4), vy: number(5),
				grounded: flag(6), onSlope: flag(7), onPlatform: flag(8),
				crouched: flag(9), jumpPending: flag(11),
			}
			platform := scene.platform(1)
			p.setCrouch(flag(12), append(scene.colliders, platform))
			advancePlayer(&p, scene.colliders, tickInterval.Seconds(), int32(number(10)), scene, platform, scene.platform(0))
			for i, value := range []float64{p.x, p.y, p.vx, p.vy} {
				if math.Abs(value-number(13+i)) >= 1e-6 {
					t.Fatalf("state %+v differs in field %d", p, i)
				}
			}
			if p.crouched != flag(17) {
				t.Fatalf("crouched: got %v", p.crouched)
			}
		})
	}
}
