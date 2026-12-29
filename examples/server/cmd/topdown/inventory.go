package main

import (
	"crypto/rand"
	"crypto/tls"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net"

	"github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"
)

const (
	inventorySlots       = 8
	chestItem            = "coin"
	chestQuantity        = 3
	maxInventoryProfiles = 512
)

type itemStack struct {
	ItemID   string `json:"item_id"`
	Quantity uint32 `json:"quantity"`
}

type inventory [inventorySlots]itemStack

func stackLimit(id string) uint32 {
	if id == chestItem {
		return 16
	}
	return 0
}

func (inv *inventory) tryAdd(id string, quantity uint32) bool {
	limit := stackLimit(id)
	if quantity == 0 || limit == 0 {
		return false
	}
	next := *inv
	for _, empty := range []bool{false, true} {
		for index, slot := range next {
			if (!empty && slot.ItemID != id) || (empty && slot.ItemID != "") {
				continue
			}
			added := min(quantity, limit-slot.Quantity)
			next[index] = itemStack{id, slot.Quantity + added}
			quantity -= added
			if quantity == 0 {
				*inv = next
				return true
			}
		}
	}
	return false
}

func (inv *inventory) apply(command *protocol.InventoryCommand) bool {
	source, destination := command.GetSource(), command.GetDestination()
	if source >= inventorySlots || destination >= inventorySlots || source == destination {
		return false
	}
	from, to := inv[source], inv[destination]
	if from.Quantity == 0 {
		return false
	}
	switch command.Operation {
	case protocol.InventoryOperation_INVENTORY_OPERATION_MOVE:
		if to.Quantity != 0 {
			return false
		}
		inv[source], inv[destination] = to, from
	case protocol.InventoryOperation_INVENTORY_OPERATION_SWAP:
		if to.Quantity == 0 {
			return false
		}
		inv[source], inv[destination] = to, from
	case protocol.InventoryOperation_INVENTORY_OPERATION_SPLIT:
		if to.Quantity != 0 || command.Quantity == 0 || command.Quantity >= from.Quantity {
			return false
		}
		inv[source].Quantity -= command.Quantity
		inv[destination] = itemStack{from.ItemID, command.Quantity}
	case protocol.InventoryOperation_INVENTORY_OPERATION_MERGE:
		if from.ItemID != to.ItemID || from.Quantity > stackLimit(from.ItemID)-to.Quantity {
			return false
		}
		inv[destination].Quantity += from.Quantity
		inv[source] = itemStack{}
	default:
		return false
	}
	return true
}

func (inv inventory) valid() bool {
	for _, stack := range inv {
		if stack.Quantity == 0 && stack.ItemID == "" {
			continue
		}
		if stack.Quantity == 0 || stack.Quantity > stackLimit(stack.ItemID) {
			return false
		}
	}
	return true
}

func (s *simulation) saveInventory(p *actor) {
	if p.token != "" {
		s.profiles[p.token] = p.inventory
	}
	if s.saves != nil {
		s.saves.enqueue(s.opened, s.profiles)
	}
}

func (p *actor) inventorySnapshot() *protocol.InventoryState {
	wire := &protocol.InventoryState{Sequence: p.inventorySequence, Accepted: p.inventoryAccepted}
	for index, slot := range p.inventory {
		if slot.Quantity > 0 {
			wire.Slots = append(wire.Slots, &protocol.InventorySlot{
				Index: uint32(index), ItemId: slot.ItemID, Quantity: slot.Quantity,
			})
		}
	}
	return wire
}

func trustedProfileTransport(conn net.Conn) bool {
	if _, ok := conn.(*tls.Conn); ok {
		return true
	}
	addr, ok := conn.RemoteAddr().(*net.TCPAddr)
	return ok && addr.IP.IsLoopback()
}

func validResumeToken(token string) bool {
	bytes, err := hex.DecodeString(token)
	return err == nil && len(bytes) == 32 && hex.EncodeToString(bytes) == token
}

func newResumeToken() string {
	var bytes [32]byte
	rand.Read(bytes[:])
	return hex.EncodeToString(bytes[:])
}

func (inv *inventory) UnmarshalJSON(data []byte) error {
	var slots []itemStack
	if err := json.Unmarshal(data, &slots); err != nil {
		return err
	}
	if len(slots) != inventorySlots {
		return errors.New("invalid top-down inventory slot count")
	}
	copy(inv[:], slots)
	return nil
}
