package main

import (
	"context"
	"encoding/binary"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"os/signal"
	"strconv"
	"sync"
	"syscall"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
	"google.golang.org/protobuf/proto"
)

const (
	version      = 4
	maxMessage   = 64 * 1024
	tickInterval = time.Second / wallTicksPerSecond
	inputTimeout = 250 * time.Millisecond
	ioTimeout    = 5 * time.Second
	maxPlayers   = 32
)

type actor struct {
	id        uint64
	p         vec
	x, y      int32
	lastInput time.Time
	interact  uint64
	pressed   bool
	snapshots chan *protocol.Packet
}

type simulation struct {
	mu                 sync.Mutex
	level              level
	nextID             uint64
	tick               uint64
	actors             map[uint64]*actor
	active             map[chunkCoord]*mapChunk
	opened             map[string]bool
	saves              *worldSaves
	npcs               []npc
	navCursor, navWork int
	clock              worldClock
	rates              worldRates
	night              bool
}

func (s *simulation) join() *actor {
	s.mu.Lock()
	defer s.mu.Unlock()
	p := &actor{
		id:        s.nextID + 1,
		p:         s.level.spawns[s.nextID%uint64(len(s.level.spawns))],
		snapshots: make(chan *protocol.Packet, 1),
	}
	s.nextID++
	s.actors[p.id] = p
	return p
}

func (s *simulation) step(now time.Time) {
	s.mu.Lock()
	defer s.mu.Unlock()
	s.tick++
	players := s.orderedActors()
	s.clock.advance(s.rates.clock)
	night := s.clock.night()
	s.refreshChunks(players)
	s.planNPCs(night)
	for step := 0; step < max(1, s.rates.simulation); step++ {
		for _, player := range players {
			if now.Sub(player.lastInput) >= inputTimeout {
				player.x, player.y = 0, 0
			}
			s.movePlayer(player)
			if player.pressed {
				player.pressed = false
				if now.Sub(player.lastInput) < inputTimeout {
					s.openNearby(player)
				}
			}
		}
		for i := range s.npcs {
			s.moveNPC(i, players)
		}
	}
	for _, player := range players {
		packet := &protocol.Packet{Body: &protocol.Packet_Snapshot{Snapshot: s.snapshotFor(player, players)}}
		// Keep only the most recent snapshot when a connection writes slowly.
		select {
		case <-player.snapshots:
		default:
		}
		player.snapshots <- packet
	}
}

func readPacket(reader io.Reader) (*protocol.Packet, error) {
	var length uint32
	if err := binary.Read(reader, binary.BigEndian, &length); err != nil {
		return nil, err
	}
	if length == 0 || length > maxMessage {
		return nil, errors.New("invalid top-down frame length")
	}
	payload := make([]byte, length)
	if _, err := io.ReadFull(reader, payload); err != nil {
		return nil, err
	}
	packet := new(protocol.Packet)
	return packet, proto.Unmarshal(payload, packet)
}

func writePacket(conn net.Conn, packet *protocol.Packet) error {
	if err := conn.SetWriteDeadline(time.Now().Add(ioTimeout)); err != nil {
		return err
	}
	payload, err := proto.Marshal(packet)
	if err != nil {
		return err
	}
	frame := binary.BigEndian.AppendUint32(make([]byte, 0, len(payload)+4), uint32(len(payload)))
	_, err = conn.Write(append(frame, payload...))
	return err
}

func (s *simulation) handle(ctx context.Context, conn net.Conn) {
	defer conn.Close()
	stop := context.AfterFunc(ctx, func() { conn.Close() })
	defer stop()
	if err := conn.SetReadDeadline(time.Now().Add(ioTimeout)); err != nil {
		return
	}
	packet, err := readPacket(conn)
	if err != nil || packet.GetHello().GetVersion() != version {
		return
	}
	p := s.join()
	defer func() {
		s.mu.Lock()
		delete(s.actors, p.id)
		s.mu.Unlock()
	}()
	if err := writePacket(conn, &protocol.Packet{Body: &protocol.Packet_Welcome{Welcome: &protocol.Welcome{
		Version: version, PlayerId: p.id, MapId: s.level.id, MapVersion: uint32(s.level.version),
		Width: uint32(s.level.width), Height: uint32(s.level.height), ChunkSize: chunkSize,
	}}}); err != nil {
		return
	}

	disconnected := make(chan struct{})
	go func() {
		defer close(disconnected)
		for {
			if err := conn.SetReadDeadline(time.Now().Add(ioTimeout)); err != nil {
				return
			}
			packet, err := readPacket(conn)
			if err != nil {
				return
			}
			input := packet.GetInput()
			if input == nil || input.X < -1 || input.X > 1 || input.Y < -1 || input.Y > 1 {
				return
			}
			s.mu.Lock()
			p.x, p.y, p.lastInput = input.X, input.Y, time.Now()
			if input.Interact > p.interact {
				p.interact, p.pressed = input.Interact, true
			}
			s.mu.Unlock()
		}
	}()
	defer func() {
		conn.Close()
		<-disconnected
	}()
	for {
		select {
		case <-ctx.Done():
			return
		case <-disconnected:
			return
		case snapshot := <-p.snapshots:
			if err := writePacket(conn, snapshot); err != nil {
				return
			}
		}
	}
}

func serve(ctx context.Context, listener net.Listener, scene level, opened map[string]bool, saves *worldSaves, rates worldRates) error {
	ctx, cancel := context.WithCancel(ctx)
	var workers sync.WaitGroup
	defer workers.Wait()
	defer cancel()
	stop := context.AfterFunc(ctx, func() { listener.Close() })
	defer stop()
	s := simulation{level: scene, actors: make(map[uint64]*actor), opened: opened, saves: saves, rates: rates}
	workers.Go(func() {
		ticker := time.NewTicker(tickInterval)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case now := <-ticker.C:
				s.step(now)
			}
		}
	})
	slots := make(chan struct{}, maxPlayers)
	for {
		conn, err := listener.Accept()
		if err != nil {
			if ctx.Err() != nil {
				return nil
			}
			return err
		}
		select {
		case slots <- struct{}{}:
			workers.Go(func() {
				defer func() { <-slots }()
				s.handle(ctx, conn)
			})
		default:
			conn.Close()
		}
	}
}

func main() {
	address := flag.String("listen", "127.0.0.1:7778", "listen address")
	clockRate := flag.Uint("clock-rate", defaultClockRate, "game seconds per wall second (1–86400)")
	simRate := flag.Int("sim-rate", 1, "fixed simulation steps per wall tick (1–4)")
	saveDir := flag.String("save-dir", "topdown-saves", "directory for world changes (empty disables saving)")
	var seed *uint64
	flag.Func("seed", "unsigned decimal world seed (optional)", func(value string) error {
		number, err := strconv.ParseUint(value, 10, 64)
		if err != nil {
			return err
		}
		seed = &number
		return nil
	})
	flag.Parse()
	if *clockRate == 0 || *clockRate > maxClockRate || *simRate < 1 || *simRate > maxSimulationRate {
		log.Fatal("expected -clock-rate 1–86400 and -sim-rate 1–4")
	}
	rates := worldRates{clock: uint32(*clockRate), simulation: *simRate}
	var scene level
	var err error
	if seed == nil {
		scene, err = parseLevel(mapJSON)
	} else {
		scene, err = generateLevel(*seed)
	}
	if err != nil {
		log.Fatal(err)
	}
	saves, opened, err := openWorldSaves(*saveDir, scene)
	if err != nil {
		log.Fatal(err)
	}
	ctx, stop := signal.NotifyContext(context.Background(), syscall.SIGINT, syscall.SIGTERM)
	defer stop()
	listener, err := net.Listen("tcp", *address)
	if err != nil {
		log.Fatal(err)
	}
	defer listener.Close()
	fmt.Printf("Listening on %s\n", listener.Addr())
	err = serve(ctx, listener, scene, opened, saves, rates)
	if saves != nil {
		saves.close()
	}
	if err != nil {
		log.Fatal(err)
	}
}
