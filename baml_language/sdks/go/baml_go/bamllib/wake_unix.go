//go:build darwin || linux

package bamllib

import (
	"fmt"
	"os"
	"syscall"
)

// pollable wraps the library's wake descriptor in an *os.File that Go's
// poller (kqueue, epoll) watches. It is a duplicate, so Go owns (and may
// close) its own descriptor while the library keeps its own. The
// non-blocking flag lives on the shared open file, which the library already
// set; it is set again because os.NewFile registers the descriptor with the
// poller only when it is non-blocking.
func pollable(fd int32) (*os.File, error) {
	dup, err := syscall.Dup(int(fd))
	if err != nil {
		return nil, fmt.Errorf("duplicate the BAML wake descriptor: %w", err)
	}
	syscall.CloseOnExec(dup)
	if err := syscall.SetNonblock(dup, true); err != nil {
		_ = syscall.Close(dup)
		return nil, fmt.Errorf("make the BAML wake descriptor non-blocking: %w", err)
	}
	return os.NewFile(uintptr(dup), "baml-wake"), nil
}
