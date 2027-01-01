//go:build quic

package main

import (
	"context"
	"crypto/tls"
	"errors"
	"net"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"github.com/quic-go/quic-go"
	"google.golang.org/protobuf/proto"
)

const timingALPN = "gameengine-platformer-timing-v1"
const snapshotDatagramLimit = 1100

type timingListener struct{ *quic.Listener }

func listenQUIC(address string, config *tls.Config) (net.Listener, error) {
	if config == nil {
		return nil, errors.New("QUIC requires a TLS certificate and key")
	}
	host, _, err := net.SplitHostPort(address)
	if err != nil {
		return nil, err
	}
	if ip := net.ParseIP(host); ip == nil || !ip.IsLoopback() {
		return nil, errors.New("experimental QUIC transport requires a loopback listen address")
	}
	config = config.Clone()
	config.NextProtos = []string{timingALPN}
	config.MinVersion = tls.VersionTLS13
	listener, err := quic.ListenAddr(address, config, &quic.Config{
		EnableDatagrams: true, MaxIncomingStreams: 1, MaxIncomingUniStreams: -1,
		HandshakeIdleTimeout: handshakeTimeout, MaxIdleTimeout: idleTimeout,
	})
	if err != nil {
		return nil, err
	}
	return timingListener{listener}, nil
}

func (listener timingListener) Accept() (net.Conn, error) {
	for {
		connection, err := listener.Listener.Accept(context.Background())
		if err != nil {
			return nil, err
		}
		if !connection.ConnectionState().SupportsDatagrams.Remote {
			connection.CloseWithError(1, "datagrams required")
			continue
		}
		ctx, cancel := context.WithTimeout(connection.Context(), handshakeTimeout)
		stream, err := connection.AcceptStream(ctx)
		cancel()
		if err != nil {
			connection.CloseWithError(1, "stream required")
			continue
		}
		return &timingQUICConn{Stream: stream, connection: connection}, nil
	}
}

type timingQUICConn struct {
	*quic.Stream
	connection *quic.Conn
}

func (conn *timingQUICConn) LocalAddr() net.Addr  { return conn.connection.LocalAddr() }
func (conn *timingQUICConn) RemoteAddr() net.Addr { return conn.connection.RemoteAddr() }
func (conn *timingQUICConn) Close() error         { return conn.connection.CloseWithError(0, "") }

func (conn *timingQUICConn) writeSnapshotDatagram(packet *protocol.Packet) (bool, error) {
	if proto.Size(packet) > snapshotDatagramLimit {
		return false, nil
	}
	data, err := proto.Marshal(packet)
	if err != nil {
		return false, err
	}
	err = conn.connection.SendDatagram(data)
	var tooLarge *quic.DatagramTooLargeError
	if errors.As(err, &tooLarge) {
		return false, nil
	}
	return err == nil, err
}
