package sdk_test

import (
	"context"
	"math/big"
	"strings"
	"testing"

	"baml.local/sdk/baml_sdk"
	"baml.local/sdk/baml_sdk/baml"
	baml_go "baml.local/sdk/baml_sdk/baml_go"
)

var (
	_ func(context.Context, *baml.TimeInstant, ...baml_go.CallOption) (*baml.TimeInstant, error)               = baml_sdk.GoTimeTestsRoundTripInstant
	_ func(context.Context, *baml.TimeDuration, ...baml_go.CallOption) (*baml.TimeDuration, error)             = baml_sdk.GoTimeTestsRoundTripDuration
	_ func(context.Context, *baml.TimePlainDate, ...baml_go.CallOption) (*baml.TimePlainDate, error)           = baml_sdk.GoTimeTestsRoundTripPlainDate
	_ func(context.Context, *baml.TimePlainTime, ...baml_go.CallOption) (*baml.TimePlainTime, error)           = baml_sdk.GoTimeTestsRoundTripPlainTime
	_ func(context.Context, *baml.TimePlainDateTime, ...baml_go.CallOption) (*baml.TimePlainDateTime, error)   = baml_sdk.GoTimeTestsRoundTripPlainDateTime
	_ func(context.Context, *baml.TimeTimeZoneOffset, ...baml_go.CallOption) (*baml.TimeTimeZoneOffset, error) = baml_sdk.GoTimeTestsRoundTripTimeZoneOffset
	_ func(context.Context, *baml.TimeZonedDateTime, ...baml_go.CallOption) (*baml.TimeZonedDateTime, error)   = baml_sdk.GoTimeTestsRoundTripZonedDateTime
	_ func(context.Context, *baml.TimeInstant, ...baml_go.CallOption) (*baml.TimeInstant, error)               = baml_sdk.GoTimeTestsRoundTripOptionalInstant
	_ func(context.Context, ...baml_sdk.GoTimeTestsDefaultDurationOption) (*baml.TimeDuration, error)          = baml_sdk.GoTimeTestsDefaultDuration
)

func mustBigInt(t *testing.T, value string) *big.Int {
	t.Helper()
	result, ok := new(big.Int).SetString(value, 10)
	if !ok {
		t.Fatalf("invalid test bigint %q", value)
	}
	return result
}

func bigIntEqual(left, right *big.Int) bool {
	if left == nil || right == nil {
		return left == nil && right == nil
	}
	return left.Cmp(right) == 0
}

func stringPointer(value string) *string  { return &value }
func timeInt64Pointer(value int64) *int64 { return &value }

func Test_baml_time_class_and_field_wire_names_are_exact(t *testing.T) {
	// Pin the Bridge3 handle constructors and field accessor methods for every
	// baml.time class.
	var (
		_ func(context.Context, *big.Int) (*baml.TimeInstant, error)                        = baml.NewTimeInstant
		_ func(context.Context, *big.Int) (*baml.TimeDuration, error)                       = baml.NewTimeDuration
		_ func(context.Context, int64) (*baml.TimePlainDate, error)                         = baml.NewTimePlainDate
		_ func(context.Context, int64) (*baml.TimePlainTime, error)                         = baml.NewTimePlainTime
		_ func(context.Context, *big.Int) (*baml.TimePlainDateTime, error)                  = baml.NewTimePlainDateTime
		_ func(context.Context, int64) (*baml.TimeTimeZoneOffset, error)                    = baml.NewTimeTimeZoneOffset
		_ func(context.Context, *big.Int, *int64, *string) (*baml.TimeZonedDateTime, error) = baml.NewTimeZonedDateTime

		_ func(*baml.TimeInstant, context.Context) (*big.Int, error)       = (*baml.TimeInstant).Nanoseconds
		_ func(*baml.TimeDuration, context.Context) (*big.Int, error)      = (*baml.TimeDuration).Nanoseconds
		_ func(*baml.TimePlainDate, context.Context) (int64, error)        = (*baml.TimePlainDate).Days
		_ func(*baml.TimePlainTime, context.Context) (int64, error)        = (*baml.TimePlainTime).Nanoseconds
		_ func(*baml.TimePlainDateTime, context.Context) (*big.Int, error) = (*baml.TimePlainDateTime).Nanoseconds
		_ func(*baml.TimeTimeZoneOffset, context.Context) (int64, error)   = (*baml.TimeTimeZoneOffset).Nanoseconds
		_ func(*baml.TimeZonedDateTime, context.Context) (*big.Int, error) = (*baml.TimeZonedDateTime).Nanoseconds
		_ func(*baml.TimeZonedDateTime, context.Context) (*int64, error)   = (*baml.TimeZonedDateTime).OffsetNs
		_ func(*baml.TimeZonedDateTime, context.Context) (*string, error)  = (*baml.TimeZonedDateTime).Iana
	)
}

func Test_baml_time_constructors_and_parsers_return_lossless_internal_values(t *testing.T) {
	ctx := context.Background()
	large := mustBigInt(t, "1234567890123456789012345678901234567890")

	instant, err := baml_sdk.GoTimeTestsInstantFromTimestampNanoseconds(ctx, large)
	if err != nil {
		t.Fatal(err)
	}
	defer instant.Close()
	if ns, err := instant.Nanoseconds(ctx); err != nil || !bigIntEqual(ns, large) {
		t.Fatalf("instant constructor = %v, %v", ns, err)
	}
	parsedInstant, err := baml_sdk.GoTimeTestsParseInstant(ctx, "1970-01-01T00:00:00.000000001Z")
	if err != nil {
		t.Fatal(err)
	}
	defer parsedInstant.Close()
	if ns, err := parsedInstant.Nanoseconds(ctx); err != nil || ns.Cmp(big.NewInt(1)) != 0 {
		t.Fatalf("parsed instant = %v, %v", ns, err)
	}

	duration, err := baml_sdk.GoTimeTestsDurationFromNanoseconds(ctx, new(big.Int).Neg(large))
	if err != nil {
		t.Fatal(err)
	}
	defer duration.Close()
	if ns, err := duration.Nanoseconds(ctx); err != nil || ns.Cmp(new(big.Int).Neg(large)) != 0 {
		t.Fatalf("duration constructor = %v, %v", ns, err)
	}

	date, err := baml_sdk.GoTimeTestsPlainDateFromComponents(ctx, 1970, 1, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer date.Close()
	if days, err := date.Days(ctx); err != nil || days != 0 {
		t.Fatalf("plain date constructor = %d, %v", days, err)
	}
	parsedDate, err := baml_sdk.GoTimeTestsParsePlainDate(ctx, "1969-12-31")
	if err != nil {
		t.Fatal(err)
	}
	defer parsedDate.Close()
	if days, err := parsedDate.Days(ctx); err != nil || days != -1 {
		t.Fatalf("parsed plain date = %d, %v", days, err)
	}

	plainTime, err := baml_sdk.GoTimeTestsPlainTimeFromComponents(ctx, 23, 59, 59, 999, 999, 999)
	if err != nil {
		t.Fatal(err)
	}
	defer plainTime.Close()
	if ns, err := plainTime.Nanoseconds(ctx); err != nil || ns != 86_399_999_999_999 {
		t.Fatalf("plain time constructor = %d, %v", ns, err)
	}
	parsedTime, err := baml_sdk.GoTimeTestsParsePlainTime(ctx, "00:00:00.000000001")
	if err != nil {
		t.Fatal(err)
	}
	defer parsedTime.Close()
	if ns, err := parsedTime.Nanoseconds(ctx); err != nil || ns != 1 {
		t.Fatalf("parsed plain time = %d, %v", ns, err)
	}

	plainDateTime, err := baml_sdk.GoTimeTestsPlainDateTimeFromComponents(ctx, 1970, 1, 1, 0, 0, 0, 0, 0, 1)
	if err != nil {
		t.Fatal(err)
	}
	defer plainDateTime.Close()
	if ns, err := plainDateTime.Nanoseconds(ctx); err != nil || ns.Cmp(big.NewInt(1)) != 0 {
		t.Fatalf("plain datetime constructor = %v, %v", ns, err)
	}
	parsedDateTime, err := baml_sdk.GoTimeTestsParsePlainDateTime(ctx, "1969-12-31T23:59:59.999999999")
	if err != nil {
		t.Fatal(err)
	}
	defer parsedDateTime.Close()
	if ns, err := parsedDateTime.Nanoseconds(ctx); err != nil || ns.Cmp(big.NewInt(-1)) != 0 {
		t.Fatalf("parsed plain datetime = %v, %v", ns, err)
	}

	positiveOffset, err := baml_sdk.GoTimeTestsTimeZoneOffsetFromComponents(ctx, 5, 30)
	if err != nil {
		t.Fatal(err)
	}
	defer positiveOffset.Close()
	posOffsetNs, err := positiveOffset.Nanoseconds(ctx)
	if err != nil || posOffsetNs != 19_800_000_000_000 {
		t.Fatalf("positive offset = %d, %v", posOffsetNs, err)
	}
	negativeOffset, err := baml_sdk.GoTimeTestsTimeZoneOffsetFromComponents(ctx, -9, -30)
	if err != nil {
		t.Fatal(err)
	}
	defer negativeOffset.Close()
	if ns, err := negativeOffset.Nanoseconds(ctx); err != nil || ns != -34_200_000_000_000 {
		t.Fatalf("negative offset = %d, %v", ns, err)
	}

	epoch, err := baml.NewTimeInstant(ctx, big.NewInt(0))
	if err != nil {
		t.Fatal(err)
	}
	defer epoch.Close()
	fixed, err := baml_sdk.GoTimeTestsZonedDateTimeFromFixedOffset(ctx, epoch, positiveOffset)
	if err != nil {
		t.Fatal(err)
	}
	defer fixed.Close()
	if ns, _ := fixed.Nanoseconds(ctx); ns.Sign() != 0 {
		t.Fatalf("fixed ns = %v", ns)
	}
	if off, _ := fixed.OffsetNs(ctx); off == nil || *off != posOffsetNs {
		t.Fatalf("fixed offset = %#v", off)
	}
	if ianaVal, _ := fixed.Iana(ctx); ianaVal != nil {
		t.Fatalf("fixed iana = %#v", ianaVal)
	}

	iana, err := baml_sdk.GoTimeTestsZonedDateTimeFromIana(ctx, epoch, "America/Vancouver")
	if err != nil {
		t.Fatal(err)
	}
	defer iana.Close()
	if ianaVal, _ := iana.Iana(ctx); ianaVal == nil || *ianaVal != "America/Vancouver" {
		t.Fatalf("IANA zoned datetime = %#v", ianaVal)
	}
	parsedFixed, err := baml_sdk.GoTimeTestsParseZonedDateTime(ctx, "1970-01-01T01:00:00+01:00")
	if err != nil {
		t.Fatal(err)
	}
	defer parsedFixed.Close()
	if off, _ := parsedFixed.OffsetNs(ctx); off == nil || *off != 3_600_000_000_000 {
		t.Fatalf("parsed fixed offset = %#v", off)
	}
	parsedIANA, err := baml_sdk.GoTimeTestsParseZonedDateTime(ctx, "1970-01-01T00:00:00Z[UTC]")
	if err != nil {
		t.Fatal(err)
	}
	defer parsedIANA.Close()
	if ianaVal, _ := parsedIANA.Iana(ctx); ianaVal == nil || *ianaVal != "UTC" {
		t.Fatalf("parsed IANA = %#v", ianaVal)
	}
}

func Test_baml_time_go_constructed_values_round_trip_at_numeric_boundaries(t *testing.T) {
	ctx := context.Background()
	positive := mustBigInt(t, "99999999999999999999999999999999999999999999999999")
	negative := new(big.Int).Neg(positive)

	instant, err := baml.NewTimeInstant(ctx, positive)
	if err != nil {
		t.Fatal(err)
	}
	defer instant.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripInstant(ctx, instant); err != nil || got != instant {
		t.Fatalf("instant round trip = %#v, %v", got, err)
	}
	duration, err := baml.NewTimeDuration(ctx, negative)
	if err != nil {
		t.Fatal(err)
	}
	defer duration.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripDuration(ctx, duration); err != nil || got != duration {
		t.Fatalf("duration round trip = %#v, %v", got, err)
	}
	for _, days := range []int64{-4_611_686_018_427_387_905, -1, 0, 4_611_686_018_427_387_904} {
		d, err := baml.NewTimePlainDate(ctx, days)
		if err != nil {
			t.Fatal(err)
		}
		got, err := baml_sdk.GoTimeTestsRoundTripPlainDate(ctx, d)
		if err != nil || got != d {
			d.Release()
			t.Fatalf("plain date %d round trip = %#v, %v", days, got, err)
		}
		if gotDays, err := got.Days(ctx); err != nil || gotDays != days {
			d.Release()
			t.Fatalf("plain date %d Days = %d, %v", days, gotDays, err)
		}
		d.Release()
	}
	for _, nanoseconds := range []int64{0, 86_399_999_999_999} {
		pt, err := baml.NewTimePlainTime(ctx, nanoseconds)
		if err != nil {
			t.Fatal(err)
		}
		got, err := baml_sdk.GoTimeTestsRoundTripPlainTime(ctx, pt)
		if err != nil || got != pt {
			pt.Release()
			t.Fatalf("plain time %d round trip = %#v, %v", nanoseconds, got, err)
		}
		pt.Release()
	}
	plainDateTime, err := baml.NewTimePlainDateTime(ctx, negative)
	if err != nil {
		t.Fatal(err)
	}
	defer plainDateTime.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripPlainDateTime(ctx, plainDateTime); err != nil || got != plainDateTime {
		t.Fatalf("plain datetime round trip = %#v, %v", got, err)
	}
	for _, nanoseconds := range []int64{-86_400_000_000_000, 0, 86_400_000_000_000} {
		off, err := baml.NewTimeTimeZoneOffset(ctx, nanoseconds)
		if err != nil {
			t.Fatal(err)
		}
		got, err := baml_sdk.GoTimeTestsRoundTripTimeZoneOffset(ctx, off)
		if err != nil || got != off {
			off.Release()
			t.Fatalf("timezone offset %d round trip = %#v, %v", nanoseconds, got, err)
		}
		off.Release()
	}

	fixedOffset := int64(-86_400_000_000_000)
	fixed, err := baml.NewTimeZonedDateTime(ctx, positive, &fixedOffset, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer fixed.Close()
	if gotFixed, err := baml_sdk.GoTimeTestsRoundTripZonedDateTime(ctx, fixed); err != nil || gotFixed != fixed {
		t.Fatalf("fixed zoned datetime round trip = %#v, %v", gotFixed, err)
	}
	ianaName := "Etc/UTC"
	iana, err := baml.NewTimeZonedDateTime(ctx, negative, nil, &ianaName)
	if err != nil {
		t.Fatal(err)
	}
	defer iana.Close()
	if gotIANA, err := baml_sdk.GoTimeTestsRoundTripZonedDateTime(ctx, iana); err != nil || gotIANA != iana {
		t.Fatalf("IANA zoned datetime round trip = %#v, %v", gotIANA, err)
	}
}

func Test_baml_time_nested_containers_and_baml_field_inspection(t *testing.T) {
	ctx := context.Background()
	instNs := mustBigInt(t, "123456789012345678901")
	durNs := mustBigInt(t, "-987654321098765432109")
	instant, err := baml.NewTimeInstant(ctx, instNs)
	if err != nil {
		t.Fatal(err)
	}
	defer instant.Close()
	duration, err := baml.NewTimeDuration(ctx, durNs)
	if err != nil {
		t.Fatal(err)
	}
	defer duration.Close()
	date, err := baml.NewTimePlainDate(ctx, -1)
	if err != nil {
		t.Fatal(err)
	}
	defer date.Close()
	plainTime, err := baml.NewTimePlainTime(ctx, 86_399_999_999_999)
	if err != nil {
		t.Fatal(err)
	}
	defer plainTime.Close()
	plainDateTime, err := baml.NewTimePlainDateTime(ctx, big.NewInt(-1))
	if err != nil {
		t.Fatal(err)
	}
	defer plainDateTime.Close()
	offsetNs := int64(-28_800_000_000_000)
	offset, err := baml.NewTimeTimeZoneOffset(ctx, offsetNs)
	if err != nil {
		t.Fatal(err)
	}
	defer offset.Close()
	zoned, err := baml.NewTimeZonedDateTime(ctx, big.NewInt(42), timeInt64Pointer(offsetNs), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer zoned.Close()
	iana, err := baml.NewTimeZonedDateTime(ctx, big.NewInt(-42), nil, stringPointer("America/Vancouver"))
	if err != nil {
		t.Fatal(err)
	}
	defer iana.Close()

	zeroInstant, _ := baml.NewTimeInstant(ctx, big.NewInt(0))
	defer zeroInstant.Close()
	epochDate, _ := baml.NewTimePlainDate(ctx, 0)
	defer epochDate.Close()
	zeroPdt, _ := baml.NewTimePlainDateTime(ctx, big.NewInt(0))
	defer zeroPdt.Close()
	utcOff, _ := baml.NewTimeTimeZoneOffset(ctx, 0)
	defer utcOff.Close()

	instList, err := baml_sdk.NewListRef[*baml.TimeInstant](ctx, zeroInstant, instant)
	if err != nil {
		t.Fatal(err)
	}
	defer instList.Close()
	optDurList, err := baml_sdk.NewOptionalListRef[*baml.TimeDuration](ctx, nil, duration)
	if err != nil {
		t.Fatal(err)
	}
	defer optDurList.Close()
	dateMap, err := baml_sdk.NewMapRefFrom[string, *baml.TimePlainDate](ctx, map[string]*baml.TimePlainDate{"before_epoch": date, "epoch": epochDate})
	if err != nil {
		t.Fatal(err)
	}
	defer dateMap.Close()
	optPtMap, err := baml_sdk.NewOptionalMapRefFrom[string, *baml.TimePlainTime](ctx, map[string]*baml.TimePlainTime{"missing": nil, "last_ns": plainTime})
	if err != nil {
		t.Fatal(err)
	}
	defer optPtMap.Close()
	pdtList, err := baml_sdk.NewListRef[*baml.TimePlainDateTime](ctx, zeroPdt, plainDateTime)
	if err != nil {
		t.Fatal(err)
	}
	defer pdtList.Close()
	offMap, err := baml_sdk.NewMapRefFrom[string, *baml.TimeTimeZoneOffset](ctx, map[string]*baml.TimeTimeZoneOffset{"utc": utcOff, "west": offset})
	if err != nil {
		t.Fatal(err)
	}
	defer offMap.Close()
	optZdtList, err := baml_sdk.NewOptionalListRef[*baml.TimeZonedDateTime](ctx, zoned, nil, iana)
	if err != nil {
		t.Fatal(err)
	}
	defer optZdtList.Close()

	want, err := baml_sdk.NewGoTimeTestsTimeEnvelope(
		ctx, instant, duration, date, plainTime, plainDateTime, offset, zoned,
		instant, instList, optDurList, dateMap, optPtMap, pdtList, offMap, optZdtList,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()

	got, err := baml_sdk.GoTimeTestsRoundTripTimeEnvelope(ctx, want)
	if err != nil || got != want {
		t.Fatalf("time envelope round trip = %#v, %v", got, err)
	}
	fields, err := baml_sdk.GoTimeTestsInspectTimeEnvelope(ctx, want)
	if err != nil {
		t.Fatal(err)
	}
	defer fields.Close()
	if v, err := fields.InstantNs(ctx); err != nil || !bigIntEqual(v, instNs) {
		t.Fatalf("InstantNs = %v, %v", v, err)
	}
	if v, err := fields.DurationNs(ctx); err != nil || !bigIntEqual(v, durNs) {
		t.Fatalf("DurationNs = %v, %v", v, err)
	}
	if v, err := fields.PlainDateDays(ctx); err != nil || v != -1 {
		t.Fatalf("PlainDateDays = %d, %v", v, err)
	}
	if v, err := fields.ZonedDateTimeOffsetNs(ctx); err != nil || v == nil || *v != offsetNs {
		t.Fatalf("ZonedDateTimeOffsetNs = %#v, %v", v, err)
	}
	if v, err := fields.ZonedDateTimeIana(ctx); err != nil || v != nil {
		t.Fatalf("ZonedDateTimeIana = %#v, %v", v, err)
	}

	if err := want.SetZonedDateTime(ctx, iana); err != nil {
		t.Fatal(err)
	}
	fields2, err := baml_sdk.GoTimeTestsInspectTimeEnvelope(ctx, want)
	if err != nil {
		t.Fatal(err)
	}
	defer fields2.Close()
	if v, err := fields2.ZonedDateTimeOffsetNs(ctx); err != nil || v != nil {
		t.Fatalf("IANA ZonedDateTimeOffsetNs = %#v, %v", v, err)
	}
	if v, err := fields2.ZonedDateTimeIana(ctx); err != nil || v == nil || *v != "America/Vancouver" {
		t.Fatalf("IANA ZonedDateTimeIana = %#v, %v", v, err)
	}
}

func Test_baml_time_nullable_and_defaulted_positions(t *testing.T) {
	ctx := context.Background()
	if got, err := baml_sdk.GoTimeTestsRoundTripOptionalInstant(ctx, nil); err != nil || got != nil {
		t.Fatalf("nil optional instant = %#v, %v", got, err)
	}
	instant, err := baml.NewTimeInstant(ctx, big.NewInt(7))
	if err != nil {
		t.Fatal(err)
	}
	defer instant.Close()
	if gotInstant, err := baml_sdk.GoTimeTestsRoundTripOptionalInstant(ctx, instant); err != nil || gotInstant != instant {
		t.Fatalf("present optional instant = %#v, %v", gotInstant, err)
	}

	wantDefault := mustBigInt(t, "123456789012345678901234567890")
	gotDefault, err := baml_sdk.GoTimeTestsDefaultDuration(ctx)
	if err != nil {
		t.Fatal(err)
	}
	defer gotDefault.Close()
	if ns, err := gotDefault.Nanoseconds(ctx); err != nil || !bigIntEqual(ns, wantDefault) {
		t.Fatalf("default duration = %v, %v", ns, err)
	}
	override, err := baml.NewTimeDuration(ctx, big.NewInt(-9))
	if err != nil {
		t.Fatal(err)
	}
	defer override.Close()
	if gotOverride, err := baml_sdk.GoTimeTestsDefaultDuration(ctx, baml_sdk.WithGoTimeTestsDefaultDurationValue(override)); err != nil || gotOverride != override {
		t.Fatalf("overridden duration = %#v, %v", gotOverride, err)
	}

	if got, err := baml_sdk.GoTimeTestsDefaultZonedDateTime(ctx); err != nil || got != nil {
		t.Fatalf("default zoned datetime = %#v, %v", got, err)
	}
	zoned, err := baml.NewTimeZonedDateTime(ctx, big.NewInt(5), timeInt64Pointer(0), nil)
	if err != nil {
		t.Fatal(err)
	}
	defer zoned.Close()
	if gotZoned, err := baml_sdk.GoTimeTestsDefaultZonedDateTime(ctx, baml_sdk.WithGoTimeTestsDefaultZonedDateTimeValue(zoned)); err != nil || gotZoned != zoned {
		t.Fatalf("overridden zoned datetime = %#v, %v", gotZoned, err)
	}
}

func Test_baml_time_raw_class_transport_does_not_enforce_semantic_invariants(t *testing.T) {
	ctx := context.Background()

	invalidPlainTime, err := baml.NewTimePlainTime(ctx, -1)
	if err != nil {
		t.Fatal(err)
	}
	defer invalidPlainTime.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripPlainTime(ctx, invalidPlainTime); err != nil || got != invalidPlainTime {
		t.Fatalf("semantically invalid plain time transport = %#v, %v", got, err)
	}

	invalidOffset, err := baml.NewTimeTimeZoneOffset(ctx, 86_400_000_000_001)
	if err != nil {
		t.Fatal(err)
	}
	defer invalidOffset.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripTimeZoneOffset(ctx, invalidOffset); err != nil || got != invalidOffset {
		t.Fatalf("semantically invalid timezone offset transport = %#v, %v", got, err)
	}

	both, err := baml.NewTimeZonedDateTime(ctx, big.NewInt(1), timeInt64Pointer(0), stringPointer("UTC"))
	if err != nil {
		t.Fatal(err)
	}
	defer both.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripZonedDateTime(ctx, both); err != nil || got != both {
		t.Fatalf("zoned datetime with both zone fields transport = %#v, %v", got, err)
	}

	neither, err := baml.NewTimeZonedDateTime(ctx, big.NewInt(2), nil, nil)
	if err != nil {
		t.Fatal(err)
	}
	defer neither.Close()
	if got, err := baml_sdk.GoTimeTestsRoundTripZonedDateTime(ctx, neither); err != nil || got != neither {
		t.Fatalf("zoned datetime with neither zone field transport = %#v, %v", got, err)
	}
}

func Test_baml_time_malformed_values_fail_at_the_earliest_typed_boundary(t *testing.T) {
	ctx := context.Background()
	for name, call := range map[string]func() error{
		"instant nil bigint": func() error {
			_, err := baml.NewTimeInstant(ctx, nil)
			return err
		},
		"duration nil bigint": func() error {
			_, err := baml.NewTimeDuration(ctx, nil)
			return err
		},
		"plain datetime nil bigint": func() error {
			_, err := baml.NewTimePlainDateTime(ctx, nil)
			return err
		},
		"zoned datetime nil bigint": func() error {
			_, err := baml.NewTimeZonedDateTime(ctx, nil, timeInt64Pointer(0), nil)
			return err
		},
	} {
		t.Run(name, func(t *testing.T) {
			if err := call(); err == nil || (!strings.Contains(err.Error(), "uninitialized") && !strings.Contains(err.Error(), "outside the BAML integer range")) {
				t.Fatalf("malformed value error = %v", err)
			}
		})
	}

	for name, call := range map[string]func() error{
		"instant":        func() error { _, err := baml_sdk.GoTimeTestsParseInstant(ctx, "not-an-instant"); return err },
		"date":           func() error { _, err := baml_sdk.GoTimeTestsParsePlainDate(ctx, "2026-02-30"); return err },
		"time":           func() error { _, err := baml_sdk.GoTimeTestsParsePlainTime(ctx, "24:00:00"); return err },
		"plain datetime": func() error { _, err := baml_sdk.GoTimeTestsParsePlainDateTime(ctx, "missing-time"); return err },
		"zoned datetime": func() error { _, err := baml_sdk.GoTimeTestsParseZonedDateTime(ctx, "2026-01-01T00:00:00"); return err },
		"date components": func() error {
			_, err := baml_sdk.GoTimeTestsPlainDateFromComponents(ctx, 2026, 2, 30)
			return err
		},
		"time components": func() error {
			_, err := baml_sdk.GoTimeTestsPlainTimeFromComponents(ctx, 24, 0, 0, 0, 0, 0)
			return err
		},
		"timezone components": func() error {
			_, err := baml_sdk.GoTimeTestsTimeZoneOffsetFromComponents(ctx, 24, 1)
			return err
		},
	} {
		t.Run("parse "+name, func(t *testing.T) {
			if err := call(); err == nil {
				t.Fatal("malformed parser input unexpectedly succeeded")
			}
		})
	}
}
