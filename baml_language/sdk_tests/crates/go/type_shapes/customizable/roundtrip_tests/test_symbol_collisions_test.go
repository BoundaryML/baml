package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func makeCollisionBars(t *testing.T) (*baml_sdk.SymbolCollisionsFooBar, *baml_sdk.SymbolCollisionsFizzFooBar, *baml_sdk.SymbolCollisionsFizzBuzzFooBar) {
	t.Helper()
	ctx := context.Background()
	a, err := baml_sdk.SymbolCollisionsFooMakeFooBar(ctx, "a", 1)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { a.Release() })
	b, err := baml_sdk.SymbolCollisionsFizzFooMakeFizzFooBar(ctx, "b", 2)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { b.Release() })
	c, err := baml_sdk.SymbolCollisionsFizzBuzzFooMakeFizzBuzzFooBar(ctx, "c", 3, false)
	if err != nil {
		t.Fatal(err)
	}
	t.Cleanup(func() { c.Release() })
	return a, b, c
}

func Test_round_trip_foo_bar(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.SymbolCollisionsFooMakeFooBar(ctx, "hi", 2)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	round, err := baml_sdk.SymbolCollisionsFooRoundTripFooBar(ctx, got)
	if err != nil || round != got {
		t.Fatalf("got %#v, %v", round, err)
	}
}

func Test_round_trip_fizz_foo_bar(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.SymbolCollisionsFizzFooMakeFizzFooBar(ctx, "t", 1.5)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	round, err := baml_sdk.SymbolCollisionsFizzFooRoundTripFizzFooBar(ctx, got)
	if err != nil || round != got {
		t.Fatalf("got %#v, %v", round, err)
	}
}

func Test_round_trip_fizz_buzz_foo_bar(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.SymbolCollisionsFizzBuzzFooMakeFizzBuzzFooBar(ctx, "f", 2.5, true)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	round, err := baml_sdk.SymbolCollisionsFizzBuzzFooRoundTripFizzBuzzFooBar(ctx, got)
	if err != nil || round != got {
		t.Fatalf("got %#v, %v", round, err)
	}
}

func Test_round_trip_ipsum(t *testing.T) {
	ctx := context.Background()
	a, b, c := makeCollisionBars(t)
	want, err := baml_sdk.SymbolCollisionsLoremMakeIpsum(ctx, a, b, c)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.SymbolCollisionsLoremRoundTripIpsum(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_deep(t *testing.T) {
	ctx := context.Background()
	a, b, c := makeCollisionBars(t)
	nested, err := baml_sdk.SymbolCollisionsLoremMakeIpsum(ctx, a, b, c)
	if err != nil {
		t.Fatal(err)
	}
	defer nested.Close()
	want, err := baml_sdk.SymbolCollisionsABCDMakeDeep(ctx, a, b, c, nested)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.SymbolCollisionsABCDRoundTripDeep(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}
