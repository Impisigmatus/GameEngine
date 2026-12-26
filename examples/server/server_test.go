package main

import (
	"bytes"
	"errors"
	"io"
	"net"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"testing"
)

func TestReadPacketRejectsInvalidLengths(t *testing.T) {
	for name, frame := range map[string][]byte{
		"empty":     {0, 0, 0, 0},
		"oversized": {0, 1, 0, 1},
		"partial":   {0, 0, 0, 1},
		"header":    {0, 0},
	} {
		t.Run(name, func(t *testing.T) {
			packet, err := readPacket(bytes.NewReader(frame))
			if err == nil || packet != nil {
				t.Fatalf("readPacket got (%v, %v)", packet, err)
			}
			if name == "partial" || name == "header" {
				if !errors.Is(err, io.ErrUnexpectedEOF) {
					t.Fatalf("expected truncated frame error, got %v", err)
				}
			}
		})
	}
}

func TestLateJoinStartsAfterExistingZoneEvents(t *testing.T) {
	w := &world{players: make(map[uint64]*player)}
	lobby := newLobby()
	lobby.rooms[1] = &room{id: 1, world: w}
	w.recordZone(99, true)
	client, server := net.Pipe()
	done := make(chan error, 1)
	go func() { done <- handleClient(server, lobby) }()
	t.Cleanup(func() {
		client.Close()
		server.Close()
		<-done
	})
	if err := client.SetDeadline(time.Now().Add(time.Second)); err != nil {
		t.Fatal(err)
	}
	if err := writePacket(client, &protocol.Packet{Body: &protocol.Packet_Hello{
		Hello: &protocol.Hello{ProtocolVersion: protocolVersion},
	}}); err != nil {
		t.Fatal(err)
	}
	welcome, err := readPacket(client)
	if err != nil || welcome.GetWelcome().GetPlayerId() == 0 {
		t.Fatalf("welcome: %v, %v", welcome, err)
	}
	if packet, err := readPacket(client); err != nil || packet.GetLobbyState() == nil {
		t.Fatalf("initial lobby: %v, %v", packet, err)
	}
	if err := writePacket(client, &protocol.Packet{Body: &protocol.Packet_LobbyCommand{
		LobbyCommand: &protocol.LobbyCommand{Action: protocol.LobbyCommand_JOIN, RoomId: 1},
	}}); err != nil {
		t.Fatal(err)
	}
	if packet, err := readPacket(client); err != nil || !packet.GetLobbyState().GetPlaying() {
		t.Fatalf("playing lobby: %v, %v", packet, err)
	}
	w.mu.Lock()
	w.recordZone(99, false)
	w.mu.Unlock()
	w.advance(time.Now())
	packet, err := readPacket(client)
	if err != nil || packet.GetZoneEvent().GetSequence() != 2 {
		t.Fatalf("expected only the event after join, got %v, %v", packet, err)
	}
	packet, err = readPacket(client)
	if err != nil || packet.GetWorldSnapshot() == nil {
		t.Fatalf("expected full snapshot after event, got %v, %v", packet, err)
	}
}
