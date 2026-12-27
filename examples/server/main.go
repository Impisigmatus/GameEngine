package main

import (
	"context"
	"crypto/tls"
	"flag"
	"fmt"
	"log"
	"net"
	"os"
	"os/signal"
	"syscall"
)

func main() {
	address := flag.String("listen", "127.0.0.1:7777", "TCP listen address")
	certificate := flag.String("tls-cert", "", "TLS certificate chain in PEM format")
	key := flag.String("tls-key", "", "TLS private key in PEM format")
	saveDir := flag.String("save-dir", "saves", "directory for saved progress")
	flag.Parse()
	if (*certificate == "") != (*key == "") {
		log.Fatal("-tls-cert and -tls-key must be provided together")
	}
	var tlsConfig *tls.Config
	if *certificate != "" {
		identity, err := tls.LoadX509KeyPair(*certificate, *key)
		if err != nil {
			log.Fatal(err)
		}
		tlsConfig = &tls.Config{Certificates: []tls.Certificate{identity}, MinVersion: tls.VersionTLS12}
	}

	saves, err := openSaves(*saveDir)
	if err != nil {
		log.Fatal(err)
	}
	listener, err := net.Listen("tcp", *address)
	if err != nil {
		log.Fatal(err)
	}
	if tlsConfig != nil {
		listener = tls.NewListener(listener, tlsConfig)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	fmt.Printf("Listening on %s\n", listener.Addr())
	err = serve(ctx, listener, saves)
	saves.close()
	if err != nil {
		log.Fatal(err)
	}
}
