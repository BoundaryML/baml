package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_no_op(t *testing.T) {
	if err := baml_sdk.VoidNoOp(context.Background()); err != nil {
		t.Fatal(err)
	}
}
