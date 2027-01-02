package main

import (
	"context"
	"io"
	"net"
	"os"
	"os/exec"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestRoomWorkerProcess(t *testing.T) {
	if os.Getenv("GAMEENGINE_TEST_ROOM_WORKER") != "1" {
		t.Skip("worker process entry point")
	}
	if err := serveRoomWorker(os.Stdin, os.Stdout); err != nil {
		t.Fatal(err)
	}
	os.Exit(0)
}

func testRoomCluster(t *testing.T, count int) *roomCluster {
	t.Helper()
	return testRoomClusterAt(t, count, t.TempDir())
}

func testRoomClusterAt(t *testing.T, count int, dir string) *roomCluster {
	t.Helper()
	catalog, err := openRoomCatalog(dir)
	if err != nil {
		t.Fatal(err)
	}
	cluster := &roomCluster{catalog: catalog, nodes: make(map[string]*workerProcess), slots: count}
	t.Cleanup(cluster.close)
	cluster.command = func() *exec.Cmd {
		command := exec.Command(os.Args[0], "-test.run=^TestRoomWorkerProcess$")
		command.Env = append(os.Environ(), "GAMEENGINE_TEST_ROOM_WORKER=1")
		return command
	}
	for range count {
		node, err := startWorker(catalog, cluster.command())
		if err != nil {
			t.Fatal(err)
		}
		cluster.nodes[node.id] = node
	}
	return cluster
}

func TestClusterRoomRecoveryAndResume(t *testing.T) {
	cluster := testRoomCluster(t, 2)
	l := newLobby()
	l.cluster = cluster
	host, err := l.connectWithResume(nil, true, time.Now())
	if err != nil {
		t.Fatal(err)
	}
	guest := l.connect()
	apply := func(member *lobbyClient, action protocol.LobbyCommand_Action, id uint64) {
		t.Helper()
		err := l.command(member, member.membership, &protocol.LobbyCommand{Action: action, RoomId: id, Ready: true})
		if err != nil {
			t.Fatal(err)
		}
	}
	apply(host, protocol.LobbyCommand_CREATE, 0)
	room := host.room
	previous := room.placement.Owner
	apply(guest, protocol.LobbyCommand_JOIN, room.id)
	apply(guest, protocol.LobbyCommand_READY, 0)
	apply(host, protocol.LobbyCommand_READY, 0)
	apply(host, protocol.LobbyCommand_START, 0)
	l.tick(time.Now())
	select {
	case snap := <-host.subscription.snapshots:
		players := snap.GetWorldSnapshot().GetPlayers()
		if len(players) != 2 || players[0].GetId() != host.id {
			t.Fatal("snapshot did not come from the room worker")
		}
	case <-time.After(time.Second):
		t.Fatal("worker did not produce first snapshot")
	}
	progress := savedProgress{Version: saveVersion, Level: 2, Checkpoint: 1}
	if err := cluster.catalog.commitCheckpoint(room.id, previous, 2, progress); err != nil {
		t.Fatal(err)
	}
	cluster.nodes[previous.Node].close()
	l.closeClient(host, true, time.Now())
	l.tick(time.Now())
	if room.placement.Owner.Node == previous.Node || room.placement.Owner.Generation != previous.Generation+1 ||
		room.progress != progress {
		t.Fatalf("room not restored: %+v", room.placement)
	}
	resumed, err := l.connectWithResume(host.resumeToken[:], true, time.Now())
	if err != nil || resumed.id != host.id || resumed.room != room {
		t.Fatalf("resume after worker failure: %v, %v", resumed, err)
	}
	l.tick(time.Now())
	select {
	case packet := <-resumed.subscription.snapshots:
		if snapshot := packet.GetWorldSnapshot(); snapshot.GetScene().GetId() != 2 || len(snapshot.GetPlayers()) != 2 {
			t.Fatalf("unexpected restored snapshot: %v", snapshot)
		}
	case <-time.After(time.Second):
		t.Fatal("worker did not produce restored snapshot")
	}
	if err := cluster.catalog.commitCheckpoint(room.id, previous, 3, progress); err == nil {
		t.Fatal("old owner committed progress")
	}
}

func TestRoomWorkerRejectsStaleStop(t *testing.T) {
	cluster := testRoomCluster(t, 1)
	record, err := cluster.catalog.assign()
	if err != nil {
		t.Fatal(err)
	}
	client := &lobbyClient{id: 1}
	remote, err := cluster.start(record, []*lobbyClient{client}, savedProgress{})
	if err != nil {
		t.Fatal(err)
	}
	stale := remote.id
	stale.Generation++
	if err := remote.node.call("Stop", stale, &struct{}{}); err == nil || err == io.EOF {
		t.Fatalf("stale worker request: %v", err)
	}
	var frames []WorkerFrame
	if err := remote.node.call("Step", uint64(20), &frames); err != nil || len(frames) != 1 {
		t.Fatalf("stale stop removed the room: %v, %v", frames, err)
	}
}

func TestClusterCoordinatorRestartExposesCheckpointRoom(t *testing.T) {
	dir := t.TempDir()
	first := testRoomClusterAt(t, 1, dir)
	record, err := first.catalog.assign()
	if err != nil {
		t.Fatal(err)
	}
	progress := savedProgress{Version: saveVersion, Level: 2, Checkpoint: 1}
	if err := first.catalog.commitCheckpoint(record.ID, record.Owner, 1, progress); err != nil {
		t.Fatal(err)
	}
	first.close()

	second := testRoomClusterAt(t, 1, dir)
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- serveConfigured(ctx, listener, nil, 20, nil, second) }()
	t.Cleanup(func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	})
	peer := newLoadPeer(t, listener.Addr().String())
	peer.waitLobby(t, func(state *protocol.LobbyState) bool {
		for _, room := range state.GetRooms() {
			if room.GetId() == record.ID && room.GetPlaying() {
				return true
			}
		}
		return false
	})
	peer.command(t, protocol.LobbyCommand_JOIN, record.ID)
	peer.waitLobby(t, func(state *protocol.LobbyState) bool {
		return state.GetRoomId() == record.ID && state.GetPlaying()
	})
	deadline := time.Now().Add(time.Second)
	for peer.transition.Load() != 1 && time.Now().Before(deadline) {
		time.Sleep(time.Millisecond)
	}
	if peer.transition.Load() != 1 {
		t.Fatal("snapshot did not resume on the saved level")
	}
}

func TestClusterLiveWorkerReplacement(t *testing.T) {
	cluster := testRoomCluster(t, 1)
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	done := make(chan error, 1)
	go func() { done <- serveConfigured(ctx, listener, nil, 20, nil, cluster) }()
	t.Cleanup(func() {
		cancel()
		if err := <-done; err != nil {
			t.Error(err)
		}
	})
	peer := newLoadPeer(t, listener.Addr().String())
	peer.command(t, protocol.LobbyCommand_CREATE, 0)
	roomID := peer.waitLobby(t, func(state *protocol.LobbyState) bool {
		return state.GetRoomId() != 0
	}).GetRoomId()
	peer.command(t, protocol.LobbyCommand_READY, 0)
	peer.waitLobby(t, func(state *protocol.LobbyState) bool {
		return len(state.GetMembers()) == 1 && state.GetMembers()[0].GetReady()
	})
	peer.command(t, protocol.LobbyCommand_START, 0)
	peer.waitLobby(t, func(state *protocol.LobbyState) bool { return state.GetPlaying() })
	old, ok := cluster.catalog.resolve(roomID)
	if !ok {
		t.Fatal("room initially has no live owner")
	}
	epoch := peer.lobby.Load().GetMembership()
	cluster.workers()[0].close()
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		current, online := cluster.catalog.resolve(roomID)
		if online && current.Owner.Node != old.Owner.Node && current.Owner.Generation == old.Owner.Generation+1 &&
			current.Checkpoint == old.Checkpoint && peer.lobby.Load().GetMembership() > epoch {
			return
		}
		time.Sleep(5 * time.Millisecond)
	}
	t.Fatal("new worker did not restore the room on the existing connection")
}
