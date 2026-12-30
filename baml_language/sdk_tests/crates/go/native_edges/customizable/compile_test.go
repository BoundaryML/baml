package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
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
	_ func(context.Context, *baml_sdk.StringOrIntOrBool, ...baml_go.CallOption) (*baml_sdk.StringOrIntOrBool, error) = baml_sdk.Direct
	_                                                                                                                  = baml_sdk.RoundTripHolder
	_                                                                                                                  = baml_sdk.Ib
	_                                                                                                                  = baml_sdk.ThroughAlias
	_                                                                                                                  = baml_sdk.NestedList
	_                                                                                                                  = baml_sdk.DefTwo
	_                                                                                                                  = baml_sdk.WithDefTwoA
	_ func(context.Context, int64, ...baml_go.CallOption) ([]int64, error)                                             = baml_sdk.WithNew
	_                                                                                                                  = baml_sdk.GivesLists
	_ func(context.Context, *baml_sdk.IntOrBool, ...baml_go.CallOption) (*baml_sdk.IntOrBool, error)                   = baml_sdk.FlatRepeated
	_ func(context.Context, baml_sdk.IntOrBool, ...baml_go.CallOption) (baml_sdk.IntOrBool, error)                     = baml_sdk.FlatAliasRepeated
	_ func(context.Context, *baml_sdk.IntOrBool, ...baml_go.CallOption) (*baml_sdk.IntOrBool, error)                   = baml_sdk.FlatDeepNull
	_ func(context.Context, *int64, ...baml_go.CallOption) (*int64, error)                                             = baml_sdk.FlatNullableAlias
)

// SDK_PARITY_LINT(skip): a build check of the package the Go native back end generates, which no other SDK has
func Test_native_edges_generated_package_builds(t *testing.T) {}
