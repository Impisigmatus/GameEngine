//go:build darwin || dragonfly || freebsd || linux || netbsd || openbsd

package main

import (
	"os"
	"syscall"
)

func lockSave(file *os.File) error {
	return syscall.Flock(int(file.Fd()), syscall.LOCK_EX|syscall.LOCK_NB)
}

func unlockSave(file *os.File) error {
	return syscall.Flock(int(file.Fd()), syscall.LOCK_UN)
}
