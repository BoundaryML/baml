package sdk_test

// Only a `rust class` crosses as a handle; every other class crosses by its
// fields, underscore fields included (../baml_src/handles_rule.baml): a
// Duration or an Instant built in Go, a user class with an underscore field,
// an http.Response whose plain fields Go reads and whose body (a rust class)
// stays a handle that BAML reads.

import (
	"context"
	"fmt"
	"math/big"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"
	"time"

	baml_sdk "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func TestASleepTakesADurationBuiltInGo(t *testing.T) {
	ctx := context.Background()
	d := baml.TimeDuration{Nanoseconds: big.NewInt(20 * int64(time.Millisecond))}
	start := time.Now()
	ms, err := baml_sdk.SleepFor(ctx, d)
	if err != nil || ms.Int64() != 20 {
		t.Fatalf("SleepFor 20ms = %v, %v", ms, err)
	}
	if took := time.Since(start); took < 20*time.Millisecond {
		t.Fatalf("SleepFor 20ms returned after %v", took)
	}
}

func TestASleepTakesADurationFromTheStandardLibrary(t *testing.T) {
	ctx := context.Background()
	d, err := baml_sdk.DurationFromMs(ctx, 30)
	if err != nil || d.Nanoseconds.Int64() != 30*int64(time.Millisecond) {
		t.Fatalf("DurationFromMs 30 = %v, %v", d, err)
	}
	start := time.Now()
	if ms, err := baml_sdk.SleepFor(ctx, d); err != nil || ms.Int64() != 30 {
		t.Fatalf("SleepFor 30ms = %v, %v", ms, err)
	}
	if took := time.Since(start); took < 30*time.Millisecond {
		t.Fatalf("SleepFor 30ms returned after %v", took)
	}
	back, err := baml_sdk.DurationEcho(ctx, d)
	if err != nil || back.Nanoseconds.Cmp(d.Nanoseconds) != 0 {
		t.Fatalf("DurationEcho = %v, %v", back, err)
	}
}

func TestATimeValueRoundTrips(t *testing.T) {
	ctx := context.Background()
	const ms = 1_700_000_000_123
	at, err := baml_sdk.InstantFromMs(ctx, ms)
	if err != nil || at.Nanoseconds.Cmp(new(big.Int).Mul(big.NewInt(ms), big.NewInt(1_000_000))) != 0 {
		t.Fatalf("InstantFromMs = %v, %v", at, err)
	}
	back, err := baml_sdk.InstantEcho(ctx, at)
	if err != nil || back.Nanoseconds.Cmp(at.Nanoseconds) != 0 {
		t.Fatalf("InstantEcho = %v, %v", back, err)
	}
	built := baml.TimeInstant{Nanoseconds: big.NewInt(5_000_000)}
	if got, err := baml_sdk.InstantMs(ctx, built); err != nil || got.Int64() != 5 {
		t.Fatalf("InstantMs of an Instant built in Go = %v, %v", got, err)
	}
}

func TestAnHttpResponseHasPlainFieldsAndABodyHandle(t *testing.T) {
	ctx := context.Background()
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Handles-Rule", "fields")
		w.WriteHeader(http.StatusAccepted)
		fmt.Fprint(w, "hello from Go")
	}))
	defer server.Close()
	response, err := baml_sdk.HttpGet(ctx, server.URL+"/rule")
	if err != nil {
		t.Fatal(err)
	}
	if response.StatusCode != http.StatusAccepted || !strings.HasSuffix(response.Url, "/rule") {
		t.Fatalf("response fields = %d %q", response.StatusCode, response.Url)
	}
	found := false
	for name, value := range response.Headers {
		if strings.EqualFold(name, "X-Handles-Rule") && value == "fields" {
			found = true
		}
	}
	if !found {
		t.Fatalf("headers = %v", response.Headers)
	}
	if text, err := baml_sdk.ResponseText(ctx, response); err != nil || text != "hello from Go" {
		t.Fatalf("response.text() = %q, %v", text, err)
	}
}

func TestAClassWithAnUnderscoreFieldCrossesByItsFields(t *testing.T) {
	ctx := context.Background()
	secret := baml_sdk.Secret{Name: "door", Token: "s3cr3t"}
	if token, err := baml_sdk.SecretToken(ctx, secret); err != nil || token != "s3cr3t" {
		t.Fatalf("SecretToken = %q, %v", token, err)
	}
	if back, err := baml_sdk.SecretEcho(ctx, secret); err != nil || back != secret {
		t.Fatalf("SecretEcho = %#v, %v", back, err)
	}
	if made, err := baml_sdk.SecretMake(ctx, "gate", "t0k"); err != nil || made != (baml_sdk.Secret{Name: "gate", Token: "t0k"}) {
		t.Fatalf("SecretMake = %#v, %v", made, err)
	}
}
