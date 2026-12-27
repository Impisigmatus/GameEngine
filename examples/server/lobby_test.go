package main

import (
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestLobbyHostReadinessAndCleanup(t *testing.T) {
	l := newLobby()
	first, second := l.connect(), l.connect()
	apply := func(c *lobbyClient, action protocol.LobbyCommand_Action, roomID uint64, ready bool) error {
		return l.command(c, c.membership, &protocol.LobbyCommand{Action: action, RoomId: roomID, Ready: ready})
	}
	mustApply := func(c *lobbyClient, action protocol.LobbyCommand_Action, roomID uint64, ready bool) {
		t.Helper()
		if err := apply(c, action, roomID, ready); err != nil {
			t.Fatal(err)
		}
	}
	mustApply(first, protocol.LobbyCommand_CREATE, 0, false)
	room := first.room
	mustApply(second, protocol.LobbyCommand_JOIN, room.id, false)
	if apply(second, protocol.LobbyCommand_START, 0, false) == nil {
		t.Fatal("guest could start the room")
	}
	if apply(first, protocol.LobbyCommand_START, 0, false) == nil || room.world != nil {
		t.Fatal("unready room could start")
	}
	mustApply(second, protocol.LobbyCommand_READY, 0, true)
	if err := l.command(second, second.membership, &protocol.LobbyCommand{
		Action: protocol.LobbyCommand_SELECT, Character: 1,
	}); err != nil || second.ready {
		t.Fatalf("switching character should reset readiness: %v", err)
	}
	firstMembership := first.membership
	mustApply(first, protocol.LobbyCommand_LEAVE, 0, false)
	if room.members[0] != second {
		t.Fatal("first remaining member should become host")
	}
	if err := l.command(first, firstMembership, &protocol.LobbyCommand{Action: protocol.LobbyCommand_JOIN, RoomId: room.id}); err != nil || first.room != nil {
		t.Fatalf("stale command should not change membership: %v", err)
	}
	mustApply(second, protocol.LobbyCommand_READY, 0, true)
	mustApply(second, protocol.LobbyCommand_START, 0, false)
	l.tick(time.Now())
	snapshot := (<-second.subscription.snapshots).GetWorldSnapshot()
	if snapshot.GetTick() != 1 || snapshot.GetPlayers()[0].GetCharacter() != 1 {
		t.Fatalf("character or initial tick missing: %v", snapshot)
	}
	mustApply(first, protocol.LobbyCommand_JOIN, room.id, false)
	if first.subscription.snapshots == nil {
		t.Fatal("late player should immediately receive snapshots")
	}
	l.disconnect(second)
	if room.members[0] != first || room.world.players[second.id] != nil {
		t.Fatal("disconnect should remove the player and transfer host")
	}
	l.disconnect(first)
	if len(l.rooms) != 0 {
		t.Fatal("empty rooms must be removed")
	}
}

func TestLobbyPlayingRoomsKeepIndependentZonesAndTicks(t *testing.T) {
	l := newLobby()
	first, second, third, fourth := l.connect(), l.connect(), l.connect(), l.connect()
	apply := func(c *lobbyClient, action protocol.LobbyCommand_Action, id uint64) {
		t.Helper()
		if err := l.command(c, c.membership, &protocol.LobbyCommand{
			Action: action, RoomId: id, Ready: true,
		}); err != nil {
			t.Fatal(err)
		}
	}
	start := func(owner, guest *lobbyClient) *world {
		apply(owner, protocol.LobbyCommand_CREATE, 0)
		apply(guest, protocol.LobbyCommand_JOIN, owner.room.id)
		apply(owner, protocol.LobbyCommand_READY, 0)
		apply(guest, protocol.LobbyCommand_READY, 0)
		apply(owner, protocol.LobbyCommand_START, 0)
		return owner.room.world
	}
	left, right := start(first, second), start(third, fourth)
	left.recordZone(first.id, true)
	left.advance(time.Now())
	l.tick(time.Now())
	for _, client := range []*lobbyClient{first, second} {
		snapshot := (<-client.subscription.snapshots).GetWorldSnapshot()
		if snapshot.GetTick() != 2 || len(snapshot.GetZoneEvents()) == 0 ||
			snapshot.GetZoneEvents()[0].GetPlayerId() != first.id {
			t.Fatalf("room should publish its own tick and event: %v", snapshot)
		}
	}
	for _, client := range []*lobbyClient{third, fourth} {
		snapshot := (<-client.subscription.snapshots).GetWorldSnapshot()
		if snapshot.GetTick() != 1 || len(snapshot.GetZoneEvents()) != 0 ||
			len(snapshot.GetPlayers()) != 2 || right.players[first.id] != nil {
			t.Fatalf("other room must keep its own tick, players and events: %v", snapshot)
		}
	}
}

func TestReservedPlayerCanResumeOnCurrentLevel(t *testing.T) {
	l := newLobby()
	now := time.Now()
	first, err := l.connectWithResume(nil, true, now)
	if err != nil {
		t.Fatal(err)
	}
	second := l.connect()
	apply := func(c *lobbyClient, action protocol.LobbyCommand_Action, id uint64) {
		t.Helper()
		if err := l.command(c, c.membership, &protocol.LobbyCommand{
			Action: action, RoomId: id, Ready: true, Character: 1,
		}); err != nil {
			t.Fatal(err)
		}
	}
	apply(first, protocol.LobbyCommand_CREATE, 0)
	room := first.room
	apply(first, protocol.LobbyCommand_SELECT, 0)
	apply(second, protocol.LobbyCommand_JOIN, room.id)
	apply(first, protocol.LobbyCommand_READY, 0)
	apply(second, protocol.LobbyCommand_READY, 0)
	apply(first, protocol.LobbyCommand_START, 0)
	token := first.resumeToken[:]
	if _, err := l.connectWithResume(token, true, now); err == nil {
		t.Fatal("an active player was attached twice")
	}

	previous := room.world.players[first.id]
	previous.inputSequence, previous.acknowledgedInput, previous.jumpSequence = 12, 12, 3
	l.closeClient(first, true, now)
	if room.world.players[first.id] != nil || room.reserved != 1 || room.members[0] != second {
		t.Fatal("disconnect should reserve the slot, remove the body and transfer host")
	}
	if _, err := l.connectWithResume(token, false, now); err == nil {
		t.Fatal("unprotected transport was allowed to resume")
	}
	if !room.world.switchLevel(levels[1], []uint64{second.id}) {
		t.Fatal("level transition failed")
	}
	returning, err := l.connectWithResume(token, true, now.Add(time.Second))
	if err != nil || returning.id != first.id || returning.room != room ||
		returning.character != 1 || returning.membership == first.membership || room.reserved != 0 {
		t.Fatalf("could not restore the player: %v", err)
	}
	p := room.world.players[returning.id]
	x, y := levels[1].spawn(p.slot)
	if p.x != x || p.y != y || p.inputSequence != 0 || p.acknowledgedInput != 0 || p.jumpSequence != 0 {
		t.Fatalf("resumed player did not reset at the current level spawn: %+v", p)
	}
	l.closeClient(returning, true, now)
	l.disconnect(second)
	if l.rooms[room.id] != room {
		t.Fatal("an empty playing room should survive while a place is reserved")
	}
	l.tick(now.Add(resumeWindow))
	if l.rooms[room.id] != nil {
		t.Fatal("an expired reservation should remove the empty room")
	}
	if _, err := l.connectWithResume(token, true, now.Add(resumeWindow)); err == nil {
		t.Fatal("an expired reservation was accepted")
	}
}
