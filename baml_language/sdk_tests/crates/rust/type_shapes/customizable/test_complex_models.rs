//! Roundtrip coverage for a complex nested object graph.

// Anonymous unions surface as one synthesized enum per (null-stripped)
// union shape, named by joining the arm names with `Or` — literal-string
// arms as unit variants from their value, class/primitive arms wrapping
// their payload — and a trailing `| null` lowering to `Option<...>`
// around the enum.
use baml_sdk::complex_models::{
    AccountTier, ApprovedOrCreatedOrUpdated, AuditEvent, BoolOrIntOrString, CardPayment,
    CardPaymentOrWirePayment, ComplexProfile, ContactMethod, DraftOrPaidOrSent, GeoPoint, Invoice,
    InvoiceOrPostalAddressOrString, LineItem, PostalAddress, ProfileOwner, WirePayment,
    round_trip_complex_profile,
};
use baml_sdk::{ListRef, MapRef};

#[tokio::test]
async fn test_complex_models_round_trip_complex_profile_preserves_deeply_nested_mixed_shape_class()
{
    let home_loc = GeoPoint::new(37.7749, -122.4194).unwrap();
    let home = PostalAddress::new(
        "1 Compiler Way",
        None,
        "San Francisco",
        "CA",
        "94107",
        Some(&home_loc),
    )
    .unwrap();
    let office = PostalAddress::new(
        "200 Type Lane",
        Some("Suite 42"),
        "Oakland",
        "CA",
        "94612",
        None,
    )
    .unwrap();
    let email = ContactMethod::new("email", "ada@example.com", true).unwrap();
    let phone = ContactMethod::new("phone", "+1-555-0100", false).unwrap();

    let item1 = LineItem::new(
        "sdk-pro",
        2,
        19.5,
        ListRef::<String>::new(["sdk", "typescript"]).unwrap(),
        MapRef::<String, String>::new([("language", "ts"), ("support", "priority")]).unwrap(),
    )
    .unwrap();
    let card_payment = CardPayment::new("visa", "4242", &home).unwrap();
    let invoice = Invoice::new(
        "inv-001",
        DraftOrPaidOrSent::Sent,
        ListRef::<LineItem>::new([&item1]).unwrap(),
        Some(CardPaymentOrWirePayment::CardPayment(card_payment)),
        Some("first invoice"),
    )
    .unwrap();

    let item2 = LineItem::new(
        "sdk-enterprise",
        1,
        // DIVERGENCE(rust): python passes the int literal 250 and relies
        // on pydantic's construction-time int→float coercion; Rust writes
        // the float value directly.
        250.0,
        ListRef::<String>::new(["sdk", "enterprise"]).unwrap(),
        MapRef::<String, String>::new([("language", "python"), ("term", "annual")]).unwrap(),
    )
    .unwrap();
    let wire_payment = WirePayment::new("Boundary Bank", "110000000", None).unwrap();
    let wire_invoice = Invoice::new(
        "inv-002",
        DraftOrPaidOrSent::Paid,
        ListRef::<LineItem>::new([&item2]).unwrap(),
        Some(CardPaymentOrWirePayment::WirePayment(wire_payment)),
        None,
    )
    .unwrap();

    let owner = ProfileOwner::new(
        "Ada Lovelace",
        &email,
        ListRef::<ContactMethod>::new([&phone]).unwrap(),
    )
    .unwrap();
    let audit1 = AuditEvent::new(
        "system",
        ApprovedOrCreatedOrUpdated::Created,
        MapRef::<String, String>::new([("source", "fixture")]).unwrap(),
    )
    .unwrap();
    let audit2 = AuditEvent::new(
        "reviewer",
        ApprovedOrCreatedOrUpdated::Approved,
        MapRef::<String, String>::new([("level", "2"), ("region", "us")]).unwrap(),
    )
    .unwrap();

    let profile = ComplexProfile::new(
        "profile-001",
        AccountTier::Enterprise,
        &owner,
        ListRef::<PostalAddress>::new([&home, &office]).unwrap(),
        ListRef::<Invoice>::new([&invoice, &wire_invoice]).unwrap(),
        ListRef::<AuditEvent>::new([&audit1, &audit2]).unwrap(),
        MapRef::<String, String>::new([("cohort", "beta"), ("owner_kind", "internal")]).unwrap(),
        Some(InvoiceOrPostalAddressOrString::Invoice(invoice)),
        ListRef::<BoolOrIntOrString>::new([
            BoolOrIntOrString::Int(7),
            BoolOrIntOrString::String("manual-review".to_string()),
            BoolOrIntOrString::Bool(true),
        ])
        .unwrap(),
    )
    .unwrap();

    assert_eq!(round_trip_complex_profile(&profile).await.unwrap(), profile);
}
