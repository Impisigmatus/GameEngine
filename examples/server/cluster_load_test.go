package main

import (
	"context"
	"fmt"
	"net"
	"os"
	"slices"
	"strconv"
	"sync"
	"sync/atomic"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

type loadPeer struct {
	conn       net.Conn
	lobby      atomic.Pointer[protocol.Packet]
	transition atomic.Uint64
	rtt        atomic.Int64
	snapshots  atomic.Uint64
}

func newLoadPeer(t *testing.T, address string) *loadPeer {
	t.Helper()
	conn, err := net.DialTimeout("tcp", address, time.Second)
	if err != nil {
		t.Fatal(err)
	}
	p := &loadPeer{conn: conn}
	t.Cleanup(func() { conn.Close() })
	if err := writePacket(conn, &protocol.Packet{Body: &protocol.Packet_Hello{
		Hello: &protocol.Hello{ProtocolVersion: protocolVersion},
	}}); err != nil {
		t.Fatal(err)
	}
	done := make(chan struct{})
	t.Cleanup(func() {
		conn.Close()
		<-done
	})
	go func() {
		defer close(done)
		for {
			packet, err := readPacket(conn)
			if err != nil {
				return
			}
			switch {
			case packet.GetLobbyState() != nil:
				p.lobby.Store(packet)
			case packet.GetWorldSnapshot() != nil:
				p.transition.Store(packet.GetWorldSnapshot().GetTransition())
				p.snapshots.Add(1)
			case packet.GetPong() != nil:
				p.rtt.Store(time.Now().UnixNano() - int64(packet.GetPong().GetNonce()))
			}
		}
	}()
	p.waitLobby(t, func(*protocol.LobbyState) bool { return true })
	return p
}

func (p *loadPeer) waitLobby(t *testing.T, match func(*protocol.LobbyState) bool) *protocol.LobbyState {
	t.Helper()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if packet := p.lobby.Load(); packet != nil && match(packet.GetLobbyState()) {
			return packet.GetLobbyState()
		}
		time.Sleep(time.Millisecond)
	}
	t.Fatal("timed out waiting for lobby state")
	return nil
}

func (p *loadPeer) command(t *testing.T, action protocol.LobbyCommand_Action, id uint64) {
	t.Helper()
	if err := writePacket(p.conn, &protocol.Packet{
		Membership: p.lobby.Load().GetMembership(),
		Body:       &protocol.Packet_LobbyCommand{LobbyCommand: &protocol.LobbyCommand{Action: action, RoomId: id, Ready: true}},
	}); err != nil {
		t.Fatal(err)
	}
}

func (p *loadPeer) move(sequence uint64) error {
	direction := int32(1)
	if sequence%40 >= 20 {
		direction = -1
	}
	return writePacket(p.conn, &protocol.Packet{
		Membership: p.lobby.Load().GetMembership(),
		Body: &protocol.Packet_InputCommand{InputCommand: &protocol.InputCommand{
			Horizontal: direction, Sequence: sequence, Transition: p.transition.Load(),
		}},
	})
}

func TestRoomClusterLoad(t *testing.T) {
	nodes, err := strconv.Atoi(os.Getenv("GAMEENGINE_LOAD_NODES"))
	if err != nil || (nodes != 1 && nodes != 2) {
		t.Skip("set GAMEENGINE_LOAD_NODES to 1 or 2 for the 70-second load profile")
	}
	roomCount := 16
	if nodes == 2 {
		roomCount = 28
	}
	const warmup = 10 * time.Second
	const measured = 60 * time.Second
	const maxP99 = 25 * time.Millisecond
	const playersPerRoom = 4
	cluster := testRoomCluster(t, nodes)
	var metrics sync.Mutex
	samples := make(map[string][]time.Duration)
	collect := false
	cluster.observe = func(node string, elapsed time.Duration) {
		metrics.Lock()
		defer metrics.Unlock()
		if collect {
			samples[node] = append(samples[node], elapsed)
		}
	}
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	serverDone := make(chan error, 1)
	go func() { serverDone <- serveConfigured(ctx, listener, nil, 20, nil, cluster) }()
	t.Cleanup(func() {
		cancel()
		if err := <-serverDone; err != nil {
			t.Error(err)
		}
	})
	address := listener.Addr().String()
	peers := make([]*loadPeer, 0, roomCount*playersPerRoom)
	for range roomCount {
		host := newLoadPeer(t, address)
		peers = append(peers, host)
		host.command(t, protocol.LobbyCommand_CREATE, 0)
		id := host.waitLobby(t, func(state *protocol.LobbyState) bool { return state.GetRoomId() != 0 }).GetRoomId()
		members := []*loadPeer{host}
		for range playersPerRoom - 1 {
			peer := newLoadPeer(t, address)
			peers = append(peers, peer)
			members = append(members, peer)
			peer.command(t, protocol.LobbyCommand_JOIN, id)
			peer.waitLobby(t, func(state *protocol.LobbyState) bool { return state.GetRoomId() == id })
		}
		for _, member := range members {
			member.command(t, protocol.LobbyCommand_READY, 0)
		}
		host.waitLobby(t, func(state *protocol.LobbyState) bool {
			for _, member := range state.GetMembers() {
				if !member.GetReady() {
					return false
				}
			}
			return len(state.GetMembers()) == playersPerRoom
		})
		host.command(t, protocol.LobbyCommand_START, 0)
		host.waitLobby(t, func(state *protocol.LobbyState) bool { return state.GetPlaying() })
	}

	rtt := make([]time.Duration, 0, measured/time.Second)
	ticker := time.NewTicker(tickInterval)
	defer ticker.Stop()
	start := time.Now()
	var snapshotsBefore uint64
	for sequence := uint64(1); ; sequence++ {
		now := <-ticker.C
		elapsed := now.Sub(start)
		if elapsed >= warmup && !collect {
			for _, peer := range peers {
				snapshotsBefore += peer.snapshots.Load()
			}
			metrics.Lock()
			collect = true
			metrics.Unlock()
		}
		if elapsed >= warmup+measured {
			break
		}
		for _, peer := range peers {
			if err := peer.move(sequence); err != nil {
				t.Fatal(err)
			}
		}
		if sequence%20 == 0 {
			if sample := peers[0].rtt.Swap(0); collect && sample > 0 {
				rtt = append(rtt, time.Duration(sample))
			}
			if err := writePacket(peers[0].conn, &protocol.Packet{Body: &protocol.Packet_Ping{
				Ping: &protocol.Ping{Nonce: uint64(time.Now().UnixNano())},
			}}); err != nil {
				t.Fatal(err)
			}
		}
	}
	metrics.Lock()
	collect = false
	for _, worker := range cluster.workers() {
		node := worker.id
		values := samples[node]
		slices.Sort(values)
		expected := int(measured / tickInterval)
		if len(values) < expected-12 {
			t.Errorf("node %s: %d completed ticks, expected about %d", node, len(values), expected)
		}
		if len(values) > 0 {
			p99 := values[(len(values)-1)*99/100]
			t.Logf("node=%s ticks=%d expected=%d p99=%s", node, len(values), expected, p99)
			if p99 > maxP99 {
				t.Errorf("node %s p99=%s exceeds %s", node, p99, maxP99)
			}
		}
	}
	metrics.Unlock()
	var snapshots uint64
	for _, peer := range peers {
		snapshots += peer.snapshots.Load()
	}
	if len(rtt) == 0 {
		t.Fatal("no TCP round trips received")
	}
	slices.Sort(rtt)
	t.Log(fmt.Sprintf("rooms=%d players=%d snapshots=%d ping_p95=%s",
		roomCount, len(peers), snapshots-snapshotsBefore, rtt[(len(rtt)-1)*95/100]))
}
