package main

import (
	"fmt"
	"os"
	"strings"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestPracticeTargetMatchesRustCheckpoints(t *testing.T) {
	data, err := os.ReadFile("../../integration/proto/combat-cases.tsv")
	if err != nil {
		t.Fatal(err)
	}
	target := newPracticeState()
	var ack uint64
	for _, line := range strings.Split(strings.TrimSpace(string(data)), "\n")[1:] {
		var tick, sequence, until, wantAck uint64
		var x, y, offset float32
		var health uint32
		if _, err := fmt.Sscan(line, &tick, &sequence, &x, &y, &health, &until, &offset, &wantAck); err != nil {
			t.Fatal(err)
		}
		target.update(tick)
		if sequence > ack {
			ack = sequence
			target.attack(x, y, tick, 20)
		}
		if target != (practiceState{health, until, offset}) || ack != wantAck {
			t.Fatalf("checkpoint %q: target=%+v ack=%d", line, target, ack)
		}
	}
}

func TestPracticeTargetRejectsAttackFromPreviousRespawn(t *testing.T) {
	sim := world{players: make(map[uint64]*player)}
	id, _, _ := sim.join()
	sim.players[id].resetRespawnPosition(-0.2, -0.26)
	now := time.Unix(1, 0)
	if !sim.input(id, &protocol.InputCommand{Sequence: 1, AttackSequence: 1}, now) {
		t.Fatal("expected movement input to be accepted")
	}
	sim.advance(now)
	if sim.practice.health != practiceHealth || sim.players[id].acknowledgedAttack != 0 {
		t.Fatal("attack from a previous respawn reached the practice target")
	}

	command := &protocol.InputCommand{Sequence: 2, AttackSequence: 2, AttackEpoch: 1}
	if !sim.input(id, command, now) {
		t.Fatal("expected current attack to be accepted")
	}
	sim.advance(now.Add(50 * time.Millisecond))
	if sim.practice.health != practiceHealth-1 || sim.players[id].acknowledgedAttack != 2 {
		t.Fatal("current attack did not reach the practice target")
	}
}
