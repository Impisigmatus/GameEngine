package main

import (
	"errors"
	"fmt"
	"io"
	"net/rpc"
	"os"
	"os/exec"
	"sync"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

const workerTimeout = time.Second

type roomCluster struct {
	mu      sync.RWMutex
	slots   int
	catalog *roomCatalog
	nodes   map[string]*workerProcess
	observe func(string, time.Duration)
	command func() *exec.Cmd
}

type workerProcess struct {
	id      string
	command *exec.Cmd
	client  *rpc.Client
	catalog *roomCatalog
	done    chan struct{}
	stop    sync.Once
}

type processPipe struct {
	io.ReadCloser
	input io.WriteCloser
}

func (p processPipe) Write(data []byte) (int, error) { return p.input.Write(data) }
func (p processPipe) Close() error {
	return errors.Join(p.input.Close(), p.ReadCloser.Close())
}

func startRoomCluster(dir string, count int) (*roomCluster, error) {
	if count < 1 || count > 2 {
		return nil, errors.New("room worker count must be 1 or 2")
	}
	catalog, err := openRoomCatalog(dir)
	if err != nil {
		return nil, err
	}
	cluster := &roomCluster{catalog: catalog, nodes: make(map[string]*workerProcess), slots: count}
	executable, err := os.Executable()
	if err == nil {
		cluster.command = func() *exec.Cmd { return exec.Command(executable, "-room-worker") }
		for range count {
			var node *workerProcess
			node, err = startWorker(catalog, cluster.command())
			if err != nil {
				break
			}
			cluster.nodes[node.id] = node
			logWorker(node.id)
		}
	}
	if err != nil {
		cluster.close()
		return nil, err
	}
	return cluster, nil
}

func startWorker(catalog *roomCatalog, command *exec.Cmd) (*workerProcess, error) {
	id, err := saveCode()
	if err != nil {
		return nil, err
	}
	input, err := command.StdinPipe()
	if err != nil {
		return nil, err
	}
	output, err := command.StdoutPipe()
	if err != nil {
		input.Close()
		return nil, err
	}
	pipe := processPipe{ReadCloser: output, input: input}
	command.Stderr = os.Stderr
	if err := command.Start(); err != nil {
		pipe.Close()
		return nil, err
	}
	node := &workerProcess{id: id, command: command, client: rpc.NewClient(pipe), catalog: catalog, done: make(chan struct{})}
	if err := catalog.register(id); err != nil {
		node.close()
		command.Wait()
		return nil, err
	}
	go func() {
		defer close(node.done)
		_ = command.Wait()
		node.close()
	}()
	return node, nil
}

func (c *roomCluster) workers() []*workerProcess {
	c.mu.RLock()
	defer c.mu.RUnlock()
	result := make([]*workerProcess, 0, len(c.nodes))
	for _, node := range c.nodes {
		result = append(result, node)
	}
	return result
}

func (c *roomCluster) replace(node *workerProcess) (*workerProcess, error) {
	c.mu.Lock()
	defer c.mu.Unlock()
	replacement, err := startWorker(c.catalog, c.command())
	if err != nil {
		return nil, err
	}
	delete(c.nodes, node.id)
	c.nodes[replacement.id] = replacement
	logWorker(replacement.id)
	return replacement, nil
}

func (c *roomCluster) close() {
	for _, node := range c.nodes {
		node.close()
	}
	for _, node := range c.nodes {
		<-node.done
	}
	_ = c.catalog.close()
}

func (n *workerProcess) close() {
	n.stop.Do(func() {
		n.catalog.offline(n.id)
		_ = n.command.Process.Kill()
		_ = n.client.Close()
	})
}

func (n *workerProcess) call(method string, args, reply any) error {
	// Client.Go writes synchronously. Start it separately so a stuck pipe
	// cannot prevent the deadline from taking effect.
	response := make(chan error, 1)
	go func() { response <- n.client.Call("Rooms."+method, args, reply) }()
	timer := time.NewTimer(workerTimeout)
	defer timer.Stop()
	select {
	case err := <-response:
		var remote rpc.ServerError
		if err != nil && !errors.As(err, &remote) {
			n.close()
		}
		return err
	case <-timer.C:
		n.close()
		<-response
		return fmt.Errorf("room worker exceeded %s deadline", workerTimeout)
	}
}

type remoteRoom struct {
	mu       sync.Mutex
	id       WorkerRoom
	node     *workerProcess
	channels map[uint64]chan *protocol.Packet
}

func (c *roomCluster) start(record catalogRoom, members []*lobbyClient, progress savedProgress) (*remoteRoom, error) {
	c.mu.RLock()
	node := c.nodes[record.Owner.Node]
	c.mu.RUnlock()
	if node == nil {
		return nil, errNoRoomWorker
	}
	id := WorkerRoom{ID: record.ID, Generation: record.Owner.Generation}
	request := WorkerStart{Room: id, Progress: progress}
	remote := &remoteRoom{id: id, node: node, channels: make(map[uint64]chan *protocol.Packet)}
	for _, member := range members {
		request.Players = append(request.Players, WorkerPlayer{ID: member.id, Character: member.character})
		remote.channels[member.id] = make(chan *protocol.Packet, 1)
	}
	if err := node.call("Start", request, &struct{}{}); err != nil {
		return nil, err
	}
	return remote, nil
}

func (r *remoteRoom) request(id uint64, character uint32) WorkerPlayerRequest {
	return WorkerPlayerRequest{Room: r.id, Player: WorkerPlayer{ID: id, Character: character}}
}

func (r *remoteRoom) joinPlayer(id uint64, character uint32) (uint64, <-chan *protocol.Packet, uint64) {
	var sequence uint64
	if err := r.node.call("Join", r.request(id, character), &sequence); err != nil {
		return 0, nil, 0
	}
	channel := make(chan *protocol.Packet, 1)
	r.mu.Lock()
	r.channels[id] = channel
	r.mu.Unlock()
	return id, channel, sequence
}

func (r *remoteRoom) restorePlayer(id uint64, saved player, _ uint64) (uint64, <-chan *protocol.Packet, uint64) {
	return r.joinPlayer(id, saved.character)
}

func (r *remoteRoom) detachPlayer(id uint64) (player, uint64, bool) {
	var detached bool
	if err := r.node.call("Detach", r.request(id, 0), &detached); err != nil || !detached {
		return player{}, 0, false
	}
	r.unbind(id)
	return player{}, 0, true
}

func (r *remoteRoom) unbind(id uint64) {
	r.mu.Lock()
	defer r.mu.Unlock()
	delete(r.channels, id)
}

func (r *remoteRoom) leave(id uint64) {
	r.unbind(id)
	_ = r.node.call("Leave", r.request(id, 0), &struct{}{})
}

func (r *remoteRoom) input(id uint64, command *protocol.InputCommand, _ time.Time) bool {
	if command.GetHorizontal() < -1 || command.GetHorizontal() > 1 ||
		command.GetVertical() < -1 || command.GetVertical() > 1 {
		return false
	}
	data, err := proto.Marshal(command)
	if err != nil {
		return false
	}
	var accepted bool
	if err := r.node.call("Input", WorkerInput{Player: r.request(id, 0), Packet: data}, &accepted); err != nil {
		return true // Recovery keeps the connection; queued input belongs to the old generation.
	}
	return accepted
}

func (r *remoteRoom) deliver(frame WorkerFrame) {
	r.mu.Lock()
	defer r.mu.Unlock()
	for id, data := range frame.Snapshots {
		channel := r.channels[id]
		if channel == nil {
			continue
		}
		var packet protocol.Packet
		if proto.Unmarshal(data, &packet) != nil {
			continue
		}
		select {
		case <-channel:
		default:
		}
		channel <- &packet
	}
}
