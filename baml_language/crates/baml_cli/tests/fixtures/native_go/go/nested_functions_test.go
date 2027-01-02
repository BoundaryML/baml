package sdk_test

// A function value inside a class (../baml_src/nested_functions.baml): the
// field holds a Go function; one BAML returned goes back as itself when the
// instance is sent back; one Go made crosses as a Go function.

import (
	"context"
	"reflect"
	"sync/atomic"
	"testing"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func TestAFunctionFieldBamlReturned(t *testing.T) {
	ctx := context.Background()
	scaler, err := baml_sdk.MakeScaler(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer scaler.Close()
	scaleFn, err := scaler.Scale(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if got, err := scaleFn(ctx, 4); err != nil || got != 12 {
		t.Fatalf("scaler.Scale(4) = %d, %v", got, err)
	}
	// Sent back with its field: BAML calls the same function value.
	if got, err := baml_sdk.ApplyScaler(ctx, scaler, 5); err != nil || got != 15 {
		t.Fatalf("ApplyScaler(scaler, 5) = %d, %v", got, err)
	}
}

func TestAFunctionFieldGoMade(t *testing.T) {
	ctx := context.Background()
	scaler, err := baml_sdk.NewScaler(ctx, 2, func(_ context.Context, x int64) int64 {
		return x + 100
	})
	if err != nil {
		t.Fatal(err)
	}
	defer scaler.Close()
	if got, err := baml_sdk.ApplyScaler(ctx, scaler, 1); err != nil || got != 101 {
		t.Fatalf("ApplyScaler(a Go scaler, 1) = %d, %v", got, err)
	}
}

func TestAnOptionalFunctionField(t *testing.T) {
	ctx := context.Background()
	hooks, err := baml_sdk.QuietHooks(ctx, "quiet")
	if err != nil {
		t.Fatalf("QuietHooks = %#v, %v", hooks, err)
	}
	defer hooks.Close()
	if onEvent, err := hooks.OnEvent(ctx); err != nil || onEvent != nil {
		t.Fatalf("QuietHooks.OnEvent = nil? %v, err=%v", onEvent == nil, err)
	}
	if got, err := baml_sdk.HooksName(ctx, hooks); err != nil || got != "quiet" {
		t.Fatalf("HooksName(null field) = %q, %v", got, err)
	}
	loud, err := baml_sdk.NewHooks(ctx, "loud", func(context.Context, string) {})
	if err != nil {
		t.Fatal(err)
	}
	defer loud.Close()
	if got, err := baml_sdk.HooksName(ctx, loud); err != nil || got != "loud" {
		t.Fatalf("HooksName(a Go field) = %q, %v", got, err)
	}
}

// A standard-library class with a function field: a csv reader made with
// Go's on_skip, driven from Go with Next.
func TestACsvReaderWithAGoOnSkip(t *testing.T) {
	ctx := context.Background()
	var skipped atomic.Int64
	reader, err := baml_sdk.CsvReaderWith(ctx, "a,b\n1,2\n3\n4,5\n", func(_ context.Context, e *baml.CsvError) {
		skipped.Add(1)
	})
	if err != nil {
		t.Fatal(err)
	}
	defer reader.Close()
	if onSkip, err := reader.OnSkip(ctx); err != nil || onSkip == nil {
		t.Fatalf("the reader's on_skip field came back nil? %v, err=%v", onSkip == nil, err)
	}
	var rows [][]string
	for {
		next, err := reader.Next(ctx)
		if err != nil {
			t.Fatal(err)
		}
		rec, ok := next.(baml.DoneOrRecordRecord)
		if !ok {
			break
		}
		fieldsRef, err := baml_sdk.RecordFields(ctx, rec.Value)
		if err != nil {
			t.Fatal(err)
		}
		fields, err := fieldsRef.Slice(ctx, 0, 10)
		fieldsRef.Close()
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
