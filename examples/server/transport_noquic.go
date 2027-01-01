//go:build !quic

package main

import (
	"crypto/tls"
	"errors"
	"net"
)

func listenQUIC(string, *tls.Config) (net.Listener, error) {
	return nil, errors.New("experimental QUIC transport requires the quic build tag")
}
