package main

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"flag"
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"os/signal"
	"syscall"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/materials/protocol"
	"google.golang.org/protobuf/proto"
)

const version = 1
const maxFrame = 64 * 1024
const tickPeriod = time.Second / 60

type peer struct {
	conn      net.Conn
	batches   chan [][]byte
	needsFull bool
	sequence  uint64
}

type event struct {
	peer   *peer
	packet *protocol.Packet
	join   bool
}

func readPacket(conn net.Conn) (*protocol.Packet, error) {
	var header [4]byte
	if _, err := io.ReadFull(conn, header[:]); err != nil {
		return nil, err
	}
	length := binary.BigEndian.Uint32(header[:])
	if length == 0 || length > maxFrame {
		return nil, errors.New("invalid frame length")
	}
	data := make([]byte, length)
	if _, err := io.ReadFull(conn, data); err != nil {
		return nil, err
	}
	var packet protocol.Packet
	if err := proto.Unmarshal(data, &packet); err != nil {
		return nil, err
	}
	return &packet, nil
}

func encodeSnapshots(w *world, baseline []byte, base uint64, full bool) [][]byte {
	snapshots := make([]*protocol.Snapshot, 0, chunkCount)
	for chunk := range chunkCount {
		dense := full
		var sparse [chunkSize * chunkSize]byte
		size := 0
		if !full {
		rows:
			for row := range chunkSize {
				local := row * chunkSize
				start := chunkCell(chunk, local)
				current := w.cells[start : start+chunkSize]
				previous := baseline[start : start+chunkSize]
				if bytes.Equal(current, previous) {
					continue
				}
				for column, value := range current {
					if value == previous[column] {
						continue
					}
					if size+3 >= len(sparse) {
						dense = true
						break rows
					}
					offset := local + column
					sparse[size], sparse[size+1], sparse[size+2] = byte(offset>>8), byte(offset), value
					size += 3
				}
			}
			if !dense && size == 0 {
				continue
			}
		}
		var cells []byte
		if dense {
			cells = make([]byte, chunkSize*chunkSize)
			for row := range chunkSize {
				local := row * chunkSize
				start := chunkCell(chunk, local)
				copy(cells[local:local+chunkSize], w.cells[start:start+chunkSize])
			}
		} else {
			cells = bytes.Clone(sparse[:size])
		}
		snapshots = append(snapshots, &protocol.Snapshot{Tick: w.tick, Base: base, Full: full,
			Chunk: uint32(chunk), Dense: dense, Cells: cells})
	}
	if len(snapshots) == 0 {
		snapshots = append(snapshots, &protocol.Snapshot{Tick: w.tick, Base: base, Chunk: chunkCount})
	}
	frames := make([][]byte, 0, len(snapshots))
	for _, snapshot := range snapshots {
		snapshot.Count = uint32(len(snapshots))
		packet := &protocol.Packet{Body: &protocol.Packet_Snapshot{Snapshot: snapshot}}
		frames = append(frames, encodePacket(packet))
	}
	return frames
}

func encodePacket(packet *protocol.Packet) []byte {
	frame := make([]byte, 4, 4+proto.Size(packet))
	frame, err := proto.MarshalOptions{}.MarshalAppend(frame, packet)
	if err != nil {
		panic(err)
	}
	binary.BigEndian.PutUint32(frame[:4], uint32(len(frame)-4))
	return frame
}

func servePeer(ctx context.Context, conn net.Conn, events chan<- event, revision uint32) {
	defer conn.Close()
	conn.SetDeadline(time.Now().Add(5 * time.Second))
	first, err := readPacket(conn)
	if err != nil || first.GetHello() == nil || first.GetHello().Version != version ||
		first.GetHello().CatalogRevision != revision {
		return
	}
	welcome := encodePacket(&protocol.Packet{Body: &protocol.Packet_Welcome{Welcome: &protocol.Welcome{
		Version: version, CatalogRevision: revision,
	}}})
	if n, err := conn.Write(welcome); err != nil || n != len(welcome) {
		return
	}
	conn.SetDeadline(time.Time{})
	p := &peer{conn: conn, batches: make(chan [][]byte, 2), needsFull: true}
	select {
	case events <- event{peer: p, join: true}:
	case <-ctx.Done():
		return
	}
	defer func() {
		select {
		case events <- event{peer: p}:
		case <-ctx.Done():
		}
	}()
	go func() {
		defer conn.Close()
		for {
			select {
			case <-ctx.Done():
				return
			case frames, open := <-p.batches:
				if !open {
					return
				}
				conn.SetWriteDeadline(time.Now().Add(2 * time.Second))
				for _, frame := range frames {
					if n, err := conn.Write(frame); err != nil || n != len(frame) {
						return
					}
				}
			}
		}
	}()
	for {
		packet, err := readPacket(conn)
		if err != nil {
			return
		}
		if packet.GetPaint() == nil && packet.GetResync() == nil {
			return
		}
		select {
		case events <- event{peer: p, packet: packet}:
		case <-ctx.Done():
			return
		default:
			return
		}
	}
}

type tickSample struct {
	simulation  time.Duration
	publication time.Duration
	total       time.Duration
	bytes       int
	peers       int
	awake       int
}

func run(ctx context.Context, listener net.Listener, w *world, observe func(tickSample)) {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	defer listener.Close()
	events := make(chan event, 256)
	slots := make(chan struct{}, 16)
	go func() {
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			select {
			case slots <- struct{}{}:
				go func() { defer func() { <-slots }(); servePeer(ctx, conn, events, w.catalog.revision) }()
			default:
				conn.Close()
			}
		}
	}()
	peers := make(map[*peer]bool)
	defer func() {
		for p := range peers {
			close(p.batches)
			p.conn.Close()
		}
	}()
	baseline := w.cells
	baseTick := w.tick
	timer := time.NewTicker(tickPeriod)
	defer timer.Stop()
	handle := func(e event) {
		p := e.peer
		if e.join {
			peers[p] = true
			return
		}
		if e.packet == nil {
			if peers[p] {
				delete(peers, p)
				close(p.batches)
			}
			return
		}
		switch body := e.packet.Body.(type) {
		case *protocol.Packet_Paint:
			cmd := body.Paint
			if peers[p] && cmd.Sequence > p.sequence && cmd.X < side && cmd.Y < side && cmd.Material < boundary {
				p.sequence = cmd.Sequence
				w.setCell(int(cmd.X), int(cmd.Y), byte(cmd.Material))
			}
		case *protocol.Packet_Resync:
			if peers[p] {
				p.needsFull = true
			}
		}
	}
	for {
		select {
		case <-ctx.Done():
			return
		case <-timer.C:
		}
		start := time.Now()
		pending := len(events)
		for range pending {
			handle(<-events)
		}
		simulationStart := time.Now()
		w.step()
		simulation := time.Since(simulationStart)
		bytes := 0
		publicationStart := time.Now()
		if w.tick%3 == 0 {
			var full, delta [][]byte
			for p := range peers {
				frames := delta
				if p.needsFull {
					if full == nil {
						full = encodeSnapshots(w, nil, 0, true)
					}
					frames = full
				} else if delta == nil {
					delta = encodeSnapshots(w, baseline[:], baseTick, false)
					frames = delta
				}
				select {
				case p.batches <- frames:
					for _, frame := range frames {
						bytes += len(frame)
					}
					p.needsFull = false
				default:
					delete(peers, p)
					close(p.batches)
					p.conn.Close()
				}
			}
			baseline, baseTick = w.cells, w.tick
		}
		if observe != nil {
			elapsed := time.Since(start)
			awake := 0
			for i, quiet := range w.quiet {
				if quiet < 4 && !w.unloaded[i] {
					awake++
				}
			}
			observe(tickSample{simulation: simulation, publication: time.Since(publicationStart),
				total: elapsed, bytes: bytes, awake: awake, peers: len(peers)})
		}
	}
}

func main() {
	address := flag.String("addr", "127.0.0.1:7781", "listen address")
	catalogPath := flag.String("catalog", "../../integration/materials/resources/catalog.json", "material catalog")
	save := flag.String("save", "", "optional checkpoint file")
	cycle := flag.Int("cycle-chunk", -1, "save, unload and reload one chunk before serving")
	flag.Parse()
	data, err := os.ReadFile(*catalogPath)
	if err != nil {
		log.Fatal(err)
	}
	catalog, err := loadCatalog(data)
	if err != nil {
		log.Fatal(err)
	}
	w := &world{catalog: catalog, seed: 19}
	if *save != "" {
		if err := readCheckpoint(*save, w); err != nil && !errors.Is(err, os.ErrNotExist) {
			log.Fatal(err)
		}
	}
	storage := saves{path: *save}
	if *cycle != -1 {
		if *save == "" {
			log.Fatal("-cycle-chunk requires -save")
		}
		if err := storage.unload(w, *cycle); err != nil {
			log.Fatal(err)
		}
		if err := storage.reload(w, *cycle); err != nil {
			log.Fatal(err)
		}
	}
	listener, err := net.Listen("tcp", *address)
	if err != nil {
		log.Fatal(err)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	fmt.Println("Listening on", listener.Addr())
	run(ctx, listener, w, nil)
	if *save != "" {
		if err := storage.write(w, nil); err != nil {
			log.Fatal(err)
		}
	}
}
