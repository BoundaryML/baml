package sdk_test

// One BAML object is one reference on the host: a reference that crosses
// again is Equal to the one Go holds (the same load and the same handle id)
// and has the same ReferenceKey; every reference received gives its count back when
// Go lets it go, so the library's handle count ends at zero (zz_counts).

import (
	"context"
	"runtime"
	"testing"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func TestOneObjectIsOneReference(t *testing.T) {
	ctx := context.Background()
	token, err := baml_sdk.NewToken(ctx)
	if err != nil {
		t.Fatal(err)
	}
	same, err := baml_sdk.SameToken(ctx, token)
	if err != nil || !same.Equal(token) || same.ReferenceKey() != token.ReferenceKey() {
		t.Fatalf("same token = %#v, %v", same, err)
	}
	twice, err := baml_sdk.TokenTwice(ctx, token)
	if err != nil {
		t.Fatalf("token twice = %#v, %v", twice, err)
	}
	defer twice.Close()
	twiceElems, err := twice.Slice(ctx, 0, 10)
	if err != nil || len(twiceElems) != 2 || !twiceElems[0].Equal(token) || !twiceElems[1].Equal(token) {
		t.Fatalf("token twice = %#v, %v", twiceElems, err)
	}
	other, err := baml_sdk.NewToken(ctx)
	if err != nil || other.Equal(token) || other.ReferenceKey() == token.ReferenceKey() {
		t.Fatalf("two tokens compared equal: %v", err)
	}
	// References hash by the object: a map keyed by ReferenceKey finds it again.
	seen := map[any]baml.SpawnCancelToken{token.ReferenceKey(): token}
	if _, ok := seen[same.ReferenceKey()]; !ok {
		t.Fatal("a reference to the same object has another key")
	}
	// Firing it through one reference is seen through the other.
	if _, err := baml_sdk.FireToken(ctx, same); err != nil {
		t.Fatal(err)
	}
	if fired, err := baml_sdk.TokenFired(ctx, token); err != nil || !fired {
		t.Fatalf("fired through the other reference = %v, %v", fired, err)
	}
}

// The same object received many times: one count per reference, all given
// back.
func TestOneObjectReceivedManyTimes(t *testing.T) {
	ctx := context.Background()
	token, err := baml_sdk.NewToken(ctx)
	if err != nil {
		t.Fatal(err)
	}
	for i := 0; i < 2000; i++ {
		same, err := baml_sdk.SameToken(ctx, token)
		if err != nil || !same.Equal(token) {
			t.Fatalf("round %d: %#v, %v", i, same, err)
		}
	}
	runtime.GC()
	runtime.GC()
	if _, err := baml_sdk.TokenFired(ctx, token); err != nil {
		t.Fatalf("the reference Go kept stopped working: %v", err)
	}
}
