package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_make_foo(t *testing.T) {
	ctx := context.Background()
	got, err := baml_sdk.MakeFoo(ctx, 3)
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	if v, err := got.V(ctx); err != nil || v != 3 {
		t.Fatalf("got %v, %v", v, err)
	}
}

func Test_round_trip_foo(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewFoo(ctx, 10)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.RoundTripFoo(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_thing_from_ab(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewABThing(ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ABRoundTripThingFromAb(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_root_foo_from_ab(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewFoo(ctx, 2)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ABRoundTripRootFooFromAb(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_deep_thing_from_a(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewABThing(ctx, 4)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.ARoundTripDeepThingFromA(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_deep_thing_from_lorem(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewABThing(ctx, 5)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.LoremRoundTripDeepThingFromLorem(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_lorem_resume(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewLoremResume(ctx, "ada", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.LoremRoundTripResume(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_root_foo_from_lorem(t *testing.T) {
	ctx := context.Background()
	want, err := baml_sdk.NewFoo(ctx, 6)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.LoremRoundTripRootFoo(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
}

func Test_round_trip_lorem_resume_from_ipsum(t *testing.T) {
	ctx := context.Background()
	email := "g@x.com"
	want, err := baml_sdk.NewLoremResume(ctx, "grace", &email)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()
	got, err := baml_sdk.IpsumRoundTripLoremResumeFromIpsum(ctx, want)
	if err != nil || got != want {
		t.Fatalf("got %#v, %v", got, err)
	}
	if gotEmail, err := got.Email(ctx); err != nil || gotEmail == nil || *gotEmail != email {
		t.Fatalf("email = %#v, %v", gotEmail, err)
	}
}

// Only the `Resume` arm is exercised: a Go host cannot create the opaque
// handle behind `baml.http.Response`; engine-minted handle coverage lives in
// test_rust_type_test.go.
func Test_round_trip_resume_or_http_response(t *testing.T) {
	ctx := context.Background()
	email := "a@x.com"
	resume, err := baml_sdk.NewLoremResume(ctx, "lovelace", &email)
	if err != nil {
		t.Fatal(err)
	}
	defer resume.Close()
	want := baml_sdk.NewResponseOrResumeFromResume(resume)
	got, err := baml_sdk.LoremRoundTripResumeOrHttpResponse(ctx, want)
	if err != nil {
		t.Fatal(err)
	}
	gotResume, ok := got.(*baml_sdk.LoremResume)
	if !ok || gotResume != resume {
		t.Fatalf("HTTP response union's resume arm = %#v, ok %v, want %#v", gotResume, ok, resume)
	}
}
