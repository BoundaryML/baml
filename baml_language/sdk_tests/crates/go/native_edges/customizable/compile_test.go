package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/native_sdk"
	baml_go "github.com/boundaryml/baml-go"
)

// The native package of this fixture must build: a union holding an
// optional union (also through an alias and as a class field), a doc
// comment that mentions `big.`, two defaulted parameters, a parameter named
// `new`, a returned union with two list members (#5857 reviews), and the
// flat-union cases of format 3: (int | bool)? | bool, A1 | bool with
// A1 = int | bool, ((bool | null) | int) | bool, and NA | null with
// NA = int?; and unions the library writes as one type (E0 | E0.A, also
// nullable and as a class field, E0.A | E0.B, E0[] | E0.A[]).
var (
	_ func(context.Context, *native_sdk.StringOrIntOrBool, ...baml_go.CallOption) (*native_sdk.StringOrIntOrBool, error) = native_sdk.Direct
	_                                                                                                                    = native_sdk.RoundTripHolder
	_                                                                                                                    = native_sdk.Ib
	_                                                                                                                    = native_sdk.ThroughAlias
	_                                                                                                                    = native_sdk.NestedList
	_                                                                                                                    = native_sdk.DefTwo
	_                                                                                                                    = native_sdk.WithDefTwoA
	_ func(context.Context, int64, ...baml_go.CallOption) ([]int64, error)                                               = native_sdk.WithNew
	_                                                                                                                    = native_sdk.GivesLists
	_ func(context.Context, *native_sdk.IntOrBool, ...baml_go.CallOption) (*native_sdk.IntOrBool, error)                 = native_sdk.FlatRepeated
	_ func(context.Context, native_sdk.IntOrBool, ...baml_go.CallOption) (native_sdk.IntOrBool, error)                   = native_sdk.FlatAliasRepeated
	_ func(context.Context, *native_sdk.IntOrBool, ...baml_go.CallOption) (*native_sdk.IntOrBool, error)                 = native_sdk.FlatDeepNull
	_ func(context.Context, *int64, ...baml_go.CallOption) (*int64, error)                                               = native_sdk.FlatNullableAlias
)

// SDK_PARITY_LINT(skip): a build check of the package the Go native back end generates, which no other SDK has
func Test_native_edges_generated_package_builds(t *testing.T) {}
