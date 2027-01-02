package main

import (
	"context"
	"errors"
	"log"
	"os"
	"path/filepath"
	"slices"
	"sync"
	"time"
)

func (l *lobby) roomLimit() int {
	if l.cluster == nil {
		return maxRooms
	}
	return maxRooms * l.cluster.slots
}

func (l *lobby) allocateRoom(client *lobbyClient, membership uint64) (*room, error) {
	destination := &room{}
	if l.cluster != nil {
		l.mu.Unlock()
		record, err := l.cluster.catalog.assign()
		l.mu.Lock()
		if err != nil {
			return nil, errors.New("NO AVAILABLE ROOM WORKER")
		}
		if l.sessions[client.id] != client || client.membership != membership || client.room != nil || l.stopping {
			l.retired = append(l.retired, record)
			return nil, errors.New("ROOM REQUEST NO LONGER ACTIVE")
		}
		destination.id, destination.placement = record.ID, record
	} else {
		l.nextRoom++
		destination.id = l.nextRoom
	}
	l.rooms[destination.id] = destination
	return destination, nil
}

// Called with the lobby lock. Keep room membership reserved while the node
// starts and the catalog durably acknowledges the initial checkpoint.
func (l *lobby) startClusterRoom(room *room) error {
	if room.saveCode == "" && l.saves != nil {
		code, err := saveCode()
		if err != nil {
			return errors.New("COULD NOT CREATE SAVE CODE")
		}
		room.saveCode = code
	}
	record := room.placement
	progress := room.progress
	original := append([]*lobbyClient(nil), room.members...)
	members := make([]*lobbyClient, 0, len(original))
	for _, member := range original {
		members = append(members, &lobbyClient{id: member.id, character: member.character})
	}
	room.recovering = true
	l.mu.Unlock()
	remote, err := l.cluster.start(record, members, progress)
	if err == nil {
		if progress == (savedProgress{}) {
			progress = savedProgress{Version: saveVersion, Level: 1}
		}
		err = l.cluster.catalog.commitCheckpoint(room.id, record.Owner, 1, progress)
	}
	l.mu.Lock()
	if err != nil || !slices.Equal(original, room.members) {
		if remote != nil {
			l.mu.Unlock()
			_ = remote.node.call("Stop", remote.id, &struct{}{})
			l.mu.Lock()
		}
		room.recovering = false
		l.removeEmpty(room)
		return errors.New("COULD NOT START CLUSTER ROOM; TRY AGAIN")
	}
	room.recovering = false
	room.placement.Checkpoint = roomCheckpoint{Owner: record.Owner, Revision: 1, Progress: progress}
	l.setRoomProgress(room, progress)
	l.installRemote(room, remote, false)
	return nil
}

func (l *lobby) installRemote(room *room, remote *remoteRoom, reset bool) {
	room.remote = remote
	for _, member := range room.members {
		member.subscription = roomSubscription{snapshots: remote.channels[member.id]}
		if reset {
			member.membership++
		}
	}
}

func (l *lobby) setRoomProgress(room *room, progress savedProgress) {
	room.progress = progress
	if l.saves != nil && room.saveCode != "" {
		l.saves.enqueue(room.saveCode, progress)
	}
}

type nodeFrames struct {
	node    *workerProcess
	elapsed time.Duration
	frames  []WorkerFrame
}

func (l *lobby) tickCluster(hz uint64) {
	results := make(chan nodeFrames, l.cluster.slots)
	var workers sync.WaitGroup
	for _, node := range l.cluster.workers() {
		select {
		case <-node.done:
			continue
		default:
		}
		workers.Go(func() {
			result := nodeFrames{node: node}
			start := time.Now()
			if err := node.call("Step", hz, &result.frames); err == nil {
				result.elapsed = time.Since(start)
				results <- result
			}
		})
	}
	workers.Wait()
	close(results)
	for result := range results {
		if l.cluster.observe != nil {
			l.cluster.observe(result.node.id, result.elapsed)
		}
		for _, frame := range result.frames {
			l.acceptWorkerFrame(result.node, frame)
		}
	}
	l.restoreFailedWorkers()
}

func (l *lobby) acceptWorkerFrame(node *workerProcess, frame WorkerFrame) {
	l.mu.Lock()
	room := l.rooms[frame.Room.ID]
	if room == nil || room.remote == nil || room.remote.node != node || room.remote.id != frame.Room {
		l.mu.Unlock()
		return
	}
	room.remote.deliver(frame)
	checkpoint := room.placement.Checkpoint
	owner := room.placement.Owner
	l.mu.Unlock()

	if frame.Progress == checkpoint.Progress {
		return
	}
	if err := l.cluster.catalog.commitCheckpoint(frame.Room.ID, owner, checkpoint.Revision+1, frame.Progress); err != nil {
		// Commit is retried by a subsequent tick if the worker is still online.
		return
	}
	l.mu.Lock()
	defer l.mu.Unlock()
	if l.rooms[room.id] == room && room.placement.Owner == owner {
		room.placement.Checkpoint = roomCheckpoint{Owner: owner, Revision: checkpoint.Revision + 1, Progress: frame.Progress}
		l.setRoomProgress(room, frame.Progress)
	}
}

func (l *lobby) restoreFailedWorkers() {
	l.mu.Lock()
	rooms := make([]*room, 0, len(l.rooms))
	for _, room := range l.rooms {
		rooms = append(rooms, room)
	}
	l.mu.Unlock()
	for _, room := range rooms {
		l.recoverClusterRoom(room)
	}
}

func (l *lobby) recoverClusterRoom(room *room) {
	if _, online := l.cluster.catalog.resolve(room.id); online {
		return
	}
	l.mu.Lock()
	if l.rooms[room.id] != room || room.recovering {
		l.mu.Unlock()
		return
	}
	room.recovering = true
	members := make([]*lobbyClient, 0, len(room.members))
	for _, member := range room.members {
		members = append(members, &lobbyClient{id: member.id, character: member.character})
	}
	l.mu.Unlock()

	recovered, err := l.cluster.catalog.recover(room.id)
	var remote *remoteRoom
	var freshCode string
	if err == nil && l.saves != nil {
		freshCode, _ = saveCode()
	}
	if err == nil {
		// Copy only immutable fields into the worker request.
		remote, err = l.cluster.start(recovered, members, recovered.Checkpoint.Progress)
		if err != nil {
			log.Printf("Could not recover room %d: %v", room.id, err)
			for _, node := range l.cluster.workers() {
				if node.id == recovered.Owner.Node {
					node.close()
					break
				}
			}
		}
	}

	l.mu.Lock()
	room.recovering = false
	if recovered.ID != 0 {
		room.placement = recovered
	}
	if errors.Is(err, errRoomDiscarded) {
		l.dropClusterRoom(room)
		l.publishAll()
	} else if err == nil {
		if room.saveCode == "" {
			room.saveCode = freshCode
		}
		l.setRoomProgress(room, recovered.Checkpoint.Progress)
		l.installRemote(room, remote, true)
		if room.retireWhenEmpty {
			l.removeEmpty(room)
		}
		l.publishAll()
	}
	l.mu.Unlock()
	if remote != nil {
		for _, member := range members {
			l.mu.Lock()
			current := l.sessions[member.id]
			left := current == nil || current.room != room
			if left {
				l.scheduleLeave(remote, member.id)
			}
			l.mu.Unlock()
		}
	}
}

func (l *lobby) dropClusterRoom(room *room) {
	for _, member := range room.members {
		member.room = nil
		member.ready = false
		member.membership++
		member.subscription = roomSubscription{}
	}
	for token, saved := range l.reservations {
		if saved.client.room == room {
			delete(l.reservations, token)
		}
	}
	delete(l.rooms, room.id)
}

func logWorker(id string) {
	log.Printf("Room worker %s started; create drain-%s in the save directory to drain it", id, id)
}

func (l *lobby) runWorkerTicks(ctx context.Context, node *workerProcess, hz uint64) {
	ticker := time.NewTicker(time.Second / time.Duration(hz))
	defer ticker.Stop()
	var nextDrainCheck time.Time
	for {
		select {
		case <-ctx.Done():
			return
		case <-ticker.C:
		}
		select {
		case <-node.done:
			replacement, err := l.cluster.replace(node)
			if err != nil {
				log.Printf("Could not replace worker %s: %v", node.id, err)
				select {
				case <-ctx.Done():
					return
				case <-time.After(time.Second):
				}
				continue
			}
			node = replacement
		default:
		}
		now := time.Now()
		if !now.Before(nextDrainCheck) {
			nextDrainCheck = now.Add(time.Second)
			marker := filepath.Join(filepath.Dir(l.cluster.catalog.path), "drain-"+node.id)
			if _, err := os.Stat(marker); err == nil {
				_ = l.cluster.catalog.drain(node.id)
			}
		}
		start := time.Now()
		var frames []WorkerFrame
		if err := node.call("Step", hz, &frames); err != nil {
			continue
		}
		if l.cluster.observe != nil {
			l.cluster.observe(node.id, time.Since(start))
		}
		for _, frame := range frames {
			l.acceptWorkerFrame(node, frame)
		}
	}
}

func (l *lobby) retryRoomRetirement() {
	l.mu.Lock()
	pending := l.retired
	cleanup := l.cleanup
	l.retired = nil
	l.cleanup = nil
	l.mu.Unlock()
	for _, operation := range cleanup {
		if operation.playerID == 0 {
			_ = operation.room.node.call("Stop", operation.room.id, &struct{}{})
		} else {
			_ = operation.room.node.call("Leave", operation.room.request(operation.playerID, 0), &struct{}{})
		}
	}
	for _, room := range pending {
		if err := l.cluster.catalog.release(room.ID, room.Owner); err != nil && !errors.Is(err, errStaleOwner) {
			l.mu.Lock()
			l.retired = append(l.retired, room)
			l.mu.Unlock()
		}
	}
}

type workerCleanup struct {
	room     *remoteRoom
	playerID uint64 // A zero ID stops the room.
}

func (l *lobby) scheduleLeave(remote *remoteRoom, id uint64) {
	if id != 0 {
		remote.unbind(id)
		l.cleanup = append(l.cleanup, workerCleanup{room: remote, playerID: id})
	}
}

// Called with the lobby lock. Count provisional joins against room capacity
// until the worker replies and revalidate the room before publishing membership.
func (l *lobby) joinRemote(client *lobbyClient, destination *room, membership uint64) error {
	remote := destination.remote
	id, character := client.id, client.character
	destination.joining++
	l.mu.Unlock()
	joined, snapshots, sequence := remote.joinPlayer(id, character)
	l.mu.Lock()
	destination.joining--
	if joined == 0 || l.sessions[id] != client || client.membership != membership || client.room != nil ||
		destination.remote != remote || destination.recovering {
		l.scheduleLeave(remote, joined)
		l.removeEmpty(destination)
		return errors.New("NO FREE SPAWN TRY AGAIN")
	}
	client.subscription = roomSubscription{snapshots, sequence}
	return nil
}

// Remove the client from the public lobby before asking the worker for a
// reservation. A failed worker can later spawn the reservation at checkpoint.
func (l *lobby) reserveRemotePlayer(client *lobbyClient, room *room, now time.Time) {
	key, remote := *client.resumeToken, room.remote
	saved := reservation{
		client:  client,
		player:  player{character: client.character},
		until:   now.Add(resumeWindow),
		pending: true,
	}
	room.reserved++
	l.removeMember(room, client)
	l.reservations[key] = saved
	l.publishAll()
	l.mu.Unlock()
	_, _, _ = remote.detachPlayer(client.id)
	l.mu.Lock()
	if _, exists := l.reservations[key]; exists {
		saved.pending = false
		l.reservations[key] = saved
	}
}
