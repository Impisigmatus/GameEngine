package main

import (
	"errors"
	"sort"
	"sync"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

const (
	maxRooms    = 16
	maxSessions = maxRooms * maxPlayers
)

type lobby struct {
	mu          sync.Mutex
	sessions    map[uint64]*lobbyClient
	rooms       map[uint64]*room
	nextSession uint64
	nextRoom    uint64
}

type room struct {
	id      uint64
	members []*lobbyClient // Join order determines the host.
	world   *world
}

type lobbyClient struct {
	id           uint64
	membership   uint64
	room         *room
	character    uint32
	ready        bool
	subscription roomSubscription
	output       chan lobbyUpdate
	overflow     chan struct{}
}

type roomSubscription struct {
	snapshots    <-chan *protocol.Packet
	zoneSequence uint64
}

type lobbyUpdate struct {
	packet       *protocol.Packet
	subscription roomSubscription
}

func newLobby() *lobby {
	return &lobby{sessions: make(map[uint64]*lobbyClient), rooms: make(map[uint64]*room)}
}

func (l *lobby) connect() *lobbyClient {
	l.mu.Lock()
	defer l.mu.Unlock()
	if len(l.sessions) >= maxSessions {
		return nil
	}
	l.nextSession++
	client := &lobbyClient{
		id: l.nextSession, output: make(chan lobbyUpdate, 32), overflow: make(chan struct{}),
	}
	l.sessions[client.id] = client
	l.publish(client, l.directory())
	return client
}

func (l *lobby) disconnect(client *lobbyClient) {
	l.mu.Lock()
	defer l.mu.Unlock()
	delete(l.sessions, client.id)
	if client.room != nil {
		l.leave(client)
		l.publishAll()
	}
}

func (l *lobby) tick(now time.Time) {
	l.mu.Lock()
	defer l.mu.Unlock()
	for _, room := range l.rooms {
		if room.world != nil {
			room.world.advance(now)
		}
	}
}

func (l *lobby) command(client *lobbyClient, membership uint64, command *protocol.LobbyCommand) error {
	l.mu.Lock()
	defer l.mu.Unlock()
	if membership != client.membership {
		return nil
	}
	switch command.GetAction() {
	case protocol.LobbyCommand_CREATE:
		if client.room != nil || len(l.rooms) >= maxRooms {
			return errors.New("LEAVE YOUR ROOM FIRST OR TRY AGAIN WHEN A SLOT IS FREE")
		}
		l.nextRoom++
		destination := &room{id: l.nextRoom}
		l.rooms[destination.id] = destination
		l.join(client, destination)
	case protocol.LobbyCommand_JOIN:
		destination := l.rooms[command.GetRoomId()]
		if client.room != nil || destination == nil || len(destination.members) >= maxPlayers {
			return errors.New("ROOM UNAVAILABLE")
		}
		if destination.world != nil {
			id, snapshots, sequence := destination.world.joinPlayer(client.id, client.character)
			if id == 0 {
				return errors.New("NO FREE SPAWN TRY AGAIN")
			}
			client.subscription = roomSubscription{snapshots, sequence}
		}
		l.join(client, destination)
	case protocol.LobbyCommand_LEAVE:
		if client.room == nil {
			return nil
		}
		l.leave(client)
	case protocol.LobbyCommand_SELECT:
		if client.room != nil && client.room.world != nil {
			return errors.New("ROOM IS ALREADY PLAYING")
		}
		if command.GetCharacter() > 1 {
			return errors.New("UNKNOWN CHARACTER")
		}
		if client.character != command.GetCharacter() {
			client.character = command.GetCharacter()
			client.ready = false
		}
	case protocol.LobbyCommand_READY, protocol.LobbyCommand_START:
		room := client.room
		if room == nil || room.world != nil {
			return errors.New("ROOM IS NOT WAITING")
		}
		switch command.GetAction() {
		case protocol.LobbyCommand_READY:
			client.ready = command.GetReady()
		case protocol.LobbyCommand_START:
			if room.members[0] != client {
				return errors.New("ONLY THE HOST CAN START")
			}
			for _, member := range room.members {
				if !member.ready {
					return errors.New("WAITING FOR ALL PLAYERS TO BE READY")
				}
			}
			simulation := &world{players: make(map[uint64]*player)}
			subscriptions := make([]roomSubscription, 0, len(room.members))
			for _, member := range room.members {
				id, snapshots, sequence := simulation.joinPlayer(member.id, member.character)
				if id == 0 {
					return errors.New("COULD NOT SPAWN ALL PLAYERS")
				}
				subscriptions = append(subscriptions, roomSubscription{snapshots, sequence})
			}
			for i, member := range room.members {
				member.subscription = subscriptions[i]
			}
			room.world = simulation
		}
	default:
		return errors.New("UNKNOWN LOBBY COMMAND")
	}
	l.publishAll()
	return nil
}

func (l *lobby) acceptInput(client *lobbyClient, membership uint64, command *protocol.InputCommand) bool {
	l.mu.Lock()
	defer l.mu.Unlock()
	if membership != client.membership || client.room == nil || client.room.world == nil {
		return true
	}
	return client.room.world.input(client.id, command, time.Now())
}

func (l *lobby) join(client *lobbyClient, room *room) {
	client.membership++
	client.room = room
	client.ready = false
	room.members = append(room.members, client)
}

func (l *lobby) leave(client *lobbyClient) {
	room := client.room
	if room.world != nil {
		room.world.leave(client.id)
	}
	for i, member := range room.members {
		if member == client {
			room.members = append(room.members[:i], room.members[i+1:]...)
			break
		}
	}
	if len(room.members) == 0 {
		delete(l.rooms, room.id)
	}
	client.room = nil
	client.ready = false
	client.subscription = roomSubscription{}
	client.membership++
}

func (l *lobby) directory() []*protocol.RoomInfo {
	rooms := make([]*protocol.RoomInfo, 0, len(l.rooms))
	for _, room := range l.rooms {
		rooms = append(rooms, &protocol.RoomInfo{
			Id: room.id, PlayerCount: uint32(len(room.members)), Playing: room.world != nil,
		})
	}
	sort.Slice(rooms, func(i, j int) bool { return rooms[i].Id < rooms[j].Id })
	return rooms
}

func (l *lobby) publishAll() {
	directory := l.directory()
	for _, client := range l.sessions {
		l.publish(client, directory)
	}
}

func (l *lobby) publish(client *lobbyClient, directory []*protocol.RoomInfo) {
	state := &protocol.LobbyState{Rooms: directory, Character: client.character}
	if room := client.room; room != nil {
		state.RoomId, state.HostId, state.Playing = room.id, room.members[0].id, room.world != nil
		for _, member := range room.members {
			state.Members = append(state.Members, &protocol.LobbyMember{
				PlayerId: member.id, Character: member.character, Ready: member.ready,
			})
		}
	}
	packet := &protocol.Packet{
		Membership: client.membership,
		Body:       &protocol.Packet_LobbyState{LobbyState: state},
	}
	select {
	case <-client.overflow:
	case client.output <- lobbyUpdate{packet, client.subscription}:
	default:
		close(client.overflow)
	}
}
