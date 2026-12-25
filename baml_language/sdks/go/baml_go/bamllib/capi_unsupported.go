//go:build !((!bamllib_cgo && (darwin || linux) && (amd64 || arm64)) || (bamllib_cgo && cgo && (darwin || linux) && (amd64 || arm64)))

package bamllib

import (
	"errors"
	"fmt"
	"runtime"
)

// CallPath names the implementation that calls C, for tests and benchmarks.
const CallPath = "unsupported"

// openAPI on a target the runtime does not support: the package builds, and
// loading a library fails with a clear error.
func openAPI(string) (capi, error) {
	if cgoTagWithoutCgo {
		return nil, errors.New("the bamllib_cgo build tag needs cgo (CGO_ENABLED=1 and a C compiler)")
	}
	return nil, fmt.Errorf("%w (%s/%s)", errUnsupported, runtime.GOOS, runtime.GOARCH)
}
