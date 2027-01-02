package main

import (
	"errors"
	"os"
	"path/filepath"
	"sync"
	"testing"
)

func TestRoomCatalogDrainAndRecover(t *testing.T) {
	dir := t.TempDir()
	catalog, err := openRoomCatalog(dir)
	if err != nil {
		t.Fatal(err)
	}
	for _, node := range []string{"node-a", "node-b"} {
		if err := catalog.register(node); err != nil {
			t.Fatal(err)
		}
	}
	first, err := catalog.assign()
	if err != nil || first.Owner.Node != "node-a" {
		t.Fatalf("first assignment: %+v, %v", first, err)
	}
	if err := catalog.drain("node-a"); err != nil {
		t.Fatal(err)
	}
	second, err := catalog.assign()
	if err != nil || second.Owner.Node != "node-b" {
		t.Fatalf("assignment after drain: %+v, %v", second, err)
	}
	if room, ok := catalog.resolve(first.ID); !ok || room.Owner != first.Owner {
		t.Fatalf("drain moved the active room: %+v, %t", room, ok)
	}
	progress := savedProgress{Version: saveVersion, Level: 1, Checkpoint: 1}
	if err := catalog.commitCheckpoint(first.ID, first.Owner, 1, progress); err != nil {
		t.Fatal(err)
	}
	catalog.offline("node-a")
	if err := catalog.commitCheckpoint(first.ID, first.Owner, 2, progress); !errors.Is(err, errStaleOwner) {
		t.Fatalf("offline worker checkpoint: %v", err)
	}
	recovered, err := catalog.recover(first.ID)
	if err != nil || recovered.Owner != (roomOwner{Node: "node-b", Generation: 2}) {
		t.Fatalf("recovered ownership: %+v, %v", recovered, err)
	}
	if recovered.Checkpoint != (roomCheckpoint{Owner: first.Owner, Revision: 1, Progress: progress}) {
		t.Fatalf("checkpoint was lost during recovery: %+v", recovered.Checkpoint)
	}
	if err := catalog.release(first.ID, first.Owner); !errors.Is(err, errStaleOwner) {
		t.Fatalf("old owner release: %v", err)
	}
	if err := catalog.close(); err != nil {
		t.Fatal(err)
	}
	reopened, err := openRoomCatalog(dir)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { reopened.close() })
	if err := reopened.register("node-b"); err == nil {
		t.Fatal("recorded worker identity was reused")
	}
	if err := reopened.register("node-c"); err != nil {
		t.Fatal(err)
	}
	again, err := reopened.recover(first.ID)
	if err != nil || again.Owner.Generation != 3 || again.Checkpoint != recovered.Checkpoint {
		t.Fatalf("recovery after coordinator restart: %+v, %v", again, err)
	}
}

func TestRoomCatalogConcurrentRecovery(t *testing.T) {
	catalog, err := openRoomCatalog(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { catalog.close() })
	for _, node := range []string{"node-a", "node-b", "node-c"} {
		if err := catalog.register(node); err != nil {
			t.Fatal(err)
		}
	}
	room, err := catalog.assign()
	if err != nil {
		t.Fatal(err)
	}
	progress := savedProgress{Version: saveVersion, Level: 1}
	if err := catalog.commitCheckpoint(room.ID, room.Owner, 1, progress); err != nil {
		t.Fatal(err)
	}
	catalog.offline(room.Owner.Node)
	var attempts sync.WaitGroup
	results := make(chan error, 2)
	for range 2 {
		attempts.Go(func() {
			_, err := catalog.recover(room.ID)
			results <- err
		})
	}
	attempts.Wait()
	close(results)
	successes := 0
	for err := range results {
		if err == nil {
			successes++
		}
	}
	if successes != 1 {
		t.Fatalf("successful recoveries = %d, want 1", successes)
	}
}

func TestRoomCatalogFailedCheckpointKeepsConfirmedRevision(t *testing.T) {
	dir := t.TempDir()
	catalog, err := openRoomCatalog(dir)
	if err != nil {
		t.Fatal(err)
	}
	if err := catalog.register("node-a"); err != nil {
		t.Fatal(err)
	}
	room, err := catalog.assign()
	if err != nil {
		t.Fatal(err)
	}
	progress := savedProgress{Version: saveVersion, Level: 1}
	if err := catalog.commitCheckpoint(room.ID, room.Owner, 1, progress); err != nil {
		t.Fatal(err)
	}

	// Force publication to fail without modifying the confirmed file.
	invalidDestination := filepath.Join(dir, "blocked")
	if err := os.Mkdir(invalidDestination, 0700); err != nil {
		t.Fatal(err)
	}
	catalog.path = invalidDestination
	progress.Checkpoint = 1
	if err := catalog.commitCheckpoint(room.ID, room.Owner, 2, progress); err == nil {
		t.Fatal("failed publication was acknowledged")
	}
	current, ok := catalog.resolve(room.ID)
	if !ok || current.Checkpoint.Revision != 1 || current.Checkpoint.Progress.Checkpoint != 0 {
		t.Fatalf("failed write changed published checkpoint: %+v, %t", current, ok)
	}
	if err := catalog.close(); err != nil {
		t.Fatal(err)
	}
	reopened, err := openRoomCatalog(dir)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { reopened.close() })
	if got := reopened.state.Rooms[room.ID].Checkpoint; got != current.Checkpoint {
		t.Fatalf("disk checkpoint differs from confirmed state: %+v", got)
	}
}

func TestRoomCatalogRejectsSecondCoordinatorAndMalformedState(t *testing.T) {
	dir := t.TempDir()
	first, err := openRoomCatalog(dir)
	if err != nil {
		t.Fatal(err)
	}
	if second, err := openRoomCatalog(dir); err == nil {
		second.close()
		t.Fatal("second coordinator acquired the same catalog")
	}
	if err := first.close(); err != nil {
		t.Fatal(err)
	}
	for _, data := range []string{"{}", "null", `{"version":1,"rooms":null}`} {
		if err := os.WriteFile(filepath.Join(dir, "rooms.json"), []byte(data), 0600); err != nil {
			t.Fatal(err)
		}
		if catalog, err := openRoomCatalog(dir); err == nil {
			catalog.close()
			t.Fatalf("malformed catalog accepted: %s", data)
		}
	}
}

func TestRoomCatalogDiscardsOfflineRoomWithoutCheckpoint(t *testing.T) {
	catalog, err := openRoomCatalog(t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { catalog.close() })
	for _, node := range []string{"node-a", "node-b"} {
		if err := catalog.register(node); err != nil {
			t.Fatal(err)
		}
	}
	room, err := catalog.assign()
	if err != nil {
		t.Fatal(err)
	}
	catalog.offline(room.Owner.Node)
	if _, err := catalog.recover(room.ID); !errors.Is(err, errRoomDiscarded) {
		t.Fatalf("recovery without checkpoint: %v", err)
	}
	if _, exists := catalog.state.Rooms[room.ID]; exists {
		t.Fatal("abandoned room is still in the catalog")
	}
	next, err := catalog.assign()
	if err != nil || next.ID <= room.ID {
		t.Fatalf("abandoned room ID was reused: %+v, %v", next, err)
	}
}
