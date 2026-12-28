package main

import (
	"fmt"
	"net"
	"slices"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

func BenchmarkRoomLoad(b *testing.B) {
	for _, scenario := range []struct {
		rooms int
		slow  bool
	}{{1, false}, {4, false}, {4, true}} {
		b.Run(fmt.Sprintf("rooms=%d/slow=%t", scenario.rooms, scenario.slow), func(b *testing.B) {
			benchmarkRooms(b, scenario.rooms, scenario.slow)
		})
	}
}

func benchmarkRooms(b *testing.B, rooms int, slow bool) {
	const playersPerRoom = 4
	type recipient struct {
		id     uint64
		queue  <-chan *protocol.Packet
		stream snapshotStream
	}
	l := newLobby()
	recipients := make([]recipient, 0, rooms*playersPerRoom)
	command := func(client *lobbyClient, action protocol.LobbyCommand_Action, roomID uint64) {
		b.Helper()
		if err := l.command(client, client.membership, &protocol.LobbyCommand{
			Action: action, RoomId: roomID, Ready: true,
		}); err != nil {
			b.Fatal(err)
		}
	}
	for range rooms {
		host := l.connect()
		command(host, protocol.LobbyCommand_CREATE, 0)
		members := []*lobbyClient{host}
		for range playersPerRoom - 1 {
			guest := l.connect()
			command(guest, protocol.LobbyCommand_JOIN, host.room.id)
			members = append(members, guest)
		}
		for _, member := range members {
			command(member, protocol.LobbyCommand_READY, 0)
		}
		command(host, protocol.LobbyCommand_START, 0)
		for _, member := range members {
			recipients = append(recipients, recipient{id: member.id, queue: member.subscription.snapshots})
		}
	}

	probe := openRoomLoadProbe(b, l)
	now := time.Now()
	samples := make([]time.Duration, 0, min(b.N, 100000))
	var queued, coalesced, bytes int
	var rttSamples []time.Duration
	b.ResetTimer()
	for tick := range b.N {
		for _, recipient := range recipients {
			coalesced += len(recipient.queue)
		}
		start := time.Now()
		l.tick(now)
		if len(samples) < cap(samples) {
			samples = append(samples, time.Since(start))
		}
		now = now.Add(tickInterval)
		for i := range recipients {
			recipient := &recipients[i]
			if slow && i == 0 && tick%4 != 0 {
				continue
			}
			state := (<-recipient.queue).GetWorldSnapshot()
			full, wire := recipient.stream.encode(recipient.id, state, false)
			recipient.stream.baseline = full
			if wire.GetBaselineTick() == 0 {
				recipient.stream.fullTick = wire.GetTick()
			}
			message := &protocol.Packet{Body: &protocol.Packet_WorldSnapshot{WorldSnapshot: wire}}
			bytes += 4 + proto.Size(message)
		}
		for _, recipient := range recipients {
			queued += len(recipient.queue)
		}
		if tick%20 == 0 && len(rttSamples) < 5000 {
			start := time.Now()
			if err := writePacket(probe, &protocol.Packet{Body: &protocol.Packet_Ping{
				Ping: &protocol.Ping{Nonce: uint64(tick)},
			}}); err != nil {
				b.Fatal(err)
			}
			packet, err := readPacket(probe)
			if err != nil || packet.GetPong() == nil || packet.GetPong().GetNonce() != uint64(tick) {
				b.Fatalf("ping probe: %v, %v", packet, err)
			}
			rttSamples = append(rttSamples, time.Since(start))
		}
	}
	b.StopTimer()
	slices.Sort(samples)
	slices.Sort(rttSamples)
	b.ReportMetric(float64(rttSamples[(len(rttSamples)-1)*95/100].Nanoseconds()), "p95-rtt-ns")
	b.ReportMetric(float64(samples[(len(samples)-1)*95/100].Nanoseconds()), "p95-tick-ns")
	b.ReportMetric(float64(samples[(len(samples)-1)*99/100].Nanoseconds()), "p99-tick-ns")
	b.ReportMetric(float64(len(l.rooms)), "active-rooms")
	b.ReportMetric(float64(bytes)/float64(b.N)/tickInterval.Seconds(), "snapshot-B/s")
	b.ReportMetric(float64(queued)/float64(b.N), "queued/tick")
	b.ReportMetric(float64(coalesced)/float64(b.N), "coalesced/tick")
}

func openRoomLoadProbe(b *testing.B, l *lobby) net.Conn {
	b.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		b.Fatal(err)
	}
	b.Cleanup(func() { listener.Close() })
	probe, err := net.DialTimeout("tcp", listener.Addr().String(), time.Second)
	if err != nil {
		b.Fatal(err)
	}
	b.Cleanup(func() { probe.Close() })
	conn, err := listener.Accept()
	if err != nil {
		b.Fatal(err)
	}
	done := make(chan struct{})
	go func() {
		defer close(done)
		defer conn.Close()
		_ = handleClient(conn, l)
	}()
	b.Cleanup(func() {
		probe.Close()
		conn.Close()
		<-done
	})
	if err := probe.SetDeadline(time.Now().Add(2 * time.Minute)); err != nil {
		b.Fatal(err)
	}
	if err := writePacket(probe, &protocol.Packet{Body: &protocol.Packet_Hello{
		Hello: &protocol.Hello{ProtocolVersion: protocolVersion},
	}}); err != nil {
		b.Fatal(err)
	}
	for range 2 {
		if _, err := readPacket(probe); err != nil {
			b.Fatal(err)
		}
	}
	return probe
}
