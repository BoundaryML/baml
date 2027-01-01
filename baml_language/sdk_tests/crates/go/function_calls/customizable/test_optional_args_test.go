package sdk_test

import (
	"context"
	"reflect"
	"testing"

	"baml.local/sdk/baml_sdk"
)

// Direct synchronous port of Python test_optional_args.py.
func Test_optional_args_runtime_matrix(t *testing.T) {
	ctx := context.Background()
	assertValues := func(label string, got *baml_sdk.ListRef[*int64], err error, want []*int64) {
		t.Helper()
		if err != nil {
			t.Fatalf("%s: %v", label, err)
		}
		defer got.Close()
		sl, err := got.Slice(ctx, 0, len(want))
		if err != nil {
			t.Fatalf("%s slice: %v", label, err)
		}
		if !reflect.DeepEqual(sl, want) {
			t.Fatalf("%s = %#v, want %#v", label, sl, want)
		}
	}
	pointer := func(value int64) *int64 { return &value }
	cases := []struct {
		name    string
		options []baml_sdk.OptionalArgsProbeOption
		want    []*int64
	}{
		{"omitted", nil, []*int64{pointer(1), pointer(5), pointer(99)}},
		{"explicit Go unset options", []baml_sdk.OptionalArgsProbeOption{nil, nil}, []*int64{pointer(1), pointer(5), pointer(99)}},
		{"opt1 explicit null", []baml_sdk.OptionalArgsProbeOption{baml_sdk.WithOptionalArgsProbeOpt1(nil)}, []*int64{pointer(1), nil, pointer(99)}},
		{"opt1 supplied", []baml_sdk.OptionalArgsProbeOption{baml_sdk.WithOptionalArgsProbeOpt1(pointer(8))}, []*int64{pointer(1), pointer(8), pointer(99)}},
		{"opt2 explicit null", []baml_sdk.OptionalArgsProbeOption{baml_sdk.WithOptionalArgsProbeOpt2(nil)}, []*int64{pointer(1), pointer(5), nil}},
		{"opt2 supplied", []baml_sdk.OptionalArgsProbeOption{baml_sdk.WithOptionalArgsProbeOpt2(pointer(9))}, []*int64{pointer(1), pointer(5), pointer(9)}},
		{"both explicit null", []baml_sdk.OptionalArgsProbeOption{baml_sdk.WithOptionalArgsProbeOpt1(nil), baml_sdk.WithOptionalArgsProbeOpt2(nil)}, []*int64{pointer(1), nil, nil}},
		{"both supplied", []baml_sdk.OptionalArgsProbeOption{baml_sdk.WithOptionalArgsProbeOpt1(pointer(8)), baml_sdk.WithOptionalArgsProbeOpt2(pointer(9))}, []*int64{pointer(1), pointer(8), pointer(9)}},
	}
	for _, test := range cases {
		t.Run(test.name, func(t *testing.T) {
			got, err := baml_sdk.OptionalArgsProbe(ctx, 1, test.options...)
			assertValues(test.name, got, err, test.want)
		})
	}
}

func Test_unset_and_none_differ_in_one_call(t *testing.T) {
	ctx := context.Background()
	pointer := func(value int64) *int64 { return &value }
	got, err := baml_sdk.OptionalArgsProbe(ctx, 1, nil, baml_sdk.WithOptionalArgsProbeOpt2(nil))
	if err != nil {
		t.Fatal(err)
	}
	defer got.Close()
	sl, err := got.Slice(ctx, 0, 3)
	want := []*int64{pointer(1), pointer(5), nil}
	if err != nil || !reflect.DeepEqual(sl, want) {
		t.Fatalf("unset/null = %#v, %v", sl, err)
	}
	got2, err := baml_sdk.OptionalArgsProbe(ctx, 1, baml_sdk.WithOptionalArgsProbeOpt1(nil), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer got2.Close()
	sl2, err := got2.Slice(ctx, 0, 3)
	want = []*int64{pointer(1), nil, pointer(99)}
	if err != nil || !reflect.DeepEqual(sl2, want) {
		t.Fatalf("null/unset = %#v, %v", sl2, err)
	}
}
