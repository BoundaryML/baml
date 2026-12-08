package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// A function whose return type is a projection through a pinned bound
// (pinned_projection.take_source<T extends Source<Item = string>>(source: T)
// -> T.Item). The symbol pool reads T.Item as string, so the SDK generates the
// function (it used to skip it as unknown) and it must work through the bridge.
// SDK_PARITY_LINT(skip): calls a function only Rust, Go and Python check by host call
func Test_pinned_projection_take_source_round_trips(t *testing.T) {
	got, err := baml_sdk.PinnedProjectionTakeSource(
		context.Background(),
		baml_sdk.PinnedProjectionTextSource{Text: "ok"},
	)
	if err != nil || got != "ok" {
		t.Fatalf("PinnedProjectionTakeSource() = %q, %v", got, err)
	}
}
