package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/native_sdk"
	baml_go "github.com/boundaryml/baml-go"
)

// The native package of this fixture must build: a union holding an
// optional union (also through an alias and as a class field), a doc
// comment that mentions `big.`, and two defaulted parameters (#5857 review).
var (
	_ func(context.Context, *native_sdk.StringOrIntOrBool, ...baml_go.CallOption) (*native_sdk.StringOrIntOrBool, error) = native_sdk.Direct
	_                                                                                                                    = native_sdk.RoundTripHolder
	_                                                                                                                    = native_sdk.Ib
	_                                                                                                                    = native_sdk.ThroughAlias
	_                                                                                                                    = native_sdk.NestedList
	_                                                                                                                    = native_sdk.DefTwo
	_                                                                                                                    = native_sdk.WithDefTwoA
)

func TestNativeEdgesCompile(t *testing.T) {}
