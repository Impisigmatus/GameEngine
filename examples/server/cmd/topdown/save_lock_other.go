//go:build !windows && !darwin && !dragonfly && !freebsd && !linux && !netbsd && !openbsd

package main

import (
	"errors"
	"os"
)

func lockSave(_ *os.File) error {
	return errors.ErrUnsupported
}

func unlockSave(_ *os.File) error {
	return errors.ErrUnsupported
}
