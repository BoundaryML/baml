//! Canonical `baml.json.json` through the generated Rust SDK.
//!
//! `sdkgen_rust` projects the recursive stdlib alias onto
//! `baml_bridge::Json` (`serde_json::Value`, the analogue of Go's `any` and
//! Python's native values), so every entry point in `go_json_tests` that
//! touches json alone is emitted. Every `i64` crosses as a BAML `int`, and a
//! `u64` past `i64::MAX` as a BAML `bigint`, so every `i64`/`u64` round-trips.
//!
//! Inbound maps/lists from the Rust bridge carry no element-type annotation
//! on the wire; the engine must re-annotate them with the `baml.json.json`
//! alias so typed narrowing inside BAML — `match (j) { let m: map<string,
//! json> => ... }`, and therefore `baml.json.path` / `path_or` — treats
//! them exactly like BAML-born `baml.json.parse` values.

use baml_sdk::baml_bridge::{ArgumentError, EncodeError, Json, OptionalArg, serde_json::json};
use baml_sdk::go_json_tests::{
    JsonAlias, JsonBox, call_json_callback, default_json, json_callback_kind, json_kind,
    json_path_string, json_path_string_or, round_trip_json, round_trip_json_alias,
    round_trip_json_box, round_trip_json_list, round_trip_json_map,
};
use baml_sdk::{ListRef, MapRef};

/// Every JSON arm the Rust projection carries, nested.
fn canonical_json_fixture() -> Json {
    json!({
        "null": null,
        "bool": true,
        "int": 42,
        "int_bounds": [4_611_686_018_427_387_904_i64, -4_611_686_018_427_387_905_i64],
        "wide_ints": [i64::MAX, i64::MIN, u64::MAX],
        "float": 1.5,
        "integral_float": 2.0,
        "string": "value",
        "list": [null, false, -3, 2.25, "nested"],
        "map": { "child": [], "empty": {} },
    })
}

fn narrowing_object() -> Json {
    json!({
        "type": "ok",
        "nested": { "list": [1, { "deep": "found" }] },
    })
}

#[tokio::test]
async fn test_canonical_json_round_trips_at_top_level_and_through_alias() {
    let want = canonical_json_fixture();
    let got = round_trip_json(want.clone()).await.unwrap();
    assert_eq!(got, want);
    // Integral floats stay floats, ints stay ints, and object keys keep
    // their `serde_json::Map` order.
    assert!(got["integral_float"].is_f64());
    assert!(got["int"].is_i64());
    assert!(got["wide_ints"][2].is_u64());
    assert_eq!(
        got.as_object().unwrap().keys().collect::<Vec<_>>(),
        want.as_object().unwrap().keys().collect::<Vec<_>>()
    );

    let alias: JsonAlias = want.clone();
    assert_eq!(round_trip_json_alias(alias).await.unwrap(), want);

    for scalar in [json!(null), json!(false), json!(0), json!(-0.25), json!("")] {
        assert_eq!(round_trip_json(scalar.clone()).await.unwrap(), scalar);
    }
}

#[tokio::test]
async fn test_canonical_json_composes_through_containers_and_classes() {
    let list_items = vec![canonical_json_fixture(), json!([]), json!(null)];
    let list = ListRef::<Json>::new(list_items.clone()).unwrap();
    let got_list = round_trip_json_list(&list).await.unwrap();
    assert_eq!(got_list, list);
    assert_eq!(got_list.slice(0, 3).unwrap(), list_items);

    let map_entries = vec![
        ("z".to_string(), json!({ "nested": [1, 2] })),
        ("a".to_string(), json!(null)),
    ];
    let mapping = MapRef::<String, Json>::new(map_entries.clone()).unwrap();
    let got = round_trip_json_map(&mapping).await.unwrap();
    assert_eq!(got, mapping);
    assert_eq!(got.entries().unwrap(), map_entries);
    assert_eq!(got.keys().unwrap(), ["z", "a"]);

    let full = JsonBox::new(
        canonical_json_fixture(),
        ListRef::<Json>::new([json!("a"), json!({ "b": [true] })]).unwrap(),
        &mapping,
        Some(json!([1, "two"])),
    )
    .unwrap();
    let got_full = round_trip_json_box(&full).await.unwrap();
    assert_eq!(got_full, full);
    assert_eq!(got_full.payload().unwrap(), canonical_json_fixture());
    assert_eq!(got_full.nullable().unwrap(), Some(json!([1, "two"])));

    // `json?` is `Option<Json>`: BAML null decodes as `None`, including a
    // `Some(Json::Null)` the host sent (the same BAML value).
    let empty = JsonBox::new(
        Json::Null,
        ListRef::<Json>::empty().unwrap(),
        MapRef::<String, Json>::empty().unwrap(),
        None,
    )
    .unwrap();
    let got_empty = round_trip_json_box(&empty).await.unwrap();
    assert_eq!(got_empty, empty);
    assert_eq!(got_empty.payload().unwrap(), Json::Null);
    assert_eq!(got_empty.nullable().unwrap(), None);

    let explicit_null = JsonBox::new(
        Json::Null,
        ListRef::<Json>::empty().unwrap(),
        MapRef::<String, Json>::empty().unwrap(),
        Some(Json::Null),
    )
    .unwrap();
    let got_explicit_null = round_trip_json_box(&explicit_null).await.unwrap();
    assert_eq!(got_explicit_null, explicit_null);
    assert_eq!(got_explicit_null.nullable().unwrap(), None);
}

#[tokio::test]
async fn test_canonical_json_defaults_and_callbacks() {
    assert_eq!(default_json(OptionalArg::Unset).await.unwrap(), Json::Null);
    assert_eq!(
        default_json(json!({ "x": 1 })).await.unwrap(),
        json!({ "x": 1 })
    );

    // A callback's return value encodes like an argument, wide integers
    // included.
    let result = call_json_callback(
        |value: Json| json!({ "seen": value, "extra": [1.5, null, u64::MAX] }),
        json!(["arg"]),
    )
    .await
    .unwrap();
    assert_eq!(
        result,
        json!({ "seen": ["arg"], "extra": [1.5, null, u64::MAX] })
    );
}

#[tokio::test]
async fn test_host_supplied_json_supports_typed_narrowing() {
    let object = narrowing_object();

    assert_eq!(json_kind(object.clone()).await.unwrap(), "object");
    assert_eq!(json_kind(json!([1])).await.unwrap(), "array");
    assert_eq!(json_kind(json!("text")).await.unwrap(), "string");
    assert_eq!(json_kind(json!(3)).await.unwrap(), "other");

    assert_eq!(
        json_path_string(object.clone(), ".type".to_string())
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(
        json_path_string(object.clone(), ".nested.list[1].deep".to_string())
            .await
            .unwrap(),
        "found"
    );
    assert_eq!(
        json_path_string_or(
            object.clone(),
            ".missing".to_string(),
            "fallback".to_string()
        )
        .await
        .unwrap(),
        "fallback"
    );

    // `json_path_string` declares `throws baml.json.PathError`, so the
    // missing-field throw surfaces typed like every declared throw; the
    // python port pins the same case as `BamlError` matching
    // "missing field".
    let err = json_path_string(object, ".absent".to_string())
        .await
        .expect_err("the missing-field throw must surface to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the typed PathError throw, got {err}");
    };
    let message = value.message().unwrap();
    assert!(message.contains("missing field"), "{message}");
}

#[tokio::test]
async fn test_json_returned_from_host_callback_supports_typed_narrowing() {
    // json returned from a host callback converts on the host-return path
    // (no argument coercion pass); it must narrow identically.
    let result = json_callback_kind(|value: Json| json!({ "wrapped": value }), json!("payload"))
        .await
        .unwrap();
    assert_eq!(result, "object");
}

/// `1` wrapped in `depth` single-element lists, built in linear time
/// (`json!([inner])` would copy `inner` at every level).
fn nested_json(depth: usize) -> Json {
    (0..depth).fold(json!(1), |inner, _| Json::Array(vec![inner]))
}

#[tokio::test]
async fn test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument() {
    let shallow = nested_json(30);
    assert_eq!(round_trip_json(shallow.clone()).await.unwrap(), shallow);
    // The native wire carries at most 256 nested levels: a deeper value is
    // refused as an invalid argument before anything is sent, however deep,
    // never a crash.
    for depth in [257, 1000] {
        let err = round_trip_json(nested_json(depth))
            .await
            .expect_err("too deep for the wire");
        let baml_sdk::baml_bridge::Error::Argument(ArgumentError { name, error }) = &err else {
            panic!("expected an invalid-argument refusal at depth {depth}, got {err}");
        };
        assert_eq!(name, "value", "depth {depth}");
        assert!(
            matches!(error, EncodeError::TooDeep { limit: 256 }),
            "depth {depth}: {error}"
        );
    }
}

#[tokio::test]
async fn test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result() {
    let shallow = nested_json(30);
    let returned = shallow.clone();
    assert_eq!(
        call_json_callback(move |_: Json| returned.clone(), json!(null))
            .await
            .unwrap(),
        shallow
    );
    // A result too deep for the wire is the bridge's own failure, fatal to
    // the call as a `baml.panics.SdkPanic`: never a crash, never the
    // callable's broken contract, never a catchable error.
    for depth in [257, 300] {
        let result = call_json_callback(move |_: Json| nested_json(depth), json!(null)).await;
        let Err(baml_sdk::baml_bridge::Error::Panic { class_name, .. }) = &result else {
            panic!("depth {depth}: expected a panic, got {result:?}");
        };
        assert_eq!(
            class_name.as_deref(),
            Some("baml.panics.SdkPanic"),
            "depth {depth}: {result:?}"
        );
    }
}

// SDK_PARITY_LINT(skip): cargo feature unification is Rust-only
#[test]
fn test_linking_the_sdk_leaves_serde_json_features_alone() {
    // Cargo unifies features across a build, so a `serde_json` feature the
    // bridge turned on would change JSON for every crate that links the SDK
    // (#4377). This generated crate is its own workspace with only
    // `baml_bridge` as a dependency, so these assertions see exactly the
    // features the bridge asks for.
    use baml_sdk::baml_bridge::serde_json;

    // Without `preserve_order`, `serde_json::Map` is a `BTreeMap`: keys
    // come back sorted, not in source order.
    let object: Json = serde_json::from_str(r#"{"b": 1, "a": 2}"#).unwrap();
    assert_eq!(
        object.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["a", "b"],
        "baml_bridge turned on serde_json's `preserve_order`"
    );

    // Without `arbitrary_precision`, a number is an `f64` and prints
    // normalized instead of keeping its source text.
    let number: Json = serde_json::from_str("12.50").unwrap();
    assert_eq!(
        number.to_string(),
        "12.5",
        "baml_bridge turned on serde_json's `arbitrary_precision`"
    );
}
