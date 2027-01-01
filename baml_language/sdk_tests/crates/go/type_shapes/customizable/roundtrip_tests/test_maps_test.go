package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_simple_map(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewMapRefFrom[string, int64](ctx, map[string]int64{"a": 1, "b": 2})
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.MapsRoundTripSimpleMap(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if v, ok, err := got.Get(ctx, "a"); err != nil || !ok || v != 1 {
		t.Fatalf("a = %v, %v, %v", v, ok, err)
	}
	if v, ok, err := got.Get(ctx, "b"); err != nil || !ok || v != 2 {
		t.Fatalf("b = %v, %v, %v", v, ok, err)
	}
}

func Test_round_trip_list_valued_map(t *testing.T) {
	ctx := context.Background()
	list, err := baml_sdk.NewListRef[int64](ctx, 1, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer list.Close()
	want, err := baml_sdk.NewMapRef[string, *baml_sdk.ListRef[int64]](
		ctx,
		baml_sdk.MapEntry[string, *baml_sdk.ListRef[int64]]{Key: "k", Value: list},
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.MapsRoundTripListValuedMap(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	gotList, ok, err := got.Get(ctx, "k")
	if err != nil || !ok || gotList != list {
		t.Fatalf("k = %#v, %v, %v", gotList, ok, err)
	}
	sl, err := gotList.Slice(ctx, 0, 2)
	if err != nil || !reflect.DeepEqual(sl, []int64{1, 2}) {
		t.Fatalf("slice = %#v, %v", sl, err)
	}
}

func Test_round_trip_map_sentiment(t *testing.T) {
	got, err := baml_sdk.MapsRoundTripSentiment(context.Background(), baml_sdk.MapsSentimentPositive)
	if err != nil || got != baml_sdk.MapsSentimentPositive {
		t.Fatalf("got %q, %v", got, err)
	}
}

func Test_round_trip_map_resume(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewMapsResume(ctx, "n")
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.MapsRoundTripResume(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if name, err := got.Name(ctx); err != nil || name != "n" {
		t.Fatalf("Name = %q, %v", name, err)
	}
}
