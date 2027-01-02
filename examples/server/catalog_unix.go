//go:build unix

package main

import (
	"os"
	"path/filepath"

	"golang.org/x/sys/unix"
)

func lockRoomCatalog(file *os.File) error {
	return unix.Flock(int(file.Fd()), unix.LOCK_EX|unix.LOCK_NB)
}

func publishRoomCatalog(source, destination string) (bool, error) {
	parent, err := os.Open(filepath.Dir(destination))
	if err != nil {
		return false, err
	}
	defer parent.Close()
	if err := os.Rename(source, destination); err != nil {
		return false, err
	}
	return true, parent.Sync()
}
