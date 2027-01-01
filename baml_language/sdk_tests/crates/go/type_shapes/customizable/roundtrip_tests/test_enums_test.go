package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_pick_sentiment(t *testing.T) {
	got, err := baml_sdk.EnumsPickSentiment(context.Background(), true)
	if err != nil || got != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("true = %q, %v", got, err)
	}
	got, err = baml_sdk.EnumsPickSentiment(context.Background(), false)
	if err != nil || got != baml_sdk.EnumsSentimentNegative {
		t.Fatalf("false = %q, %v", got, err)
	}
}

func Test_pick_positive(t *testing.T) {
	got, err := baml_sdk.EnumsPickPositive(context.Background())
	if err != nil || got != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("got %q, %v", got, err)
	}
}

func Test_round_trip_sentiment(t *testing.T) {
	got, err := baml_sdk.EnumsRoundTripSentiment(context.Background(), baml_sdk.EnumsSentimentNegative)
	if err != nil || got != baml_sdk.EnumsSentimentNegative {
		t.Fatalf("got %q, %v", got, err)
	}
}

func Test_round_trip_sentiment_positive(t *testing.T) {
	got, err := baml_sdk.EnumsRoundTripSentimentPositive(context.Background(), baml_sdk.EnumsSentimentPositive)
	if err != nil || got != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("got %q, %v", got, err)
	}
}

func Test_round_trip_enums(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewEnumsEnums(ctx, baml_sdk.EnumsSentimentPositive, baml_sdk.EnumsSentimentPositive)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.EnumsRoundTripEnums(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if bare, err := got.BareEnum(ctx); err != nil || bare != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("BareEnum = %q, %v", bare, err)
	}
	if variant, err := got.VariantAsType(ctx); err != nil || variant != baml_sdk.EnumsSentimentPositive {
		t.Fatalf("VariantAsType = %q, %v", variant, err)
	}
}
