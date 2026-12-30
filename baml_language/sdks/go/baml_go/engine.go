package baml_go

import (
	"context"
	"errors"

	"github.com/boundaryml/baml-go/internal/cffi"
)

// errNoEngine is what an operation that needed the embedded BAML engine
// returns. That engine is gone: a generated package calls a library built
// with `baml build --shared` through the bamllib module instead.
var errNoEngine = errors.New("this module no longer loads the embedded BAML engine; regenerate the Go SDK with `baml bridge build` and call the generated functions")

// The operations below are what media values, opaque handles and types naming
// a run-time declaration asked of the engine. Nothing hands Go an engine
// handle any more, so only building a media value reaches one.

func ensureNativeRuntime(context.Context) error { return errNoEngine }

func nativeHandleClone(uint64) (uint64, error) { return 0, errNoEngine }

func nativeHandleRelease(uint64) {}

func nativeMediaConstruct(mediaConstructor, cffi.MediaTypeEnum, string, *string) (uint64, cffi.BamlHandleType, error) {
	return 0, cffi.BamlHandleType_HANDLE_UNSPECIFIED, errNoEngine
}

func nativeMediaFromFileContent(cffi.MediaTypeEnum, string, string, *string) (uint64, cffi.BamlHandleType, error) {
	return 0, cffi.BamlHandleType_HANDLE_UNSPECIFIED, errNoEngine
}

func nativeMediaAccess(mediaAccessor, uint64, cffi.BamlHandleType) (*string, error) {
	return nil, errNoEngine
}
