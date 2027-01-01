package main

import (
	"bytes"
	"net"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

type testSnapshotConn struct {
	net.Conn
	reliable  bytes.Buffer
	datagrams []*protocol.Packet
	tooLarge  bool
}

func (conn *testSnapshotConn) Write(data []byte) (int, error) { return conn.reliable.Write(data) }
func (*testSnapshotConn) SetWriteDeadline(time.Time) error    { return nil }
func (conn *testSnapshotConn) writeSnapshotDatagram(packet *protocol.Packet) (bool, error) {
	if conn.tooLarge {
		return false, nil
	}
	conn.datagrams = append(conn.datagrams, packet)
	return true, nil
}

func TestDatagramSnapshotsRetainReliableAnchor(t *testing.T) {
	conn := new(testSnapshotConn)
	stream := snapshotStream{simulationHz: 20}
	state := func(tick, transition uint64) *protocol.WorldSnapshot {
		return &protocol.WorldSnapshot{Tick: tick, Transition: transition, Scene: &protocol.Scene{Id: 1}}
	}
	write := func(tick, transition uint64, resync bool) {
		t.Helper()
		if err := writeSnapshot(conn, &stream, 1, 3, state(tick, transition), resync); err != nil {
			t.Fatal(err)
		}
	}
	readFull := func(tick uint64) {
		t.Helper()
		frame, err := readPacket(&conn.reliable)
		if err != nil || frame.GetMembership() != 3 || frame.GetWorldSnapshot().GetTick() != tick ||
			frame.GetWorldSnapshot().GetBaselineTick() != 0 {
			t.Fatalf("unexpected full frame at %d: %v %v", tick, frame, err)
		}
	}
	write(1, 1, false)
	readFull(1)
	write(2, 1, false)
	write(3, 1, false)
	if len(conn.datagrams) != 2 || conn.datagrams[0].GetWorldSnapshot().GetBaselineTick() != 1 ||
		conn.datagrams[1].GetWorldSnapshot().GetBaselineTick() != 1 {
		t.Fatal("datagrams must be independently applicable to the reliable anchor")
	}
	conn.tooLarge = true
	write(4, 1, false)
	readFull(4)
	conn.tooLarge = false
	write(5, 1, false)
	if conn.datagrams[2].GetWorldSnapshot().GetBaselineTick() != 4 {
		t.Fatal("stream fallback did not replace the anchor")
	}
	write(6, 2, false)
	readFull(6)
	write(7, 2, true)
	readFull(7)
}
