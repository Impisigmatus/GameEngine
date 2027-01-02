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
	if len(os.Args) == 2 && os.Args[1] == "-room-worker" {
		if err := serveRoomWorker(os.Stdin, os.Stdout); err != nil {
			log.Fatal(err)
		}
		return
	}
	address := flag.String("listen", "127.0.0.1:7777", "listen address")
	transport := flag.String("transport", "tcp", "tcp or experimental quic (build tag quic)")
	certificate := flag.String("tls-cert", "", "TLS certificate chain in PEM format")
	key := flag.String("tls-key", "", "TLS private key in PEM format")
	saveDir := flag.String("save-dir", "saves", "directory for saved progress")
	hz := flag.Uint64("simulation-hz", 20, "simulation frequency (60 is an experimental client profile)")
	tracePath := flag.String("trace", "", "record simulation checkpoints to a new NDJSON file")
	replayPath := flag.String("replay", "", "reproduce a recorded simulation trace and exit")
	clusterWorkers := flag.Int("cluster-workers", 0, "local room worker count (0, 1 or 2)")
	flag.Parse()
	if *replayPath != "" {
		input, err := os.Open(*replayPath)
		if err != nil {
			log.Fatal(err)
		}
		count, err := replay(input)
		_ = input.Close()
		if err != nil {
			log.Fatal(err)
		}
		fmt.Printf("Replayed %d player steps\n", count)
		return
	}
	if *hz != 20 && *hz != 60 {
		log.Fatal("-simulation-hz must be 20 or 60")
	}
	var trace *traceWriter
	var output *os.File
	if *tracePath != "" {
		var err error
		output, err = os.OpenFile(*tracePath, os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0o600)
		if err != nil {
			log.Fatal(err)
		}
		trace = &traceWriter{hz: *hz}
	}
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
	listener, err := listenTransport(*transport, *address, tlsConfig)
	if err != nil {
		log.Fatal(err)
	}
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	fmt.Printf("Listening on %s\n", listener.Addr())
	var cluster *roomCluster
	if *clusterWorkers != 0 {
		if *transport != "tcp" || trace != nil {
			log.Fatal("room workers require TCP and do not support trace recording")
		}
		cluster, err = startRoomCluster(*saveDir, *clusterWorkers)
		if err != nil {
			log.Fatal(err)
		}
	}
	err = serveConfigured(ctx, listener, saves, *hz, trace, cluster)
	if cluster != nil {
		cluster.close()
	}
	saves.close()
	if trace != nil {
		traceErr := trace.write(output)
		closeErr := output.Close()
		if traceErr != nil {
			log.Fatal(traceErr)
		}
		if closeErr != nil {
			log.Fatal(closeErr)
		}
	}
	if err != nil {
		log.Fatal(err)
	}
}

func listenTransport(transport, address string, config *tls.Config) (net.Listener, error) {
	switch transport {
	case "tcp":
		listener, err := net.Listen("tcp", address)
		if err != nil {
			return nil, err
		}
		if config != nil {
			return tls.NewListener(listener, config), nil
		}
		return listener, nil
	case "quic":
		return listenQUIC(address, config)
	default:
		return nil, fmt.Errorf("unknown transport %q", transport)
	}
}
