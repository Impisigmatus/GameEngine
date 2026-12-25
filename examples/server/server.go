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
	protocolVersion  = 1
	maxMessageSize   = 64 * 1024
	handshakeTimeout = 5 * time.Second
	idleTimeout      = 8 * time.Second
	writeTimeout     = 2 * time.Second
)

func serve(ctx context.Context, listener net.Listener) error {
	ctx, cancel := context.WithCancel(ctx)
	stopListener := context.AfterFunc(ctx, func() { listener.Close() })
	var clients sync.WaitGroup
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
			if err := handleClient(conn); err != nil && ctx.Err() == nil && !errors.Is(err, io.EOF) {
				log.Printf("Client %s disconnected: %v", conn.RemoteAddr(), err)
			}
		})
	}
}

func handleClient(conn net.Conn) error {
	if err := conn.SetReadDeadline(time.Now().Add(handshakeTimeout)); err != nil {
		return err
	}
	packet, err := readPacket(conn)
	if err != nil {
		return err
	}
	if packet.GetHello().GetProtocolVersion() != protocolVersion {
		return writePacket(conn, disconnectPacket("expected Hello with protocol version 1"))
	}
	if err := writePacket(conn, &protocol.Packet{Body: &protocol.Packet_Welcome{
		Welcome: &protocol.Welcome{ProtocolVersion: protocolVersion},
	}}); err != nil {
		return err
	}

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
		case *protocol.Packet_Disconnect:
			return nil
		default:
			return writePacket(conn, disconnectPacket("unexpected client message"))
		}
		if err := writePacket(conn, response); err != nil {
			return err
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
