package main

import (
	"slices"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

func TestSnapshotInterestDeltaAndResync(t *testing.T) {
	stream := snapshotStream{}
	state := func(tick uint64, x float32) *protocol.WorldSnapshot {
		return &protocol.WorldSnapshot{
			Tick: tick, Scene: &protocol.Scene{Id: 1},
			Prediction: &protocol.PredictionState{},
			Players:    []*protocol.PlayerState{{Id: 1}, {Id: 2, X: x}},
			Platforms:  []*protocol.Platform{{Id: 1}},
		}
	}
	full, packet := stream.encode(1, state(1, 2.5), false)
	if packet.GetBaselineTick() != 0 || len(packet.GetPlayers()) != 2 {
		t.Fatal("first snapshot must be complete")
	}
	stream.baseline, stream.fullTick = full, 1
	next, delta := stream.encode(1, state(4, 2.62), false)
	if delta.GetBaselineTick() != 1 || len(delta.GetPlayers()) != 1 || delta.GetScene() != nil {
		t.Fatal("expected delta from last written tick and retained player inside hysteresis")
	}
	stream.baseline = next
	next, delta = stream.encode(1, state(5, 2.7), false)
	if !slices.Equal(delta.GetRemovedPlayers(), []uint64{2}) {
		t.Fatal("player leaving interest must be removed")
	}
	stream.baseline = next
	next, delta = stream.encode(1, state(6, 2.62), false)
	if len(delta.GetPlayers()) != 0 || len(next.GetPlayers()) != 1 {
		t.Fatal("player should stay out until crossing the inner radius")
	}
	stream.baseline = next
	_, delta = stream.encode(1, state(7, 2.5), true)
	if delta.GetBaselineTick() != 0 || delta.GetScene() == nil || len(delta.GetPlayers()) != 2 {
		t.Fatal("resync must send a full snapshot")
	}
}

func TestInputAcknowledgementWaitsForSimulation(t *testing.T) {
	useTestLevels(t)
	w := world{players: make(map[uint64]*player)}
	id, snapshots, _ := w.join()
	now := time.Now()
	w.input(id, &protocol.InputCommand{Sequence: 6, Horizontal: 1}, now)
	w.input(id, &protocol.InputCommand{Sequence: 5, Horizontal: -1}, now)
	if w.players[id].acknowledgedInput != 0 {
		t.Fatal("received input was acknowledged before simulation")
	}
	w.advance(now)
	p := (<-snapshots).GetWorldSnapshot().GetPrediction()
	if p.GetAcknowledgedInput() != 6 || p.GetVx() <= 0 {
		t.Fatalf("latest command was not simulated: %v", p)
	}
}

func BenchmarkSnapshotLoad16(b *testing.B) {
	w := world{players: make(map[uint64]*player)}
	var ids []uint64
	var queues []<-chan *protocol.Packet
	var streams []snapshotStream
	for range maxPlayers {
		id, queue, _ := w.join()
		if id == 0 {
			b.Fatal("could not join benchmark player")
		}
		ids = append(ids, id)
		queues = append(queues, queue)
		streams = append(streams, snapshotStream{})
	}
	now := time.Now()
	var fullBytes, wireBytes, delivered, coalesced int
	tickSamples := make([]time.Duration, 0, min(b.N, 100000))
	b.ResetTimer()
	for i := range b.N {
		for _, id := range ids {
			w.input(id, &protocol.InputCommand{Transition: w.transition, Sequence: uint64(i + 1)}, now)
		}
		for _, queue := range queues {
			coalesced += len(queue)
		}
		tickStart := time.Now()
		w.advance(now)
		if len(tickSamples) < cap(tickSamples) {
			tickSamples = append(tickSamples, time.Since(tickStart))
		}
		now = now.Add(tickInterval)
		for index, queue := range queues {
			if index == 0 && i%4 != 0 {
				continue // Simulate one slow writer receiving only the latest state.
			}
			state := (<-queue).GetWorldSnapshot()
			stream := &streams[index]
			full, wire := stream.encode(ids[index], state, false)
			stream.baseline = full
			if wire.GetBaselineTick() == 0 {
				stream.fullTick = wire.GetTick()
			}
			fullBytes += proto.Size(full)
			wireBytes += proto.Size(wire)
			delivered++
		}
	}
	b.StopTimer()
	slices.Sort(tickSamples)
	b.ReportMetric(float64(tickSamples[(len(tickSamples)-1)*95/100].Nanoseconds()), "p95-tick-ns")
	b.ReportMetric(float64(tickSamples[(len(tickSamples)-1)*99/100].Nanoseconds()), "p99-tick-ns")
	b.ReportMetric(float64(fullBytes)/float64(delivered), "full-B/snapshot")
	b.ReportMetric(float64(wireBytes)/float64(delivered), "wire-B/snapshot")
	b.ReportMetric(float64(wireBytes)*20/float64(b.N), "wire-B/s")
	b.ReportMetric(float64(coalesced)/float64(b.N), "coalesced/tick")
}
