package main

import (
	"errors"
	"sync"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

type workerRPC struct {
	mu         sync.Mutex
	simulation roomWorker
}

func (rpc *workerRPC) Start(request WorkerStart, _ *struct{}) error {
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	return rpc.simulation.start(request)
}

func (rpc *workerRPC) Stop(request WorkerRoom, _ *struct{}) error {
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	if _, err := rpc.simulation.resolve(request); err != nil {
		return err
	}
	delete(rpc.simulation.rooms, request.ID)
	return nil
}

func (rpc *workerRPC) Join(request WorkerPlayerRequest, sequence *uint64) error {
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	entry, err := rpc.simulation.resolve(request.Room)
	if err != nil {
		return err
	}
	player := request.Player
	if player.ID == 0 || player.Character > 1 {
		return errors.New("invalid room member")
	}
	saved, detached := entry.detached[player.ID]
	var id, zone uint64
	if detached {
		id, _, zone = entry.world.restorePlayer(player.ID, saved.player, saved.transition)
	} else {
		id, _, zone = entry.world.joinPlayer(player.ID, player.Character)
	}
	if id == 0 {
		return errors.New("no free spawn")
	}
	delete(entry.detached, player.ID)
	*sequence = zone
	return nil
}

func (rpc *workerRPC) Detach(request WorkerPlayerRequest, detached *bool) error {
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	entry, err := rpc.simulation.resolve(request.Room)
	if err != nil {
		return err
	}
	if len(entry.detached) >= maxPlayers {
		return errors.New("worker reservation limit reached")
	}
	player, transition, ok := entry.world.detachPlayer(request.Player.ID)
	if ok {
		entry.detached[request.Player.ID] = workerReservation{player: player, transition: transition}
	}
	*detached = ok
	return nil
}

func (rpc *workerRPC) Leave(request WorkerPlayerRequest, _ *struct{}) error {
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	entry, err := rpc.simulation.resolve(request.Room)
	if err != nil {
		return err
	}
	entry.world.leave(request.Player.ID)
	delete(entry.detached, request.Player.ID)
	return nil
}

func (rpc *workerRPC) Input(request WorkerInput, accepted *bool) error {
	var input protocol.InputCommand
	if err := proto.Unmarshal(request.Packet, &input); err != nil {
		return err
	}
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	entry, err := rpc.simulation.resolve(request.Player.Room)
	if err != nil {
		return err
	}
	*accepted = entry.world.input(request.Player.Player.ID, &input, time.Now())
	return nil
}

func (rpc *workerRPC) Step(hz uint64, frames *[]WorkerFrame) error {
	rpc.mu.Lock()
	defer rpc.mu.Unlock()
	var err error
	*frames, err = rpc.simulation.step(hz)
	return err
}
