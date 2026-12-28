package main

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/Impisigmatus/GameEngine/examples/server/protocol"
)

func TestSavedProgressSurvivesRestartAndRestoresGroup(t *testing.T) {
	useTestLevels(t)
	dir := t.TempDir()
	store, err := openSaves(dir)
	if err != nil {
		t.Fatal(err)
	}
	first := newLobby()
	first.saves = store
	now := time.Now()
	host, err := first.connectWithResume(nil, true, now)
	if err != nil {
		t.Fatal(err)
	}
	command := func(l *lobby, client *lobbyClient, action protocol.LobbyCommand_Action, code string, roomID uint64) {
		t.Helper()
		err := l.command(client, client.membership, &protocol.LobbyCommand{
			Action: action, SaveCode: code, RoomId: roomID, Ready: true,
		})
		if err != nil {
			t.Fatal(err)
		}
	}
	command(first, host, protocol.LobbyCommand_CREATE, "", 0)
	command(first, host, protocol.LobbyCommand_READY, "", 0)
	command(first, host, protocol.LobbyCommand_START, "", 0)
	code := host.room.saveCode
	if len(code) != 32 {
		t.Fatalf("unexpected save code length: %d", len(code))
	}
	simulation := host.room.world
	simulation.switchLevel(levels[1], []uint64{host.id})
	p := simulation.players[host.id]
	zone := levels[1].zone
	p.x, p.y = (zone.minX+zone.maxX)/2, (zone.minY+zone.maxY)/2
	first.tick(now)
	if got := simulation.progress(); got != (savedProgress{saveVersion, 2, 1}) {
		t.Fatalf("checkpoint was not activated: %+v", got)
	}
	p.x, p.y = -1.27, -0.8
	p.inputSequence, p.jumpSequence = 15, 3
	for i := range 12 {
		first.tick(now.Add(time.Duration(i+1) * tickInterval))
		if p.respawnEpoch == 1 {
			break
		}
	}
	x, y := levels[1].checkpointSpawn(p.slot)
	if p.x != x || p.y != y || p.respawnEpoch != 1 || p.vy != 0 ||
		p.acknowledgedInput != 15 || p.jumpSequence != 3 {
		t.Fatalf("respawn did not reset position or retain input cursors: %+v", p)
	}
	store.close()

	restarted, err := openSaves(dir)
	if err != nil {
		t.Fatal(err)
	}
	defer restarted.close()
	second := newLobby()
	second.saves = restarted
	newHost, err := second.connectWithResume(nil, true, now)
	if err != nil {
		t.Fatal(err)
	}
	guest := second.connect()
	if err := second.command(guest, guest.membership, &protocol.LobbyCommand{Action: protocol.LobbyCommand_RESTORE, SaveCode: code}); err == nil {
		t.Fatal("insecure transport restored a save")
	}
	command(second, newHost, protocol.LobbyCommand_RESTORE, strings.ToUpper(code), 0)
	if newHost.room.world != nil {
		t.Fatal("restored room started before the group was ready")
	}
	command(second, guest, protocol.LobbyCommand_JOIN, "", newHost.room.id)
	command(second, newHost, protocol.LobbyCommand_READY, "", 0)
	command(second, guest, protocol.LobbyCommand_READY, "", 0)
	command(second, newHost, protocol.LobbyCommand_START, "", 0)
	restored := newHost.room.world
	if got := restored.progress(); got != (savedProgress{saveVersion, 2, 1}) || len(restored.players) != 2 {
		t.Fatalf("group was not restored: %+v", got)
	}
	for _, player := range restored.players {
		x, y := levels[1].checkpointSpawn(player.slot)
		if player.x != x || player.y != y {
			t.Fatalf("player did not spawn at saved checkpoint: %+v", player)
		}
	}
}

func TestSaveRejectsBadFilesAndPreservesPreviousProgress(t *testing.T) {
	dir := t.TempDir()
	s := &saveStore{dir: dir}
	code := strings.Repeat("a", 32)
	path := filepath.Join(dir, code+".json")
	for _, invalid := range []string{
		`{"version":1,"level":`, `{"version":2,"level":1,"checkpoint":0}`,
		`{"version":1,"level":3,"checkpoint":1}`, `{"version":1,"level":1,"checkpoint":2}`,
		`{"version":1,"level":1}{}`, strings.Repeat(" ", maxSaveBytes+1),
	} {
		if err := os.WriteFile(path, []byte(invalid), 0600); err != nil {
			t.Fatal(err)
		}
		if _, err := s.load(code); err == nil {
			t.Fatal("accepted invalid save")
		}
	}
	if _, err := s.load("../" + code); err == nil {
		t.Fatal("accepted unvalidated pathname")
	}
	previous := savedProgress{saveVersion, 1, 1}
	if err := s.write(code, previous); err != nil {
		t.Fatal(err)
	}
	// Force the temporary file creation to fail before replacement by
	// temporarily making the configured directory refer to a regular file.
	s.dir = path
	if err := s.write(code, savedProgress{saveVersion, 2, 0}); err == nil {
		t.Fatal("expected write error")
	}
	s.dir = dir
	if read, err := s.load(code); err != nil || read != previous {
		t.Fatalf("previous save was lost: %+v %v", read, err)
	}
}

func TestFailedSaveWriteRetriesAtShutdown(t *testing.T) {
	dir := t.TempDir()
	blockingFile := filepath.Join(dir, "slot")
	if err := os.WriteFile(blockingFile, []byte("not a directory"), 0600); err != nil {
		t.Fatal(err)
	}
	code := strings.Repeat("b", 32)
	progress := savedProgress{saveVersion, 2, 1}
	s := &saveStore{
		dir:     blockingFile,
		pending: map[string]savedProgress{code: progress},
		updates: make(chan struct{}, 1),
		done:    make(chan struct{}),
	}
	s.flush()
	if s.pending[code] != progress {
		t.Fatal("failed write did not retain the pending progress")
	}
	if err := os.Remove(blockingFile); err != nil {
		t.Fatal(err)
	}
	if err := os.Mkdir(blockingFile, 0700); err != nil {
		t.Fatal(err)
	}
	go s.run()
	s.close()
	// Use a clean store to ensure the result came from disk.
	s = &saveStore{dir: blockingFile}
	if got, err := s.load(code); err != nil || got != progress {
		t.Fatalf("shutdown did not retry saved progress: %+v %v", got, err)
	}
}
