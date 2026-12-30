package baml_go

import (
	"errors"
	"time"
)

// InvocationControls is lowered only by the generated SDK's typed facade.
// Input encoding remains deferred until a runtime-bound allocation exists.
type InvocationControls struct {
	Trace   Input
	Cancel  Input
	Timeout time.Duration
}

func WithInvocationOptions(value InvocationControls) CallOption {
	return func(options *callOptions) {
		if options.controlsSet {
			options.err = errors.New("more than one WithOptions in one BAML invocation")
			return
		}
		options.controlsSet = true
		options.controls = value
	}
}
