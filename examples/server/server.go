package main

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"sync"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

const (
	protocolVersion  = 8
	maxMessageSize   = 64 * 1024
	handshakeTimeout = 5 * time.Second
	idleTimeout      = 8 * time.Second
	writeTimeout     = 2 * time.Second
)

func serve(ctx context.Context, listener net.Listener) error {
	ctx, cancel := context.WithCancel(ctx)
	stopListener := context.AfterFunc(ctx, func() { listener.Close() })
	var clients sync.WaitGroup
	world := &world{players: make(map[uint64]*player)}
	clients.Go(func() {
		ticker := time.NewTicker(tickInterval)
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				world.advance(time.Now())
			}
		}
	})
	defer func() {
		cancel()
		stopListener()
		listener.Close()
		clients.Wait()
	}()

	for {
		conn, err := listener.Accept()
		if err != nil {
			if ctx.Err() != nil {
				return nil
			}
			return fmt.Errorf("accept client: %w", err)
		}
		clients.Go(func() {
			stopConnection := context.AfterFunc(ctx, func() { conn.Close() })
			defer stopConnection()
			defer conn.Close()
			if err := handleClient(conn, world); err != nil && ctx.Err() == nil && !errors.Is(err, io.EOF) {
				log.Printf("Client %s disconnected: %v", conn.RemoteAddr(), err)
			}
		})
	}
}

func handleClient(conn net.Conn, world *world) error {
	if err := conn.SetReadDeadline(time.Now().Add(handshakeTimeout)); err != nil {
		return err
	}
	packet, err := readPacket(conn)
	if err != nil {
		return err
	}
	if packet.GetHello().GetProtocolVersion() != protocolVersion {
		return writePacket(conn, disconnectPacket(fmt.Sprintf("expected Hello with protocol version %d", protocolVersion)))
	}
	id, snapshots, zoneSequence := world.join()
	if id == 0 {
		return writePacket(conn, disconnectPacket("server is full"))
	}
	defer world.leave(id)
	if err := writePacket(conn, &protocol.Packet{Body: &protocol.Packet_Welcome{
		Welcome: &protocol.Welcome{ProtocolVersion: protocolVersion, PlayerId: id},
	}}); err != nil {
		return err
	}

	responses := make(chan *protocol.Packet, 16)
	writerDone := make(chan struct{})
	resync := make(chan struct{}, 1)
	go func() {
		defer close(writerDone)
		defer conn.Close()
		stream := snapshotStream{zoneSequence: zoneSequence}
		forceFull := false
		for {
			select {
			case response, open := <-responses:
				if !open || writePacket(conn, response) != nil {
					return
				}
			case <-resync:
				forceFull = true
			case snapshot := <-snapshots:
				state := snapshot.GetWorldSnapshot()
				for _, event := range state.GetZoneEvents() {
					if event.GetSequence() <= stream.zoneSequence {
						continue
					}
					if event.GetSequence() != stream.zoneSequence+1 {
						_ = writePacket(conn, disconnectPacket("zone event history overflow"))
						return
					}
					packet := &protocol.Packet{Body: &protocol.Packet_ZoneEvent{ZoneEvent: event}}
					if writePacket(conn, packet) != nil {
						return
					}
					stream.zoneSequence = event.GetSequence()
				}
				next, encoded := stream.encode(id, state, forceFull)
				packet := &protocol.Packet{Body: &protocol.Packet_WorldSnapshot{WorldSnapshot: encoded}}
				if writePacket(conn, packet) != nil {
					return
				}
				stream.baseline = next
				if encoded.GetBaselineTick() == 0 {
					stream.fullTick = encoded.GetTick()
				}
				forceFull = false
			}
		}
	}()
	defer func() {
		close(responses)
		conn.Close()
		<-writerDone
	}()

	for {
		if err := conn.SetReadDeadline(time.Now().Add(idleTimeout)); err != nil {
			return err
		}
		packet, err := readPacket(conn)
		if err != nil {
			return err
		}
		var response *protocol.Packet
		switch body := packet.GetBody().(type) {
		case *protocol.Packet_Ping:
			response = &protocol.Packet{Body: &protocol.Packet_Pong{
				Pong: &protocol.Pong{Nonce: body.Ping.GetNonce()},
			}}
		case *protocol.Packet_EchoRequest:
			response = &protocol.Packet{Body: &protocol.Packet_EchoResponse{
				EchoResponse: &protocol.EchoResponse{Payload: body.EchoRequest.GetPayload()},
			}}
		case *protocol.Packet_InputCommand:
			if !world.input(id, body.InputCommand, time.Now()) {
				return errors.New("invalid input direction")
			}
			continue
		case *protocol.Packet_Resync:
			select {
			case resync <- struct{}{}:
			default:
			}
			continue
		case *protocol.Packet_Disconnect:
			return nil
		default:
			return errors.New("unexpected client message")
		}
		select {
		case responses <- response:
		default:
			return errors.New("client response queue is full")
		}
	}
}

func disconnectPacket(reason string) *protocol.Packet {
	return &protocol.Packet{Body: &protocol.Packet_Disconnect{
		Disconnect: &protocol.Disconnect{Reason: reason},
	}}
}

func readPacket(reader io.Reader) (*protocol.Packet, error) {
	var header [4]byte
	if _, err := io.ReadFull(reader, header[:]); err != nil {
		return nil, err
	}
	length := binary.BigEndian.Uint32(header[:])
	if length == 0 || length > maxMessageSize {
		return nil, fmt.Errorf("invalid network message length: %d", length)
	}
	payload := make([]byte, length)
	if _, err := io.ReadFull(reader, payload); err != nil {
		if errors.Is(err, io.EOF) {
			err = io.ErrUnexpectedEOF
		}
		return nil, fmt.Errorf("read network payload: %w", err)
	}
	var packet protocol.Packet
	if err := proto.Unmarshal(payload, &packet); err != nil {
		return nil, fmt.Errorf("decode network message: %w", err)
	}
	return &packet, nil
}

func writePacket(conn net.Conn, packet *protocol.Packet) error {
	payload, err := proto.Marshal(packet)
	if err != nil {
		return err
	}
	if len(payload) == 0 || len(payload) > maxMessageSize {
		return fmt.Errorf("invalid network message length: %d", len(payload))
	}
	if err := conn.SetWriteDeadline(time.Now().Add(writeTimeout)); err != nil {
		return err
	}
	frame := make([]byte, 4+len(payload))
	binary.BigEndian.PutUint32(frame[:4], uint32(len(payload)))
	copy(frame[4:], payload)
	_, err = conn.Write(frame)
	return err
}
