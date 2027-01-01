package sdk_test

import (
	"bytes"
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml_go"
)

func Test_return_int(t *testing.T) {
	got, err := baml_sdk.PrimitivesReturnInt(context.Background())
	if err != nil || got != 42 {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_return_float(t *testing.T) {
	got, err := baml_sdk.PrimitivesReturnFloat(context.Background())
	if err != nil || got != 3.14 {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_return_string(t *testing.T) {
	got, err := baml_sdk.PrimitivesReturnString(context.Background())
	if err != nil || got != "hello" {
		t.Fatalf("got %q, %v", got, err)
	}
}

func Test_return_bool(t *testing.T) {
	got, err := baml_sdk.PrimitivesReturnBool(context.Background())
	if err != nil || !got {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_return_null(t *testing.T) {
	if err := baml_sdk.PrimitivesReturnNull(context.Background()); err != nil {
		t.Fatal(err)
	}
}

func Test_round_trip_int(t *testing.T) {
	got, err := baml_sdk.PrimitivesRoundTripInt(context.Background(), 7)
	if err != nil || got != 7 {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_round_trip_float(t *testing.T) {
	got, err := baml_sdk.PrimitivesRoundTripFloat(context.Background(), 2.5)
	if err != nil || got != 2.5 {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_round_trip_float_accepts_int_constant(t *testing.T) {
	got, err := baml_sdk.PrimitivesRoundTripFloat(context.Background(), 7)
	if err != nil || got != float64(7) {
		t.Fatalf("got %T(%v), %v", got, got, err)
	}
}

func Test_round_trip_string(t *testing.T) {
	got, err := baml_sdk.PrimitivesRoundTripString(context.Background(), "hi")
	if err != nil || got != "hi" {
		t.Fatalf("got %q, %v", got, err)
	}
}

func Test_round_trip_bool(t *testing.T) {
	got, err := baml_sdk.PrimitivesRoundTripBool(context.Background(), false)
	if err != nil || got {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_round_trip_null(t *testing.T) {
	if err := baml_sdk.PrimitivesRoundTripNull(context.Background(), baml_go.Null{}); err != nil {
		t.Fatal(err)
	}
}

func Test_round_trip_uint8_array(t *testing.T) {
	want := []byte{0, 1, 2}
	got, err := baml_sdk.PrimitivesRoundTripUint8Array(context.Background(), want)
	if err != nil || !bytes.Equal(got, want) {
		t.Fatalf("got %v, %v", got, err)
	}
}

func Test_round_trip_primitives(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewPrimitivesPrimitives(ctx, 1, 1.5, "s", true, baml_go.Null{}, []byte("ab"))
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.PrimitivesRoundTripPrimitives(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v, want %#v", got, err, want)
	}
	if v, err := got.IntField(ctx); err != nil || v != 1 {
		t.Fatalf("IntField = %v, %v", v, err)
	}
	if v, err := got.FloatField(ctx); err != nil || v != 1.5 {
		t.Fatalf("FloatField = %v, %v", v, err)
	}
	if v, err := got.StringField(ctx); err != nil || v != "s" {
		t.Fatalf("StringField = %q, %v", v, err)
	}
	if v, err := got.BoolField(ctx); err != nil || !v {
		t.Fatalf("BoolField = %v, %v", v, err)
	}
	if v, err := got.Uint8arrayField(ctx); err != nil || !bytes.Equal(v, []byte("ab")) {
		t.Fatalf("Uint8arrayField = %v, %v", v, err)
	}
}

func Test_round_trip_primitives_float_field_accepts_int_constant(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewPrimitivesPrimitives(ctx, 1, 2, "s", true, baml_go.Null{}, []byte("ab"))
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.PrimitivesRoundTripPrimitives(ctx, want)
	if err != nil {
		t.Fatal(err)
	}
	if v, err := got.FloatField(ctx); err != nil || v != float64(2) {
		t.Fatalf("got %T(%v), %v", v, v, err)
	}
}
