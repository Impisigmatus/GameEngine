package main

import (
	"errors"
	"io"
	"net/rpc"
	"time"

	"google.golang.org/protobuf/proto"
)

type WorkerPlayer struct {
	ID        uint64
	Character uint32
}

type WorkerRoom struct {
	ID         uint64
	Generation uint64
}

type WorkerStart struct {
	Room     WorkerRoom
	Progress savedProgress
	Players  []WorkerPlayer
}

type WorkerPlayerRequest struct {
	Room   WorkerRoom
	Player WorkerPlayer
}

type WorkerInput struct {
	Player WorkerPlayerRequest
	Packet []byte
}

type WorkerFrame struct {
	Room      WorkerRoom
	Progress  savedProgress
	Snapshots map[uint64][]byte
}

type workerWorld struct {
	generation uint64
	world      *world
	detached   map[uint64]workerReservation
}

type workerReservation struct {
	player     player
	transition uint64
}

// A worker's coordinator is its only peer. Calls are serialized by the
// coordinator's pipe client. RPC handlers also share a mutex via workerRPC.
type roomWorker struct {
	rooms map[uint64]*workerWorld
}

func (w *roomWorker) start(request WorkerStart) error {
	if request.Room.ID == 0 || request.Room.Generation == 0 || (len(request.Players) == 0 && request.Progress == (savedProgress{})) ||
		len(request.Players) > maxPlayers || len(w.rooms) >= maxRooms || w.rooms[request.Room.ID] != nil {
		return errors.New("invalid or duplicate worker room")
	}
	sim := &world{players: make(map[uint64]*player)}
	if request.Progress != (savedProgress{}) {
		if err := validateSavedProgress(request.Progress); err != nil {
			return err
		}
		sim.transition = uint64(request.Progress.Level - 1)
		sim.checkpoint = request.Progress.Checkpoint
	}
	for _, member := range request.Players {
		if member.ID == 0 || member.Character > 1 {
			return errors.New("invalid room member")
		}
		if id, _, _ := sim.joinPlayer(member.ID, member.Character); id == 0 {
			return errors.New("could not spawn worker room members")
		}
	}
	w.rooms[request.Room.ID] = &workerWorld{
		generation: request.Room.Generation,
		world:      sim,
		detached:   make(map[uint64]workerReservation),
	}
	return nil
}

func (w *roomWorker) resolve(room WorkerRoom) (*workerWorld, error) {
	entry := w.rooms[room.ID]
	if entry == nil || entry.generation != room.Generation {
		return nil, errStaleOwner
	}
	return entry, nil
}

func (w *roomWorker) step(hz uint64) ([]WorkerFrame, error) {
	if hz != 20 && hz != 60 {
		return nil, errors.New("invalid worker tick rate")
	}
	now := time.Now()
	frames := make([]WorkerFrame, 0, len(w.rooms))
	for id, entry := range w.rooms {
		entry.world.advanceTimed(now, hz, nil, id)
		frame := WorkerFrame{
			Room:      WorkerRoom{ID: id, Generation: entry.generation},
			Progress:  entry.world.progress(),
			Snapshots: make(map[uint64][]byte, len(entry.world.players)),
		}
		for playerID, member := range entry.world.players {
			select {
			case packet := <-member.snapshots:
				bytes, err := proto.Marshal(packet)
				if err != nil {
					return nil, err
				}
				frame.Snapshots[playerID] = bytes
			default:
			}
		}
		frames = append(frames, frame)
	}
	return frames, nil
}

type workerPipe struct {
	io.Reader
	io.Writer
}

func (workerPipe) Close() error { return nil }

func serveRoomWorker(input io.Reader, output io.Writer) error {
	server := rpc.NewServer()
	worker := &workerRPC{simulation: roomWorker{rooms: make(map[uint64]*workerWorld)}}
	if err := server.RegisterName("Rooms", worker); err != nil {
		return err
	}
	server.ServeConn(workerPipe{Reader: input, Writer: output})
	return nil
}
