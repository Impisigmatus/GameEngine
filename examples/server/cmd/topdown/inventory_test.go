package main

import (
	"context"
	"encoding/json"
	"net"
	"os"
	"path/filepath"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

func TestInventorySharedCases(t *testing.T) {
	data, err := os.ReadFile("../../../../integration/proto/inventory-cases.json")
	if err != nil {
		t.Fatal(err)
	}
	var cases []struct {
		Name, Operation     string
		Slots, Expected     inventory
		Source, Destination uint32
		Quantity            uint32
		Accepted            bool
	}
	if err := json.Unmarshal(data, &cases); err != nil {
		t.Fatal(err)
	}
	operations := map[string]protocol.InventoryOperation{
		"move":  protocol.InventoryOperation_INVENTORY_OPERATION_MOVE,
		"swap":  protocol.InventoryOperation_INVENTORY_OPERATION_SWAP,
		"split": protocol.InventoryOperation_INVENTORY_OPERATION_SPLIT,
		"merge": protocol.InventoryOperation_INVENTORY_OPERATION_MERGE,
	}
	for _, c := range cases {
		t.Run(c.Name, func(t *testing.T) {
			items := c.Slots
			var accepted bool
			if c.Operation == "add" {
				accepted = items.tryAdd(chestItem, c.Quantity)
			} else {
				operation, ok := operations[c.Operation]
				if !ok {
					t.Fatalf("unknown operation %q", c.Operation)
				}
				accepted = items.apply(&protocol.InventoryCommand{
					Operation: operation, Source: c.Source, Destination: c.Destination, Quantity: c.Quantity,
				})
			}
			if accepted != c.Accepted || items != c.Expected {
				t.Fatalf("got accepted=%v slots=%v, want accepted=%v slots=%v", accepted, items, c.Accepted, c.Expected)
			}
		})
	}
}

func TestFullInventoryLeavesChestClosed(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	s := simulation{level: scene, actors: make(map[uint64]*actor)}
	player := s.join()
	player.p = scene.cellCenter(3, 6)
	if !player.inventory.tryAdd(chestItem, inventorySlots*16) {
		t.Fatal("could not fill test inventory")
	}
	before := player.inventory
	s.refreshChunks(s.orderedActors())
	s.openNearby(player)
	if s.opened["west-lockbox"] || player.inventory != before {
		t.Fatal("failed pickup changed chest or inventory")
	}
}

func TestInventoryTwoClientsAndRestart(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	// Both actors spawn within reach of the same chest.
	scene.spawns = []vec{scene.cellCenter(3, 6)}
	dir := t.TempDir()
	legacy := []byte(`{"version":1,"map_id":"courtyard","map_version":1,"opened":["east-lockbox"]}`)
	if err := os.WriteFile(filepath.Join(dir, "world.json"), legacy, 0600); err != nil {
		t.Fatal(err)
	}
	start := func() (string, func()) {
		saves, opened, err := openWorldSaves(dir, scene)
		if err != nil {
			t.Fatal(err)
		}
		if !opened["east-lockbox"] {
			t.Fatal("legacy chest state was not preserved")
		}
		listener, err := net.Listen("tcp", "127.0.0.1:0")
		if err != nil {
			t.Fatal(err)
		}
		ctx, cancel := context.WithCancel(context.Background())
		done := make(chan error, 1)
		go func() { done <- serve(ctx, listener, scene, opened, saves, worldRates{}) }()
		stopped := false
		stop := func() {
			if stopped {
				return
			}
			stopped = true
			cancel()
			err := <-done
			saves.close()
			if err != nil {
				t.Error(err)
			}
		}
		t.Cleanup(stop)
		return listener.Addr().String(), stop
	}
	connect := func(address, token string, wantProfile bool) (net.Conn, string) {
		conn, err := net.DialTimeout("tcp", address, 2*time.Second)
		if err != nil {
			t.Fatal(err)
		}
		t.Cleanup(func() { conn.Close() })
		if err := conn.SetDeadline(time.Now().Add(4 * time.Second)); err != nil {
			t.Fatal(err)
		}
		write := &protocol.Packet{Body: &protocol.Packet_Hello{Hello: &protocol.Hello{
			Version: version, ResumeToken: token, RequestProfile: wantProfile,
		}}}
		if err := writePacket(conn, write); err != nil {
			t.Fatal(err)
		}
		packet, err := readPacket(conn)
		if err != nil || packet.GetWelcome() == nil {
			t.Fatalf("welcome missing: %v", err)
		}
		return conn, packet.GetWelcome().ResumeToken
	}
	wait := func(conn net.Conn, condition func(*protocol.Snapshot) bool) *protocol.Snapshot {
		for {
			packet, err := readPacket(conn)
			if err != nil {
				t.Fatal(err)
			}
			if snap := packet.GetSnapshot(); snap != nil && condition(snap) {
				return snap
			}
		}
	}
	isOpened := func(snapshot *protocol.Snapshot) bool {
		for _, chunk := range snapshot.Chunks {
			for _, chest := range chunk.Chests {
				if chest.Id == "west-lockbox" && chest.Opened {
					return true
				}
			}
		}
		return false
	}
	address, stop := start()
	first, firstToken := connect(address, "", true)
	second, secondToken := connect(address, "", true)
	if !validResumeToken(firstToken) || !validResumeToken(secondToken) || firstToken == secondToken {
		t.Fatal("clients did not receive distinct private profiles")
	}
	interact := &protocol.Packet{Body: &protocol.Packet_Input{Input: &protocol.Input{Interact: 1}}}
	for _, conn := range []net.Conn{first, second} {
		if err := writePacket(conn, interact); err != nil {
			t.Fatal(err)
		}
	}
	a, b := wait(first, isOpened).GetInventory().GetSlots(), wait(second, isOpened).GetInventory().GetSlots()
	if len(a)+len(b) != 1 {
		t.Fatalf("exactly one client should receive loot: %v / %v", a, b)
	}
	winner, token, slots := first, firstToken, a
	if len(b) != 0 {
		winner, token, slots = second, secondToken, b
	}
	if slots[0].Quantity != chestQuantity || slots[0].Index != 0 {
		t.Fatalf("unexpected loot: %v", slots)
	}
	split := &protocol.Packet{Body: &protocol.Packet_InventoryCommand{InventoryCommand: &protocol.InventoryCommand{
		Sequence: 1, Operation: protocol.InventoryOperation_INVENTORY_OPERATION_SPLIT, Source: 0, Destination: 1, Quantity: 1,
	}}}
	if err := writePacket(winner, split); err != nil {
		t.Fatal(err)
	}
	ack := wait(winner, func(s *protocol.Snapshot) bool { return s.GetInventory().GetSequence() == 1 })
	if !ack.GetInventory().GetAccepted() {
		t.Fatal("split was rejected")
	}
	swap := &protocol.Packet{Body: &protocol.Packet_InventoryCommand{InventoryCommand: &protocol.InventoryCommand{
		Sequence: 2, Operation: protocol.InventoryOperation_INVENTORY_OPERATION_SWAP, Source: 0, Destination: 1,
	}}}
	barrier := &protocol.Packet{Body: &protocol.Packet_InventoryCommand{InventoryCommand: &protocol.InventoryCommand{
		Sequence: 3, Operation: protocol.InventoryOperation_INVENTORY_OPERATION_MOVE, Source: 0, Destination: inventorySlots,
	}}}
	for _, packet := range []*protocol.Packet{swap, swap, barrier} {
		if err := writePacket(winner, packet); err != nil {
			t.Fatal(err)
		}
	}
	checkSlots := func(state *protocol.InventoryState) {
		t.Helper()
		slots := state.GetSlots()
		if len(slots) != 2 || slots[0].Index != 0 || slots[0].Quantity != 1 || slots[1].Index != 1 || slots[1].Quantity != 2 {
			t.Fatalf("swap must apply exactly once: %v", state)
		}
	}
	ack = wait(winner, func(s *protocol.Snapshot) bool { return s.GetInventory().GetSequence() == 3 })
	if ack.GetInventory().GetAccepted() {
		t.Fatal("invalid destination was accepted")
	}
	checkSlots(ack.GetInventory())
	stop()
	address, _ = start()
	resumed, restoredToken := connect(address, token, false)
	if restoredToken != token {
		t.Fatal("resume replaced the profile token")
	}
	checkSlots(wait(resumed, isOpened).GetInventory())
	_, guestToken := connect(address, "", false)
	if guestToken != "" {
		t.Fatal("guest unexpectedly allocated a persistent profile")
	}
}
