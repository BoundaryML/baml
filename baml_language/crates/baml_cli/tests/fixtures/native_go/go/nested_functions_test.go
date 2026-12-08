package sdk_test

// A function value inside a class (../baml_src/nested_functions.baml): the
// field holds a baml_go.ReturnedFunction, called with .Call. One BAML
// returned goes back as itself when the instance is sent back; one Go made
// crosses as a Go function (review/nested-functions.md).

import (
	"context"
	"reflect"
	"sync/atomic"
	"testing"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
	baml_go "github.com/boundaryml/baml-go"
)

func TestAFunctionFieldBamlReturned(t *testing.T) {
	ctx := context.Background()
	scaler, err := baml_sdk.MakeScaler(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	if got := scaler.Scale.Call(ctx, 4); got != 12 {
		t.Fatalf("scaler.Scale.Call(4) = %d", got)
	}
	// Sent back with its field: BAML calls the same function value.
	if got, err := baml_sdk.ApplyScaler(ctx, scaler, 5); err != nil || got != 15 {
		t.Fatalf("ApplyScaler(scaler, 5) = %d, %v", got, err)
	}
}

func TestAFunctionFieldGoMade(t *testing.T) {
	ctx := context.Background()
	scaler := baml_sdk.Scaler{
		Factor: 2,
		Scale: baml_go.NewReturnedFunction(baml_go.Function{}, func(_ context.Context, x int64, _ ...baml_go.CallOption) int64 {
			return x + 100
		}),
	}
	if got, err := baml_sdk.ApplyScaler(ctx, scaler, 1); err != nil || got != 101 {
		t.Fatalf("ApplyScaler(a Go scaler, 1) = %d, %v", got, err)
	}
}

func TestAnOptionalFunctionField(t *testing.T) {
	ctx := context.Background()
	hooks, err := baml_sdk.QuietHooks(ctx, "quiet")
	if err != nil || hooks.OnEvent != nil {
		t.Fatalf("QuietHooks = %#v, %v", hooks, err)
	}
	if got, err := baml_sdk.HooksName(ctx, hooks); err != nil || got != "quiet" {
		t.Fatalf("HooksName(null field) = %q, %v", got, err)
	}
	onEvent := baml_go.NewReturnedFunction(baml_go.Function{}, func(context.Context, string, ...baml_go.CallOption) {})
	loud := baml_sdk.Hooks{Name: "loud", OnEvent: &onEvent}
	if got, err := baml_sdk.HooksName(ctx, loud); err != nil || got != "loud" {
		t.Fatalf("HooksName(a Go field) = %q, %v", got, err)
	}
}

// A standard-library class with a function field: a csv reader made with
// Go's on_skip, driven from Go with Next (each call sends the reader back,
// its _on_skip field with it).
func TestACsvReaderWithAGoOnSkip(t *testing.T) {
	ctx := context.Background()
	var skipped atomic.Int64
	reader, err := baml_sdk.CsvReaderWith(ctx, "a,b\n1,2\n3\n4,5\n", func(_ context.Context, e baml.CsvError_9baf91a6) {
		skipped.Add(1)
	})
	if err != nil {
		t.Fatal(err)
	}
	if reader.OnSkip == nil {
		t.Fatal("the reader's on_skip field came back null")
	}
	var rows [][]string
	for {
		next, err := reader.Next(ctx)
		if err != nil {
			t.Fatal(err)
		}
		record, ok := next.AsRecord()
		if !ok {
			break
		}
		fields, err := baml_sdk.RecordFields(ctx, record)
		if err != nil {
			t.Fatal(err)
		}
		rows = append(rows, fields)
	}
	if want := [][]string{{"1", "2"}, {"4", "5"}}; !reflect.DeepEqual(rows, want) {
		t.Fatalf("rows = %v, want %v", rows, want)
	}
	if skipped.Load() != 1 {
		t.Fatalf("on_skip ran %d times, want 1", skipped.Load())
	}
}
