package main

import (
	"math"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
	"google.golang.org/protobuf/proto"
)

const fullSnapshotInterval = 20

// Keep entities just outside the active radius until they cross a wider
// boundary, so small movements at the edge do not churn the client world.
const (
	enterRadius = 2.58
	leaveRadius = 2.66
)

type snapshotStream struct {
	simulationHz uint64
	baseline     *protocol.WorldSnapshot
	visible      *protocol.WorldSnapshot
	fullTick     uint64
	zoneSequence uint64
}

func (stream *snapshotStream) encode(id uint64, state *protocol.WorldSnapshot, forceFull bool) (*protocol.WorldSnapshot, *protocol.WorldSnapshot) {
	next := &protocol.WorldSnapshot{
		Tick: state.GetTick(), Transition: state.GetTransition(), Scene: state.GetScene(),
		Platforms: state.GetPlatforms(), Prediction: state.GetPrediction(),
	}
	previous := stream.baseline
	oldPlayers := make(map[uint64]*protocol.PlayerState)
	if previous != nil && previous.GetTransition() == state.GetTransition() {
		for _, player := range previous.GetPlayers() {
			oldPlayers[player.GetId()] = player
		}
	}
	visiblePlayers := oldPlayers
	if stream.visible != nil && stream.visible != previous {
		visiblePlayers = make(map[uint64]*protocol.PlayerState)
		if stream.visible.GetTransition() == state.GetTransition() {
			for _, player := range stream.visible.GetPlayers() {
				visiblePlayers[player.GetId()] = player
			}
		}
	}
	own := state.GetPrediction()
	for _, player := range state.GetPlayers() {
		radius := enterRadius
		if visiblePlayers[player.GetId()] != nil {
			radius = leaveRadius
		}
		if player.GetId() == id || math.Abs(float64(player.GetX())-own.GetX()) <= radius {
			next.Players = append(next.Players, player)
		}
	}
	if forceFull || previous == nil || previous.GetTransition() != next.GetTransition() ||
		next.GetTick()-stream.fullTick >= max(fullSnapshotInterval, stream.simulationHz) {
		return next, next
	}
	delta := &protocol.WorldSnapshot{
		Tick: next.GetTick(), Transition: next.GetTransition(),
		BaselineTick: previous.GetTick(), Prediction: next.GetPrediction(),
	}
	for _, player := range next.GetPlayers() {
		if !proto.Equal(oldPlayers[player.GetId()], player) {
			delta.Players = append(delta.Players, player)
		}
		delete(oldPlayers, player.GetId())
	}
	for _, player := range previous.GetPlayers() {
		if oldPlayers[player.GetId()] != nil {
			delta.RemovedPlayers = append(delta.RemovedPlayers, player.GetId())
		}
	}
	oldPlatforms := make(map[uint32]*protocol.Platform)
	for _, platform := range previous.GetPlatforms() {
		oldPlatforms[platform.GetId()] = platform
	}
	for _, platform := range next.GetPlatforms() {
		if !proto.Equal(oldPlatforms[platform.GetId()], platform) {
			delta.Platforms = append(delta.Platforms, platform)
		}
		delete(oldPlatforms, platform.GetId())
	}
	for _, platform := range previous.GetPlatforms() {
		if oldPlatforms[platform.GetId()] != nil {
			delta.RemovedPlatforms = append(delta.RemovedPlatforms, platform.GetId())
		}
	}
	return next, delta
}
