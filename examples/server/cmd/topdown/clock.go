package main

import "github.com/Impisigmatus/GameEngine/examples/server/cmd/topdown/protocol"

const (
	wallTicksPerSecond = 20
	secondsPerHour     = 3600
	secondsPerDay      = 24 * secondsPerHour
	defaultClockRate   = 60
	maxClockRate       = secondsPerDay
	maxSimulationRate  = 4
)

type worldClock struct {
	units uint64 // Twentieths of a game second since 08:00 on day 1.
}

func (c *worldClock) advance(rate uint32) {
	c.units += uint64(rate)
}

func (c worldClock) reading() *protocol.WorldClock {
	seconds := c.units/wallTicksPerSecond + 8*secondsPerHour
	return &protocol.WorldClock{
		Day:         seconds/secondsPerDay + 1,
		SecondOfDay: uint32(seconds % secondsPerDay),
	}
}

func (c worldClock) night() bool {
	second := c.reading().SecondOfDay
	return second < 6*secondsPerHour || second >= 18*secondsPerHour
}

type worldRates struct {
	clock      uint32
	simulation int
}
