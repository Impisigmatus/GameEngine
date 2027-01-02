package main

import (
	"context"
	"crypto/rand"
	"errors"
	"sort"
	"sync"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

const (
	maxRooms        = 16
	resumeWindow    = 30 * time.Second
	resumeTokenSize = 32
)

type lobby struct {
	mu           sync.Mutex
	sessions     map[uint64]*lobbyClient
	rooms        map[uint64]*room
	nextSession  uint64
	nextRoom     uint64
	reservations map[[resumeTokenSize]byte]reservation
	saves        *saveStore
	restoring    map[string]bool
	cluster      *roomCluster
	retired      []catalogRoom
	cleanup      []workerCleanup
	stopping     bool
	serveContext context.Context
}

type room struct {
	id              uint64
	members         []*lobbyClient // Join order determines the host.
	world           *world
	remote          *remoteRoom
	placement       catalogRoom
	recovering      bool
	retireWhenEmpty bool
	reserved        int
	joining         int
	saveCode        string
	progress        savedProgress
}

type roomSimulation interface {
	joinPlayer(uint64, uint32) (uint64, <-chan *protocol.Packet, uint64)
	restorePlayer(uint64, player, uint64) (uint64, <-chan *protocol.Packet, uint64)
	detachPlayer(uint64) (player, uint64, bool)
	leave(uint64)
	input(uint64, *protocol.InputCommand, time.Time) bool
}

func (r *room) simulation() roomSimulation {
	if r.remote != nil {
		return r.remote
	}
	if r.world != nil {
		return r.world
	}
	return nil
}

type reservation struct {
	client     *lobbyClient
	player     player
	transition uint64
	until      time.Time
	pending    bool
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
	resumeToken  *[resumeTokenSize]byte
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
	return &lobby{sessions: make(map[uint64]*lobbyClient), rooms: make(map[uint64]*room), reservations: make(map[[resumeTokenSize]byte]reservation), restoring: make(map[string]bool)}
}

func (l *lobby) connect() *lobbyClient {
	client, _ := l.connectWithResume(nil, false, time.Now())
	return client
}

func (l *lobby) connectWithResume(token []byte, secure bool, now time.Time) (*lobbyClient, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	client := &lobbyClient{output: make(chan lobbyUpdate, 32), overflow: make(chan struct{})}
	if len(token) != 0 {
		if !secure || len(token) != resumeTokenSize {
			return nil, errors.New("reconnect rejected")
		}
		key := [resumeTokenSize]byte(token)
		saved, available := l.reservations[key]
		if !available || saved.pending || !now.Before(saved.until) {
			return nil, errors.New("reconnect reservation unavailable")
		}
		previous := saved.client
		destination := previous.room
		simulation := destination.simulation()
		if simulation == nil || destination.recovering {
			return nil, errors.New("room recovery pending; retry reconnect")
		}
		if destination.remote != nil {
			saved.pending = true
			l.reservations[key] = saved
			l.mu.Unlock()
		}
		id, snapshots, sequence := simulation.restorePlayer(previous.id, saved.player, saved.transition)
		if saved.pending {
			l.mu.Lock()
			if _, exists := l.reservations[key]; !exists {
				l.scheduleLeave(simulation.(*remoteRoom), id)
				return nil, errors.New("reconnect reservation unavailable")
			}
			saved.pending = false
			l.reservations[key] = saved
			if destination.recovering || destination.simulation() != simulation {
				l.scheduleLeave(simulation.(*remoteRoom), id)
				return nil, errors.New("room recovery pending; retry reconnect")
			}
		}
		if id == 0 {
			return nil, errors.New("no safe spawn available; retry reconnect")
		}
		delete(l.reservations, key)
		destination.reserved--
		client.id, client.character, client.membership = previous.id, previous.character, previous.membership
		client.resumeToken = &key
		client.subscription = roomSubscription{snapshots, sequence}
		l.join(client, destination)
		l.sessions[id] = client
		l.publishAll()
		return client, nil
	}

	if len(l.sessions)+len(l.reservations) >= l.roomLimit()*maxPlayers {
		return nil, errors.New("server is full")
	}
	if secure {
		client.resumeToken = new([resumeTokenSize]byte)
		if _, err := rand.Read(client.resumeToken[:]); err != nil {
			return nil, errors.New("could not create a reconnect credential")
		}
	}
	l.nextSession++
	client.id = l.nextSession
	l.sessions[client.id] = client
	l.publish(client, l.directory())
	return client, nil
}

func (l *lobby) disconnect(client *lobbyClient) {
	l.closeClient(client, false, time.Now())
}

func (l *lobby) closeClient(client *lobbyClient, allowResume bool, now time.Time) {
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.sessions[client.id] != client {
		return
	}
	delete(l.sessions, client.id)
	if client.room == nil {
		return
	}
	room := client.room
	if allowResume && client.resumeToken != nil && room.remote != nil {
		l.reserveRemotePlayer(client, room, now)
		return
	}
	if allowResume && client.resumeToken != nil && room.simulation() != nil {
		saved, transition, ok := room.simulation().detachPlayer(client.id)
		if ok {
			saved.character = client.character
			room.reserved++
			l.removeMember(room, client)
			l.reservations[*client.resumeToken] = reservation{client: client, player: saved, transition: transition, until: now.Add(resumeWindow)}
			l.publishAll()
			return
		}
	}
	l.leave(client)
	l.publishAll()
}

func (l *lobby) tick(now time.Time) {
	if l.cluster != nil {
		l.tickCluster(20)
	}
	l.tickTimed(now, 20, nil)
}

func (l *lobby) tickTimed(now time.Time, hz uint64, trace *traceWriter) {
	l.mu.Lock()
	defer l.mu.Unlock()
	changed := false
	for token, saved := range l.reservations {
		if !saved.pending && !now.Before(saved.until) {
			delete(l.reservations, token)
			room := saved.client.room
			room.reserved--
			if room.remote != nil {
				l.scheduleLeave(room.remote, saved.client.id)
			}
			l.removeEmpty(room)
			changed = true
		}
	}
	if changed {
		l.publishAll()
	}
	for roomID, room := range l.rooms {
		if room.world != nil {
			room.world.advanceTimed(now, hz, trace, roomID)
			if room.world.tick%(hz/20) == 0 {
				l.saveProgress(room)
			}
		}
	}
}

func (l *lobby) command(client *lobbyClient, membership uint64, command *protocol.LobbyCommand) error {
	if command.GetAction() == protocol.LobbyCommand_RESTORE {
		return l.restoreRoom(client, membership, command.GetSaveCode())
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if membership != client.membership {
		return nil
	}
	if client.room != nil && client.room.recovering && command.GetAction() != protocol.LobbyCommand_LEAVE {
		return errors.New("ROOM UPDATE IN PROGRESS; TRY AGAIN")
	}
	switch command.GetAction() {
	case protocol.LobbyCommand_CREATE:
		if client.room != nil || len(l.rooms) >= l.roomLimit() {
			return errors.New("LEAVE YOUR ROOM FIRST OR TRY AGAIN WHEN A SLOT IS FREE")
		}
		destination, err := l.allocateRoom(client, membership)
		if err != nil {
			return err
		}
		l.join(client, destination)
	case protocol.LobbyCommand_JOIN:
		destination := l.rooms[command.GetRoomId()]
		if client.room != nil || destination == nil || destination.recovering || len(destination.members)+destination.reserved+destination.joining >= maxPlayers {
			return errors.New("ROOM UNAVAILABLE")
		}
		if destination.remote != nil {
			if err := l.joinRemote(client, destination, membership); err != nil {
				return err
			}
		} else if destination.world != nil {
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
		if client.room != nil && client.room.simulation() != nil {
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
		if room == nil || room.recovering || room.simulation() != nil {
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
			if l.cluster != nil {
				if err := l.startClusterRoom(room); err != nil {
					return err
				}
				break
			}
			simulation := &world{players: make(map[uint64]*player)}
			if room.progress.Level != 0 {
				simulation.transition = uint64(room.progress.Level - 1)
				simulation.checkpoint = room.progress.Checkpoint
			}
			subscriptions := make([]roomSubscription, 0, len(room.members))
			for _, member := range room.members {
				id, snapshots, sequence := simulation.joinPlayer(member.id, member.character)
				if id == 0 {
					return errors.New("COULD NOT SPAWN ALL PLAYERS")
				}
				subscriptions = append(subscriptions, roomSubscription{snapshots, sequence})
			}
			if l.saves != nil && room.saveCode == "" {
				code, err := saveCode()
				if err != nil {
					return errors.New("COULD NOT CREATE SAVE CODE")
				}
				room.saveCode = code
			}
			for i, member := range room.members {
				member.subscription = subscriptions[i]
			}
			room.world = simulation
			l.saveProgress(room)
		}
	default:
		return errors.New("UNKNOWN LOBBY COMMAND")
	}
	l.publishAll()
	return nil
}

func (l *lobby) acceptInput(client *lobbyClient, membership uint64, command *protocol.InputCommand) bool {
	l.mu.Lock()
	if membership != client.membership || client.room == nil || client.room.simulation() == nil {
		l.mu.Unlock()
		return true
	}
	simulation := client.room.simulation()
	if client.room.remote != nil {
		l.mu.Unlock()
		return simulation.input(client.id, command, time.Now())
	}
	defer l.mu.Unlock()
	return simulation.input(client.id, command, time.Now())
}

func (l *lobby) join(client *lobbyClient, room *room) {
	client.membership++
	client.room = room
	client.ready = false
	room.members = append(room.members, client)
}

func (l *lobby) leave(client *lobbyClient) {
	room := client.room
	if room.remote != nil {
		l.scheduleLeave(room.remote, client.id)
	} else if room.world != nil {
		room.world.leave(client.id)
	}
	l.removeMember(room, client)
	client.room = nil
	client.ready = false
	client.subscription = roomSubscription{}
	client.membership++
}

func (l *lobby) removeMember(room *room, client *lobbyClient) {
	for i, member := range room.members {
		if member == client {
			room.members = append(room.members[:i], room.members[i+1:]...)
			break
		}
	}
	l.removeEmpty(room)
}

func (l *lobby) removeEmpty(room *room) {
	if len(room.members)+room.reserved+room.joining == 0 {
		if room.recovering {
			room.retireWhenEmpty = true
			return
		}
		delete(l.rooms, room.id)
		if l.cluster != nil {
			if room.remote != nil {
				l.cleanup = append(l.cleanup, workerCleanup{room: room.remote})
			}
			if !l.stopping && (l.serveContext == nil || l.serveContext.Err() == nil) {
				l.retired = append(l.retired, room.placement)
			}
		}
	}
}

func (l *lobby) directory() []*protocol.RoomInfo {
	rooms := make([]*protocol.RoomInfo, 0, len(l.rooms))
	for _, room := range l.rooms {
		rooms = append(rooms, &protocol.RoomInfo{
			Id: room.id, PlayerCount: uint32(len(room.members) + room.reserved), Playing: room.simulation() != nil,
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
		state.RoomId, state.HostId, state.Playing = room.id, room.members[0].id, room.simulation() != nil
		if room.members[0] == client && client.resumeToken != nil {
			state.SaveCode = room.saveCode
		}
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

func (l *lobby) saveProgress(room *room) {
	if l.saves == nil || room.saveCode == "" {
		return
	}
	progress := room.world.progress()
	if progress != room.progress {
		room.progress = progress
		l.saves.enqueue(room.saveCode, progress)
	}
}

func (l *lobby) restoreRoom(client *lobbyClient, membership uint64, code string) error {
	code, valid := normalizeSaveCode(code)
	if !valid {
		return errors.New("INVALID SAVE CODE")
	}
	l.mu.Lock()
	if membership != client.membership || l.sessions[client.id] != client {
		l.mu.Unlock()
		return nil
	}
	if client.resumeToken == nil || l.saves == nil {
		l.mu.Unlock()
		return errors.New("RESTORE REQUIRES TLS OR LOCAL CONNECTION AND SAVES ENABLED")
	}
	if client.room != nil || len(l.rooms) >= l.roomLimit() || l.restoring[code] {
		l.mu.Unlock()
		return errors.New("LEAVE YOUR ROOM FIRST OR TRY AGAIN WHEN A SLOT IS FREE")
	}
	for _, existing := range l.rooms {
		if existing.saveCode == code {
			l.mu.Unlock()
			return errors.New("SAVE IS ALREADY IN USE")
		}
	}
	l.restoring[code] = true
	l.mu.Unlock()

	progress, err := l.saves.load(code)

	l.mu.Lock()
	defer l.mu.Unlock()
	defer delete(l.restoring, code)
	if err != nil {
		return err
	}
	if membership != client.membership || l.sessions[client.id] != client {
		return nil
	}
	if client.room != nil || len(l.rooms) >= l.roomLimit() {
		return errors.New("LEAVE YOUR ROOM FIRST OR TRY AGAIN WHEN A SLOT IS FREE")
	}
	destination, err := l.allocateRoom(client, membership)
	if err != nil {
		return err
	}
	destination.saveCode, destination.progress = code, progress
	l.join(client, destination)
	l.publishAll()
	return nil
}
