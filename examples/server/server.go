package main

import (
	"context"
	"crypto/tls"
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
	protocolVersion  = 12
	maxMessageSize   = 64 * 1024
	handshakeTimeout = 5 * time.Second
	idleTimeout      = 8 * time.Second
	writeTimeout     = 2 * time.Second
)

func serve(ctx context.Context, listener net.Listener, saves *saveStore) error {
	return serveTimed(ctx, listener, saves, 20, nil)
}

func serveTimed(ctx context.Context, listener net.Listener, saves *saveStore, hz uint64, trace *traceWriter) error {
	return serveConfigured(ctx, listener, saves, hz, trace, nil)
}

func serveConfigured(ctx context.Context, listener net.Listener, saves *saveStore, hz uint64, trace *traceWriter, cluster *roomCluster) error {
	ctx, cancel := context.WithCancel(ctx)
	stopListener := context.AfterFunc(ctx, func() { listener.Close() })
	var clients sync.WaitGroup
	lobby := newLobby()
	lobby.saves = saves
	lobby.cluster = cluster
	lobby.serveContext = ctx
	if cluster != nil {
		for _, record := range cluster.catalog.records() {
			lobby.rooms[record.ID] = &room{id: record.ID, placement: record, progress: record.Checkpoint.Progress}
		}
		for _, node := range cluster.workers() {
			clients.Go(func() { lobby.runWorkerTicks(ctx, node, hz) })
		}
	}
	clients.Go(func() {
		ticker := time.NewTicker(time.Second / time.Duration(hz))
		defer ticker.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticker.C:
				now := time.Now()
				lobby.tickTimed(now, hz, trace)
				if cluster != nil {
					lobby.retryRoomRetirement()
					lobby.restoreFailedWorkers()
				}
				if trace != nil {
					trace.tick(now, time.Since(now))
				}
			}
		}
	})
	defer func() {
		lobby.mu.Lock()
		lobby.stopping = true
		lobby.mu.Unlock()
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
			if err := handleClientTimed(conn, lobby, hz); err != nil && ctx.Err() == nil && !errors.Is(err, io.EOF) {
				log.Printf("Client %s disconnected: %v", conn.RemoteAddr(), err)
			}
		})
	}
}

func handleClient(conn net.Conn, lobby *lobby) error {
	return handleClientTimed(conn, lobby, 20)
}

func handleClientTimed(conn net.Conn, lobby *lobby, hz uint64) error {
	version := uint32(protocolVersion)
	if hz == 60 {
		version = 60_012
	} // Reserved profile for the local timing experiment.
	if err := conn.SetDeadline(time.Now().Add(handshakeTimeout)); err != nil {
		return err
	}
	packet, err := readPacket(conn)
	if err != nil {
		return err
	}
	if packet.GetHello().GetProtocolVersion() != version {
		return writePacket(conn, disconnectPacket(fmt.Sprintf("expected Hello with protocol version %d", version)))
	}
	client, err := lobby.connectWithResume(packet.GetHello().GetResumeToken(), trustedTransport(conn), time.Now())
	if err != nil {
		return writePacket(conn, disconnectPacket(err.Error()))
	}
	allowResume := true
	defer func() { lobby.closeClient(client, allowResume, time.Now()) }()
	welcome := &protocol.Welcome{ProtocolVersion: version, PlayerId: client.id}
	if client.resumeToken != nil {
		welcome.ResumeToken = client.resumeToken[:]
	}
	if err := writePacket(conn, &protocol.Packet{Body: &protocol.Packet_Welcome{Welcome: welcome}}); err != nil {
		return err
	}

	responses := make(chan *protocol.Packet, 16)
	writerDone := make(chan struct{})
	resync := make(chan uint64, 1)
	go func() {
		defer close(writerDone)
		defer conn.Close()
		stream := snapshotStream{simulationHz: hz}
		var membership uint64
		var snapshots <-chan *protocol.Packet
		forceFull := false
		for {
			select {
			case response, open := <-responses:
				if !open || writePacket(conn, response) != nil {
					return
				}
			case <-client.overflow:
				_ = writePacket(conn, disconnectPacket("lobby update queue is full"))
				return
			case update := <-client.output:
				if writePacket(conn, update.packet) != nil {
					return
				}
				if membership != update.packet.GetMembership() || snapshots != update.subscription.snapshots {
					membership = update.packet.GetMembership()
					snapshots = update.subscription.snapshots
					stream = snapshotStream{simulationHz: hz, zoneSequence: update.subscription.zoneSequence}
					forceFull = false
				}
			case request := <-resync:
				if membership == request {
					forceFull = true
				}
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
					packet := &protocol.Packet{Membership: membership, Body: &protocol.Packet_ZoneEvent{ZoneEvent: event}}
					if writePacket(conn, packet) != nil {
						return
					}
					stream.zoneSequence = event.GetSequence()
				}
				if err := writeSnapshot(conn, &stream, client.id, membership, state, forceFull); err != nil {
					return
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
			if !lobby.acceptInput(client, packet.GetMembership(), body.InputCommand) {
				return errors.New("invalid input direction")
			}
			continue
		case *protocol.Packet_Resync:
			select {
			case resync <- packet.GetMembership():
			default:
			}
			continue
		case *protocol.Packet_LobbyCommand:
			err := lobby.command(client, packet.GetMembership(), body.LobbyCommand)
			if err == nil {
				continue
			}
			response = &protocol.Packet{Membership: packet.GetMembership(), Body: &protocol.Packet_LobbyError{
				LobbyError: &protocol.LobbyError{Reason: err.Error()},
			}}
		case *protocol.Packet_Disconnect:
			allowResume = false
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

type snapshotDatagrams interface {
	writeSnapshotDatagram(packet *protocol.Packet) (bool, error)
}

func writeSnapshot(conn net.Conn, stream *snapshotStream, id, membership uint64, state *protocol.WorldSnapshot, forceFull bool) error {
	next, encoded := stream.encode(id, state, forceFull)
	datagrams, unreliable := conn.(snapshotDatagrams)
	packet := &protocol.Packet{Membership: membership, Body: &protocol.Packet_WorldSnapshot{WorldSnapshot: encoded}}
	if unreliable && encoded.GetBaselineTick() != 0 {
		sent, err := datagrams.writeSnapshotDatagram(packet)
		if err != nil {
			return err
		}
		if sent {
			stream.visible = next
			return nil
		}
		// The stream carries a new complete anchor when a delta exceeds the path MTU.
		encoded = next
		packet.Body = &protocol.Packet_WorldSnapshot{WorldSnapshot: next}
	}
	if err := writePacket(conn, packet); err != nil {
		return err
	}
	stream.baseline = next
	if unreliable {
		stream.visible = next
	}
	if encoded.GetBaselineTick() == 0 {
		stream.fullTick = encoded.GetTick()
	}
	return nil
}

func trustedTransport(conn net.Conn) bool {
	if _, ok := conn.(snapshotDatagrams); ok {
		return true
	}
	if _, ok := conn.(*tls.Conn); ok {
		return true
	}
	local, localOK := conn.LocalAddr().(*net.TCPAddr)
	remote, remoteOK := conn.RemoteAddr().(*net.TCPAddr)
	return localOK && remoteOK && local.IP.IsLoopback() && remote.IP.IsLoopback()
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
