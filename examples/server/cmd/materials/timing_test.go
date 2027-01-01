package main

import (
	"context"
	"encoding/binary"
	"fmt"
	"net"
	"os"
	"runtime"
	"slices"
	"testing"
	"time"
	"unsafe"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/materials/protocol"
	"google.golang.org/protobuf/proto"
)

func TestMaterialsTiming(t *testing.T) {
	if os.Getenv("MATERIALS_TIMING") != "1" {
		t.Skip("set MATERIALS_TIMING=1")
	}
	w := testWorld(t)
	for y := 1; y < side-1; y++ {
		for x := 1; x < side-1; x++ {
			noise := mix(w.seed ^ uint32(y*side+x))
			if noise%10 < 6 {
				w.setCell(x, y, byte(noise%5+1))
			}
			if y%42 == 25 && (x+y)%64 < 40 {
				w.setCell(x, y, 6)
			}
		}
	}
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	var clients [2]net.Conn
	hello, err := proto.Marshal(&protocol.Packet{Body: &protocol.Packet_Hello{
		Hello: &protocol.Hello{Version: version, CatalogRevision: w.catalog.revision},
	}})
	if err != nil {
		t.Fatal(err)
	}
	header := binary.BigEndian.AppendUint32(nil, uint32(len(hello)))
	for i := range clients {
		client, err := net.Dial("tcp", listener.Addr().String())
		if err != nil {
			t.Fatal(err)
		}
		clients[i] = client
		defer client.Close()
		if _, err := client.Write(append(header, hello...)); err != nil {
			t.Fatal(err)
		}
		go func() {
			for {
				if _, err := readPacket(client); err != nil {
					return
				}
			}
		}()
	}
	const warmup, samples = 240, 1201
	var tick, sim, publish []time.Duration
	var awake, wire []int
	disconnected := false
	ctx, cancel := context.WithTimeout(context.Background(), 35*time.Second)
	defer cancel()
	run(ctx, listener, w, func(sample tickSample) {
		if w.tick > warmup {
			disconnected = disconnected || sample.peers != len(clients)
			tick = append(tick, sample.total)
			sim = append(sim, sample.simulation)
			awake = append(awake, sample.awake)
			if w.tick%3 == 0 {
				publish = append(publish, sample.simulation+sample.publication)
				wire = append(wire, sample.bytes)
			}
		}
		// Keep gravity and cross-chunk movement active after warmup.
		for x := 16; x < side-16; x++ {
			if w.cells[2*side+x] == 0 {
				w.setCell(x, 2, byte((x/16+int(w.tick/60))%5+1))
			}
			if w.cells[(side-2)*side+x] != 0 {
				w.setCell(x, side-2, 0)
			}
		}
		if len(tick) == samples {
			cancel()
		}
	})
	if disconnected {
		t.Fatal("both peers must remain connected throughout measurement")
	}
	if len(tick) != samples || len(wire) != 400 {
		t.Fatalf("incomplete timing run: %d / %d", len(tick), len(wire))
	}
	total := 0
	for _, bytes := range wire {
		if bytes == 0 {
			t.Fatal("no connected peers during sample")
		}
		total += bytes
	}
	fmt.Printf("materials wall p95=%s p99=%s sim p95=%s p99=%s publish p95=%s p99=%s avg_enqueued_tcp_bytes_per_client_at_20hz=%d awake_p50=%d state_bytes=%d go=%s\n",
		percentile(tick, 95), percentile(tick, 99), percentile(sim, 95), percentile(sim, 99),
		percentile(publish, 95), percentile(publish, 99), total*20/(2*len(wire)),
		percentile(awake, 50), unsafe.Sizeof(*w), runtime.Version())
}

func percentile[T ~int | ~int64](values []T, p int) T {
	slices.Sort(values)
	return values[(len(values)*p+99)/100-1]
}
