package sdk_test

import (
	"context"
	"fmt"
	"sync"
	"testing"

	b "baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
)

func Test_opaque_rust_type_round_trips_and_remains_reusable(t *testing.T) {
	ctx := context.Background()
	response, err := b.GoCodegenRustTypeEdgesMakeOpaqueResponse(ctx, "owned by BAML")
	if err != nil {
		t.Fatal(err)
	}
	defer response.Close()
	statusCode, err := response.StatusCode(ctx)
	if err != nil {
		t.Fatal(err)
	}
	headers, err := response.Headers(ctx)
	if err != nil {
		t.Fatal(err)
	}
	hdrVal, hdrOk, err := headers.Get(ctx, "x-baml-go")
	if err != nil || !hdrOk || statusCode != 207 || hdrVal != "opaque" {
		t.Fatalf("unexpected response metadata: status=%d hdr=%q ok=%v err=%v", statusCode, hdrVal, hdrOk, err)
	}

	for iteration := 0; iteration < 3; iteration++ {
		response, err = b.GoCodegenRustTypeEdgesRoundTripOpaqueResponse(ctx, response)
		if err != nil {
			t.Fatal(err)
		}
	}

	const workers = 12
	var group sync.WaitGroup
	errs := make(chan error, workers)
	for worker := 0; worker < workers; worker++ {
		group.Add(1)
		go func() {
			defer group.Done()
			roundTripped, err := b.GoCodegenRustTypeEdgesRoundTripOpaqueResponse(ctx, response)
			if err != nil {
				errs <- err
				return
			}
			sc, err := roundTripped.StatusCode(ctx)
			if err != nil {
				errs <- err
				return
			}
			hdrs, err := roundTripped.Headers(ctx)
			if err != nil {
				errs <- err
				return
			}
			hv, ok, err := hdrs.Get(ctx, "x-baml-go")
			if err != nil || !ok || sc != 207 || hv != "opaque" {
				errs <- fmt.Errorf("unexpected concurrent metadata: status=%d hdr=%q ok=%v err=%v", sc, hv, ok, err)
			}
		}()
	}
	group.Wait()
	close(errs)
	for err := range errs {
		t.Error(err)
	}

	text, err := b.GoCodegenRustTypeEdgesReadOpaqueResponse(ctx, response)
	if err != nil {
		t.Fatal(err)
	}
	if text != "owned by BAML" {
		t.Fatalf("unexpected body %q", text)
	}
}

func Test_opaque_rust_type_nested_containers_classes_and_null(t *testing.T) {
	ctx := context.Background()
	first, err := b.GoCodegenRustTypeEdgesMakeOpaqueResponse(ctx, "first")
	if err != nil {
		t.Fatal(err)
	}
	defer first.Close()
	second, err := b.GoCodegenRustTypeEdgesMakeOpaqueResponse(ctx, "second")
	if err != nil {
		t.Fatal(err)
	}
	defer second.Close()
	third, err := b.GoCodegenRustTypeEdgesMakeOpaqueResponse(ctx, "third")
	if err != nil {
		t.Fatal(err)
	}
	defer third.Close()
	fourth, err := b.GoCodegenRustTypeEdgesMakeOpaqueResponse(ctx, "fourth")
	if err != nil {
		t.Fatal(err)
	}
	defer fourth.Close()

	inResponses, err := b.NewListRef[*baml.HttpResponse](ctx, first, third)
	if err != nil {
		t.Fatal(err)
	}
	defer inResponses.Close()
	responses, err := b.GoCodegenRustTypeEdgesRoundTripOpaqueResponses(ctx, inResponses)
	if err != nil {
		t.Fatal(err)
	}
	inMap, err := b.NewMapRefFrom[string, *baml.HttpResponse](ctx, map[string]*baml.HttpResponse{"fourth": fourth})
	if err != nil {
		t.Fatal(err)
	}
	defer inMap.Close()
	responseMap, err := b.GoCodegenRustTypeEdgesRoundTripOpaqueResponseMap(ctx, inMap)
	if err != nil {
		t.Fatal(err)
	}
	none, err := b.GoCodegenRustTypeEdgesRoundTripOptionalOpaqueResponse(ctx, nil)
	if err != nil || none != nil {
		t.Fatalf("optional null did not round-trip: value=%#v err=%v", none, err)
	}

	envelope, err := b.NewGoCodegenRustTypeEdgesResponseEnvelope(ctx, first, second, responses, responseMap)
	if err != nil {
		t.Fatal(err)
	}
	defer envelope.Close()
	decoded, err := b.GoCodegenRustTypeEdgesRoundTripResponseEnvelope(ctx, envelope)
	if err != nil {
		t.Fatal(err)
	}
	respField, err := decoded.Response(ctx)
	if err != nil {
		t.Fatal(err)
	}
	optField, err := decoded.OptionalResponse(ctx)
	if err != nil {
		t.Fatal(err)
	}
	listField, err := decoded.Responses(ctx)
	if err != nil {
		t.Fatal(err)
	}
	listElem, err := listField.Get(ctx, 1)
	if err != nil {
		t.Fatal(err)
	}
	mapField, err := decoded.ResponsesByName(ctx)
	if err != nil {
		t.Fatal(err)
	}
	mapElem, ok, err := mapField.Get(ctx, "fourth")
	if err != nil || !ok {
		t.Fatalf("map fourth: ok=%v err=%v", ok, err)
	}
	for name, item := range map[string]struct {
		response *baml.HttpResponse
		expected string
	}{
		"response": {respField, "first"},
		"optional": {optField, "second"},
		"list":     {listElem, "third"},
		"map":      {mapElem, "fourth"},
	} {
		text, err := b.GoCodegenRustTypeEdgesReadOpaqueResponse(ctx, item.response)
		if err != nil {
			t.Fatalf("%s: %v", name, err)
		}
		if text != item.expected {
			t.Fatalf("%s: got body %q, want %q", name, text, item.expected)
		}
	}
}

func Test_opaque_rust_type_default_and_host_callback_positions(t *testing.T) {
	ctx := context.Background()
	defaulted, err := b.GoCodegenRustTypeEdgesDefaultedOpaqueResponse(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer defaulted.Close()
	text, err := b.GoCodegenRustTypeEdgesReadOpaqueResponse(ctx, defaulted)
	if err != nil || text != "default body" {
		t.Fatalf("defaulted response: body=%q err=%v", text, err)
	}

	original, err := b.GoCodegenRustTypeEdgesMakeOpaqueResponse(ctx, "callback body")
	if err != nil {
		t.Fatal(err)
	}
	defer original.Close()
	called := 0
	returned, err := b.GoCodegenRustTypeEdgesInvokeOpaqueResponseCallback(
		ctx,
		func(_ context.Context, response *baml.HttpResponse) *baml.HttpResponse {
			called++
			return response
		},
		original,
	)
	if err != nil {
		t.Fatal(err)
	}
	if called != 1 {
		t.Fatalf("callback called %d times, want 1", called)
	}
	if _, err := b.GoCodegenRustTypeEdgesRoundTripOpaqueResponse(ctx, original); err != nil {
		t.Fatalf("original after callback: %v", err)
	}
	text, err = b.GoCodegenRustTypeEdgesReadOpaqueResponse(ctx, returned)
	if err != nil || text != "callback body" {
		t.Fatalf("callback response: body=%q err=%v", text, err)
	}
}
