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
	d, err := baml.NewTimeDuration(ctx, big.NewInt(20*int64(time.Millisecond)))
	if err != nil {
		t.Fatal(err)
	}
	defer d.Close()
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
	if err != nil {
		t.Fatalf("DurationFromMs 30 = %v, %v", d, err)
	}
	defer d.Close()
	ns, err := d.Nanoseconds(ctx)
	if err != nil || ns.Int64() != 30*int64(time.Millisecond) {
		t.Fatalf("DurationFromMs 30 ns = %v, %v", ns, err)
	}
	start := time.Now()
	if ms, err := baml_sdk.SleepFor(ctx, d); err != nil || ms.Int64() != 30 {
		t.Fatalf("SleepFor 30ms = %v, %v", ms, err)
	}
	if took := time.Since(start); took < 30*time.Millisecond {
		t.Fatalf("SleepFor 30ms returned after %v", took)
	}
	back, err := baml_sdk.DurationEcho(ctx, d)
	if err != nil {
		t.Fatalf("DurationEcho = %v, %v", back, err)
	}
	backNs, err := back.Nanoseconds(ctx)
	if err != nil || backNs.Cmp(ns) != 0 {
		t.Fatalf("DurationEcho ns = %v, %v", backNs, err)
	}
}

func TestATimeValueRoundTrips(t *testing.T) {
	ctx := context.Background()
	const ms = 1_700_000_000_123
	at, err := baml_sdk.InstantFromMs(ctx, ms)
	if err != nil {
		t.Fatalf("InstantFromMs = %v, %v", at, err)
	}
	defer at.Close()
	atNs, err := at.Nanoseconds(ctx)
	if err != nil || atNs.Cmp(new(big.Int).Mul(big.NewInt(ms), big.NewInt(1_000_000))) != 0 {
		t.Fatalf("InstantFromMs ns = %v, %v", atNs, err)
	}
	back, err := baml_sdk.InstantEcho(ctx, at)
	if err != nil {
		t.Fatalf("InstantEcho = %v, %v", back, err)
	}
	backNs, err := back.Nanoseconds(ctx)
	if err != nil || backNs.Cmp(atNs) != 0 {
		t.Fatalf("InstantEcho ns = %v, %v", backNs, err)
	}
	built, err := baml.NewTimeInstant(ctx, big.NewInt(5_000_000))
	if err != nil {
		t.Fatal(err)
	}
	defer built.Close()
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
	defer response.Close()
	statusCode, err := response.StatusCode(ctx)
	if err != nil {
		t.Fatal(err)
	}
	respURL, err := response.Url(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if statusCode != http.StatusAccepted || !strings.HasSuffix(respURL, "/rule") {
		t.Fatalf("response fields = %d %q", statusCode, respURL)
	}
	hdrs, err := response.Headers(ctx)
	if err != nil {
		t.Fatal(err)
	}
	entries, err := hdrs.Entries(ctx)
	if err != nil {
		t.Fatal(err)
	}
	found := false
	for _, entry := range entries {
		if strings.EqualFold(entry.Key, "X-Handles-Rule") && entry.Value == "fields" {
			found = true
		}
	}
	if !found {
		t.Fatalf("headers = %v", entries)
	}
	if text, err := baml_sdk.ResponseText(ctx, response); err != nil || text != "hello from Go" {
		t.Fatalf("response.text() = %q, %v", text, err)
	}
}

func TestAClassWithAnUnderscoreFieldCrossesByItsFields(t *testing.T) {
	ctx := context.Background()
	secret, err := baml_sdk.NewSecret(ctx, "door", "s3cr3t")
	if err != nil {
		t.Fatal(err)
	}
	defer secret.Close()
	if token, err := baml_sdk.SecretToken(ctx, secret); err != nil || token != "s3cr3t" {
		t.Fatalf("SecretToken = %q, %v", token, err)
	}
	if back, err := baml_sdk.SecretEcho(ctx, secret); err != nil || !back.Equal(secret) {
		t.Fatalf("SecretEcho = %#v, %v", back, err)
	}
	made, err := baml_sdk.SecretMake(ctx, "gate", "t0k")
	if err != nil {
		t.Fatalf("SecretMake = %#v, %v", made, err)
	}
	defer made.Close()
	name, err := made.Name(ctx)
	token, err2 := made.Token(ctx)
	if err != nil || err2 != nil || name != "gate" || token != "t0k" {
		t.Fatalf("SecretMake fields = %q %q, %v %v", name, token, err, err2)
	}
}
