// Package decodertest supplies bounded, in-memory decoder fixtures.
package decodertest

import (
	"encoding/binary"
	"testing"

	"google.golang.org/protobuf/proto"
)

const JSONLimit = 256 * 1024

func Frame(t testing.TB, packet proto.Message) []byte {
	t.Helper()
	payload, err := proto.Marshal(packet)
	if err != nil {
		t.Fatal(err)
	}
	return append(binary.BigEndian.AppendUint32(nil, uint32(len(payload))), payload...)
}
