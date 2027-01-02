CARGO ?= cargo
GO ?= go
CARGO_TARGET_DIR ?= target

LINUX_TARGET := x86_64-unknown-linux-gnu
WINDOWS_TARGET := x86_64-pc-windows-gnu
LINUX_BUILD := build/x86_64/linux
WINDOWS_BUILD := build/x86_64/windows

.PHONY: linux windows import-levels

.DEFAULT_GOAL := linux

import-levels:
	+$(CARGO) run --locked --package import-platformer --target-dir "$(CARGO_TARGET_DIR)"

linux: import-levels
	+$(CARGO) build --locked --release --package game --bin game --target "$(LINUX_TARGET)" --target-dir "$(CARGO_TARGET_DIR)"
	mkdir -p "$(LINUX_BUILD)/resources"
	cd examples/server && CGO_ENABLED=0 GOOS=linux GOARCH=amd64 $(GO) build -mod=readonly -trimpath -o "$(abspath $(LINUX_BUILD))/server" .
	cp "$(CARGO_TARGET_DIR)/$(LINUX_TARGET)/release/game" "$(LINUX_BUILD)/game"
	cp -R integration/game/resources/. "$(LINUX_BUILD)/resources/"

windows: import-levels
	+$(CARGO) build --locked --release --package game --bin game --target "$(WINDOWS_TARGET)" --target-dir "$(CARGO_TARGET_DIR)"
	mkdir -p "$(WINDOWS_BUILD)/resources"
	cd examples/server && CGO_ENABLED=0 GOOS=windows GOARCH=amd64 $(GO) build -mod=readonly -trimpath -o "$(abspath $(WINDOWS_BUILD))/server.exe" .
	cp "$(CARGO_TARGET_DIR)/$(WINDOWS_TARGET)/release/game.exe" "$(WINDOWS_BUILD)/game.exe"
	cp -R integration/game/resources/. "$(WINDOWS_BUILD)/resources/"
