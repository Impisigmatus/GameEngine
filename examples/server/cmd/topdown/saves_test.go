package main

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestWorldSaveLockRejectsSecondOwnerAndReleases(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	first, _, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	if second, _, err := openWorldSaves(dir, scene); err == nil {
		second.close()
		first.close()
		t.Fatal("second writer acquired the save")
	}
	if err := first.close(); err != nil {
		t.Fatal(err)
	}
	second, _, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	if err := second.close(); err != nil {
		t.Fatal(err)
	}

	// An invalid save must not leave the sidecar locked.
	path := filepath.Join(dir, "world.json")
	if err := os.WriteFile(path, []byte("broken"), 0600); err != nil {
		t.Fatal(err)
	}
	if writer, _, err := openWorldSaves(dir, scene); err == nil {
		writer.close()
		t.Fatal("invalid save opened")
	}
	if err := os.Remove(path); err != nil {
		t.Fatal(err)
	}
	writer, _, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	if err := writer.close(); err != nil {
		t.Fatal(err)
	}
}

func TestWorldSaveCloseReportsFinalWriteFailure(t *testing.T) {
	scene, err := parseLevel(mapJSON)
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	path := filepath.Join(dir, "world.json")
	initial := worldChanges{Version: saveVersion, MapID: scene.id, MapVersion: scene.version,
		Opened: []string{"west-lockbox"}}
	if err := writeChanges(path, initial); err != nil {
		t.Fatal(err)
	}
	writer, opened, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	failure := errors.New("injected write failure")
	writer.write = func(string, worldChanges) error { return failure }
	opened["east-lockbox"] = true
	writer.enqueue(opened, nil)
	if err := writer.close(); !errors.Is(err, failure) {
		t.Fatalf("close returned %v, want %v", err, failure)
	}
	writer, restored, err := openWorldSaves(dir, scene)
	if err != nil {
		t.Fatal(err)
	}
	if err := writer.close(); err != nil {
		t.Fatal(err)
	}
	if !restored["west-lockbox"] || restored["east-lockbox"] {
		t.Fatalf("last valid save changed: %v", restored)
	}
}
