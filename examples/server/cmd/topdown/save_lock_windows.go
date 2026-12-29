package main

import (
	"os"
	"syscall"
	"unsafe"
)

var (
	saveKernel32 = syscall.NewLazyDLL("kernel32.dll")
	lockFileEx   = saveKernel32.NewProc("LockFileEx")
	unlockFileEx = saveKernel32.NewProc("UnlockFileEx")
)

func lockSave(file *os.File) error {
	const lockfileFailImmediately = 1
	const lockfileExclusiveLock = 2
	var offset syscall.Overlapped
	ok, _, err := lockFileEx.Call(file.Fd(), lockfileFailImmediately|lockfileExclusiveLock,
		0, 1, 0, uintptr(unsafe.Pointer(&offset)))
	if ok == 0 {
		return err
	}
	return nil
}

func unlockSave(file *os.File) error {
	var offset syscall.Overlapped
	ok, _, err := unlockFileEx.Call(file.Fd(), 0, 1, 0, uintptr(unsafe.Pointer(&offset)))
	if ok == 0 {
		return err
	}
	return nil
}
