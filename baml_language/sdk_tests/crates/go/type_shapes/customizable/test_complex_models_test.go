package sdk_test

import (
	"context"
	"testing"

	"baml.local/sdk/baml_sdk"
)

func Test_round_trip_complex_profile_preserves_deeply_nested_mixed_shape_class(t *testing.T) {
	ctx := context.Background()
	line2 := "Suite 42"
	loc, err := baml_sdk.NewComplexModelsGeoPoint(ctx, 37.7749, -122.4194)
	if err != nil {
		t.Fatal(err)
	}
	defer loc.Close()
	home, err := baml_sdk.NewComplexModelsPostalAddress(ctx, "1 Compiler Way", nil, "San Francisco", "CA", "94107", loc)
	if err != nil {
		t.Fatal(err)
	}
	defer home.Close()
	office, err := baml_sdk.NewComplexModelsPostalAddress(ctx, "200 Type Lane", &line2, "Oakland", "CA", "94612", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer office.Close()

	email, err := baml_sdk.NewComplexModelsContactMethod(ctx, "email", "ada@example.com", true)
	if err != nil {
		t.Fatal(err)
	}
	defer email.Close()
	phone, err := baml_sdk.NewComplexModelsContactMethod(ctx, "phone", "+1-555-0100", false)
	if err != nil {
		t.Fatal(err)
	}
	defer phone.Close()

	notes := "first invoice"
	card, err := baml_sdk.NewComplexModelsCardPayment(ctx, "visa", "4242", home)
	if err != nil {
		t.Fatal(err)
	}
	defer card.Close()
	cardPayment := baml_sdk.NewCardPaymentOrWirePaymentFromCardPayment(card)

	tags1, err := baml_sdk.NewListRef[string](ctx, "sdk", "typescript")
	if err != nil {
		t.Fatal(err)
	}
	defer tags1.Close()
	attrs1, err := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"language": "ts", "support": "priority"})
	if err != nil {
		t.Fatal(err)
	}
	defer attrs1.Close()
	item1, err := baml_sdk.NewComplexModelsLineItem(ctx, "sdk-pro", 2, 19.5, tags1, attrs1)
	if err != nil {
		t.Fatal(err)
	}
	defer item1.Close()
	items1, err := baml_sdk.NewListRef[*baml_sdk.ComplexModelsLineItem](ctx, item1)
	if err != nil {
		t.Fatal(err)
	}
	defer items1.Close()
	invoice, err := baml_sdk.NewComplexModelsInvoice(
		ctx,
		"inv-001",
		baml_sdk.NewDraftOrPaidOrSentFromPaid(),
		items1,
		cardPayment,
		&notes,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer invoice.Close()

	wire, err := baml_sdk.NewComplexModelsWirePayment(ctx, "Boundary Bank", "110000000", nil)
	if err != nil {
		t.Fatal(err)
	}
	defer wire.Close()
	wirePayment := baml_sdk.NewCardPaymentOrWirePaymentFromWirePayment(wire)

	tags2, err := baml_sdk.NewListRef[string](ctx, "sdk", "enterprise")
	if err != nil {
		t.Fatal(err)
	}
	defer tags2.Close()
	attrs2, err := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"language": "python", "term": "annual"})
	if err != nil {
		t.Fatal(err)
	}
	defer attrs2.Close()
	item2, err := baml_sdk.NewComplexModelsLineItem(ctx, "sdk-enterprise", 1, 250, tags2, attrs2)
	if err != nil {
		t.Fatal(err)
	}
	defer item2.Close()
	items2, err := baml_sdk.NewListRef[*baml_sdk.ComplexModelsLineItem](ctx, item2)
	if err != nil {
		t.Fatal(err)
	}
	defer items2.Close()
	wireInvoice, err := baml_sdk.NewComplexModelsInvoice(
		ctx,
		"inv-002",
		baml_sdk.NewDraftOrPaidOrSentFromSent(),
		items2,
		wirePayment,
		nil,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer wireInvoice.Close()

	backupContacts, err := baml_sdk.NewListRef[*baml_sdk.ComplexModelsContactMethod](ctx, phone)
	if err != nil {
		t.Fatal(err)
	}
	defer backupContacts.Close()
	owner, err := baml_sdk.NewComplexModelsProfileOwner(ctx, "Ada Lovelace", email, backupContacts)
	if err != nil {
		t.Fatal(err)
	}
	defer owner.Close()

	addresses, err := baml_sdk.NewListRef[*baml_sdk.ComplexModelsPostalAddress](ctx, home, office)
	if err != nil {
		t.Fatal(err)
	}
	defer addresses.Close()
	invoices, err := baml_sdk.NewListRef[*baml_sdk.ComplexModelsInvoice](ctx, invoice, wireInvoice)
	if err != nil {
		t.Fatal(err)
	}
	defer invoices.Close()

	auditCtx1, err := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"source": "fixture"})
	if err != nil {
		t.Fatal(err)
	}
	defer auditCtx1.Close()
	audit1, err := baml_sdk.NewComplexModelsAuditEvent(ctx, "system", baml_sdk.NewApprovedOrCreatedOrUpdatedFromCreated(), auditCtx1)
	if err != nil {
		t.Fatal(err)
	}
	defer audit1.Close()
	auditCtx2, err := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"level": "2", "region": "us"})
	if err != nil {
		t.Fatal(err)
	}
	defer auditCtx2.Close()
	audit2, err := baml_sdk.NewComplexModelsAuditEvent(ctx, "reviewer", baml_sdk.NewApprovedOrCreatedOrUpdatedFromApproved(), auditCtx2)
	if err != nil {
		t.Fatal(err)
	}
	defer audit2.Close()
	auditTrail, err := baml_sdk.NewListRef[*baml_sdk.ComplexModelsAuditEvent](ctx, audit1, audit2)
	if err != nil {
		t.Fatal(err)
	}
	defer auditTrail.Close()

	metadata, err := baml_sdk.NewMapRefFrom[string, string](ctx, map[string]string{"cohort": "beta", "owner_kind": "internal"})
	if err != nil {
		t.Fatal(err)
	}
	defer metadata.Close()
	featured := baml_sdk.NewInvoiceOrPostalAddressOrStringFromInvoice(invoice)
	flags, err := baml_sdk.NewListRef[baml_sdk.BoolOrIntOrString](
		ctx,
		baml_sdk.NewBoolOrIntOrStringFromInt(7),
		baml_sdk.NewBoolOrIntOrStringFromString("manual-review"),
		baml_sdk.NewBoolOrIntOrStringFromBool(true),
	)
	if err != nil {
		t.Fatal(err)
	}
	defer flags.Close()

	want, err := baml_sdk.NewComplexModelsComplexProfile(
		ctx,
		"profile-001",
		baml_sdk.ComplexModelsAccountTierEnterprise,
		owner,
		addresses,
		invoices,
		auditTrail,
		metadata,
		featured,
		flags,
	)
	if err != nil {
		t.Fatal(err)
	}
	defer want.Close()

	got, err := baml_sdk.ComplexModelsRoundTripComplexProfile(ctx, want)
	if err != nil || got != want {
		t.Fatalf("complex profile = %#v, %v, want %#v", got, err, want)
	}
	if id, err := got.Id(ctx); err != nil || id != "profile-001" {
		t.Fatalf("Id = %q, %v", id, err)
	}
	if tier, err := got.Tier(ctx); err != nil || tier != baml_sdk.ComplexModelsAccountTierEnterprise {
		t.Fatalf("Tier = %q, %v", tier, err)
	}
	if gotOwner, err := got.Owner(ctx); err != nil || gotOwner != owner {
		t.Fatalf("Owner = %#v, %v", gotOwner, err)
	}
	gotFeatured, err := got.Featured(ctx)
	if err != nil {
		t.Fatal(err)
	}
	if fi, ok := gotFeatured.(*baml_sdk.ComplexModelsInvoice); !ok || fi != invoice {
		t.Fatalf("Featured = %#v, want %#v", gotFeatured, invoice)
	}
}
