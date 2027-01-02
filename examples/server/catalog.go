package main

import (
	"encoding/json"
	"errors"
	"fmt"
	"maps"
	"os"
	"path/filepath"
	"sync"
)

const roomCatalogVersion = 1

var (
	errNoRoomWorker  = errors.New("no available room worker")
	errStaleOwner    = errors.New("room owner or generation is stale")
	errRoomDiscarded = errors.New("offline room discarded because it has no confirmed checkpoint")
)

type roomOwner struct {
	Node       string `json:"node"`
	Generation uint64 `json:"generation"`
}

type roomCheckpoint struct {
	Owner    roomOwner     `json:"owner"`
	Revision uint64        `json:"revision"`
	Progress savedProgress `json:"progress"`
}

type catalogRoom struct {
	ID         uint64         `json:"id"`
	Owner      roomOwner      `json:"owner"`
	Checkpoint roomCheckpoint `json:"checkpoint"`
}

type catalogState struct {
	Version int                    `json:"version"`
	NextID  uint64                 `json:"next_id"`
	Rooms   map[uint64]catalogRoom `json:"rooms"`
}

type catalogNode struct {
	online   bool
	draining bool
}

type roomCatalog struct {
	mu       sync.Mutex
	path     string
	lock     *os.File
	state    catalogState
	nodes    map[string]catalogNode
	writeErr error
}

func openRoomCatalog(dir string) (_ *roomCatalog, result error) {
	lock, err := os.OpenFile(filepath.Join(dir, "rooms.lock"), os.O_CREATE|os.O_RDWR, 0600)
	if err != nil {
		return nil, err
	}
	defer func() {
		if result != nil {
			lock.Close()
		}
	}()
	if err := lockRoomCatalog(lock); err != nil {
		return nil, fmt.Errorf("lock room catalog: %w", err)
	}
	c := &roomCatalog{
		path:  filepath.Join(dir, "rooms.json"),
		lock:  lock,
		state: catalogState{Version: roomCatalogVersion, Rooms: make(map[uint64]catalogRoom)},
		nodes: make(map[string]catalogNode),
	}
	data, err := os.ReadFile(c.path)
	switch {
	case errors.Is(err, os.ErrNotExist):
		return c, nil
	case err != nil:
		return nil, err
	}
	var saved catalogState
	if err := json.Unmarshal(data, &saved); err != nil {
		return nil, fmt.Errorf("decode room catalog: %w", err)
	}
	if err := saved.validate(); err != nil {
		return nil, err
	}
	c.state = saved
	return c, nil
}

// Close after the coordinator stops accepting catalog operations.
func (c *roomCatalog) close() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	c.writeErr = errors.New("room catalog is closed")
	c.nodes = nil
	return c.lock.Close()
}

func (s catalogState) validate() error {
	if s.Version != roomCatalogVersion || s.Rooms == nil {
		return errors.New("invalid or unsupported room catalog")
	}
	for id, room := range s.Rooms {
		if id == 0 || id != room.ID || id > s.NextID || room.Owner.Node == "" || room.Owner.Generation == 0 {
			return errors.New("invalid room ownership record")
		}
		checkpoint := room.Checkpoint
		if checkpoint.Revision == 0 {
			if checkpoint != (roomCheckpoint{}) {
				return errors.New("invalid unconfirmed checkpoint")
			}
		} else {
			if checkpoint.Owner.Node == "" || checkpoint.Owner.Generation == 0 ||
				checkpoint.Owner.Generation > room.Owner.Generation ||
				(checkpoint.Owner.Generation == room.Owner.Generation && checkpoint.Owner != room.Owner) {
				return errors.New("invalid checkpoint owner")
			}
			if err := validateSavedProgress(checkpoint.Progress); err != nil {
				return err
			}
		}
	}
	return nil
}

// nodeID identifies a worker incarnation. A restarted worker must register
// under a new ID so that packets from a previous connection remain fenced.
func (c *roomCatalog) register(nodeID string) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.writeErr != nil {
		return c.writeErr
	}
	if nodeID == "" {
		return errors.New("empty room worker ID")
	}
	if _, exists := c.nodes[nodeID]; exists {
		return errors.New("room worker ID already registered")
	}
	for _, room := range c.state.Rooms {
		if room.Owner.Node == nodeID || room.Checkpoint.Owner.Node == nodeID {
			return errors.New("room worker ID already recorded")
		}
	}
	c.nodes[nodeID] = catalogNode{online: true}
	return nil
}

func (c *roomCatalog) drain(nodeID string) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	node := c.nodes[nodeID]
	if !node.online {
		return errNoRoomWorker
	}
	node.draining = true
	c.nodes[nodeID] = node
	return nil
}

func (c *roomCatalog) offline(nodeID string) {
	c.mu.Lock()
	defer c.mu.Unlock()
	if node, exists := c.nodes[nodeID]; exists {
		node.online = false
		c.nodes[nodeID] = node
	}
}

func (c *roomCatalog) assign() (catalogRoom, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	node := c.availableNode()
	if node == "" {
		return catalogRoom{}, errNoRoomWorker
	}
	if c.state.NextID == ^uint64(0) {
		return catalogRoom{}, errors.New("room IDs exhausted")
	}
	room := catalogRoom{ID: c.state.NextID + 1, Owner: roomOwner{Node: node, Generation: 1}}
	next := c.cloneState()
	next.NextID = room.ID
	next.Rooms[room.ID] = room
	if err := c.persist(next); err != nil {
		return catalogRoom{}, err
	}
	return room, nil
}

func (c *roomCatalog) availableNode() string {
	counts := make(map[string]int, len(c.nodes))
	for _, room := range c.state.Rooms {
		counts[room.Owner.Node]++
	}
	var selected string
	for id, node := range c.nodes {
		if !node.online || node.draining || counts[id] >= maxRooms {
			continue
		}
		if selected == "" || counts[id] < counts[selected] || (counts[id] == counts[selected] && id < selected) {
			selected = id
		}
	}
	return selected
}

func (c *roomCatalog) records() []catalogRoom {
	c.mu.Lock()
	defer c.mu.Unlock()
	rooms := make([]catalogRoom, 0, len(c.state.Rooms))
	for _, room := range c.state.Rooms {
		rooms = append(rooms, room)
	}
	return rooms
}

func (c *roomCatalog) resolve(id uint64) (catalogRoom, bool) {
	c.mu.Lock()
	defer c.mu.Unlock()
	room, ok := c.state.Rooms[id]
	return room, ok && c.writeErr == nil && c.nodes[room.Owner.Node].online
}

func (c *roomCatalog) commitCheckpoint(id uint64, owner roomOwner, revision uint64, progress savedProgress) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	room, exists := c.state.Rooms[id]
	if !exists || room.Owner != owner || !c.nodes[owner.Node].online {
		return errStaleOwner
	}
	if c.writeErr != nil {
		return c.writeErr
	}
	checkpoint := roomCheckpoint{Owner: owner, Revision: revision, Progress: progress}
	if revision != 0 && checkpoint == room.Checkpoint {
		return nil
	}
	if revision <= room.Checkpoint.Revision {
		return errors.New("room checkpoint revision must increase")
	}
	if err := validateSavedProgress(progress); err != nil {
		return err
	}
	room.Checkpoint = checkpoint
	next := c.cloneState()
	next.Rooms[id] = room
	return c.persist(next)
}

func (c *roomCatalog) recover(id uint64) (catalogRoom, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	room, exists := c.state.Rooms[id]
	if !exists {
		return catalogRoom{}, errors.New("room is unavailable")
	}
	if c.nodes[room.Owner.Node].online {
		return catalogRoom{}, errors.New("room owner is still online")
	}
	if room.Checkpoint.Revision == 0 {
		next := c.cloneState()
		delete(next.Rooms, id)
		if err := c.persist(next); err != nil {
			return catalogRoom{}, err
		}
		return catalogRoom{}, errRoomDiscarded
	}
	node := c.availableNode()
	if node == "" {
		return catalogRoom{}, errNoRoomWorker
	}
	if room.Owner.Generation == ^uint64(0) {
		return catalogRoom{}, errors.New("room generations exhausted")
	}
	room.Owner = roomOwner{Node: node, Generation: room.Owner.Generation + 1}
	next := c.cloneState()
	next.Rooms[id] = room
	if err := c.persist(next); err != nil {
		return catalogRoom{}, err
	}
	return room, nil
}

func (c *roomCatalog) release(id uint64, owner roomOwner) error {
	c.mu.Lock()
	defer c.mu.Unlock()
	room, exists := c.state.Rooms[id]
	if !exists {
		return nil
	}
	if room.Owner != owner {
		return errStaleOwner
	}
	next := c.cloneState()
	delete(next.Rooms, id)
	return c.persist(next)
}

func (c *roomCatalog) cloneState() catalogState {
	next := c.state
	next.Rooms = maps.Clone(next.Rooms)
	return next
}

// Lock the catalog through publication so ownership and acknowledgements have
// the same ordering as disk writes. No lobby lock is held by this store.
func (c *roomCatalog) persist(next catalogState) error {
	if c.writeErr != nil {
		return c.writeErr
	}
	dir := filepath.Dir(c.path)
	file, err := os.CreateTemp(dir, ".rooms-*")
	if err != nil {
		return err
	}
	defer os.Remove(file.Name())
	defer file.Close()
	if err := json.NewEncoder(file).Encode(next); err != nil {
		return err
	}
	if err := file.Sync(); err != nil {
		return err
	}
	if err := file.Close(); err != nil {
		return err
	}
	published, err := publishRoomCatalog(file.Name(), c.path)
	if err != nil {
		if published {
			c.writeErr = fmt.Errorf("room catalog durability uncertain; restart coordinator: %w", err)
			return c.writeErr
		}
		return err
	}
	c.state = next
	return nil
}
