use baml_sdk::baml_bridge::{ArgumentError, EncodeError, Json, Map, OptionalArg, serde_json::json};
use baml_sdk::go_json_tests::{
    JsonAlias, JsonBox, call_json_callback_sync, default_json_sync, json_callback_kind_sync,
    json_kind_sync, json_path_string_or_sync, json_path_string_sync, round_trip_json_alias_sync,
    round_trip_json_box_sync, round_trip_json_list_sync, round_trip_json_map_sync,
    round_trip_json_sync,
};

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

#[test]
fn test_canonical_json_round_trips_at_top_level_and_through_alias() {
    let want = canonical_json_fixture();
    let got = round_trip_json_sync(want.clone()).unwrap();
    assert_eq!(got, want);
    assert!(got["integral_float"].is_f64());
    assert!(got["int"].is_i64());
    assert!(got["wide_ints"][2].is_u64());
    assert_eq!(
        got.as_object().unwrap().keys().collect::<Vec<_>>(),
        want.as_object().unwrap().keys().collect::<Vec<_>>()
    );

    let alias: JsonAlias = want.clone();
    assert_eq!(round_trip_json_alias_sync(alias).unwrap(), want);

    for scalar in [json!(null), json!(false), json!(0), json!(-0.25), json!("")] {
        assert_eq!(round_trip_json_sync(scalar.clone()).unwrap(), scalar);
    }
}

#[test]
fn test_canonical_json_composes_through_containers_and_classes() {
    let list = vec![canonical_json_fixture(), json!([]), json!(null)];
    assert_eq!(round_trip_json_list_sync(list.clone()).unwrap(), list);

    let mut mapping = Map::new();
    mapping.insert("z".to_string(), json!({ "nested": [1, 2] }));
    mapping.insert("a".to_string(), json!(null));
    let got = round_trip_json_map_sync(mapping.clone()).unwrap();
    assert_eq!(got, mapping);
    assert_eq!(got.keys().collect::<Vec<_>>(), ["z", "a"]);

    let full = JsonBox {
        payload: canonical_json_fixture(),
        list: vec![json!("a"), json!({ "b": [true] })],
        mapping,
        nullable: Some(json!([1, "two"])),
    };
    assert_eq!(round_trip_json_box_sync(full.clone()).unwrap(), full);

    let empty = JsonBox {
        payload: Json::Null,
        list: Vec::new(),
        mapping: Map::new(),
        nullable: None,
    };
    assert_eq!(round_trip_json_box_sync(empty.clone()).unwrap(), empty);
    let explicit_null = JsonBox {
        nullable: Some(Json::Null),
        ..empty.clone()
    };
    assert_eq!(round_trip_json_box_sync(explicit_null).unwrap(), empty);
}

#[test]
fn test_canonical_json_defaults_and_callbacks() {
    assert_eq!(default_json_sync(OptionalArg::Unset).unwrap(), Json::Null);
    assert_eq!(
        default_json_sync(json!({ "x": 1 })).unwrap(),
        json!({ "x": 1 })
    );

    let result = call_json_callback_sync(
        |value: Json| json!({ "seen": value, "extra": [1.5, null, u64::MAX] }),
        json!(["arg"]),
    )
    .unwrap();
    assert_eq!(
        result,
        json!({ "seen": ["arg"], "extra": [1.5, null, u64::MAX] })
    );
}

#[test]
fn test_host_supplied_json_supports_typed_narrowing() {
    let object = narrowing_object();

    assert_eq!(json_kind_sync(object.clone()).unwrap(), "object");
    assert_eq!(json_kind_sync(json!([1])).unwrap(), "array");
    assert_eq!(json_kind_sync(json!("text")).unwrap(), "string");
    assert_eq!(json_kind_sync(json!(3)).unwrap(), "other");

    assert_eq!(
        json_path_string_sync(object.clone(), ".type".to_string()).unwrap(),
        "ok"
    );
    assert_eq!(
        json_path_string_sync(object.clone(), ".nested.list[1].deep".to_string()).unwrap(),
        "found"
    );
    assert_eq!(
        json_path_string_or_sync(
            object.clone(),
            ".missing".to_string(),
            "fallback".to_string()
        )
        .unwrap(),
        "fallback"
    );

    let err = json_path_string_sync(object, ".absent".to_string())
        .expect_err("the missing-field throw must surface to the caller");
    let baml_sdk::baml_bridge::Error::Thrown { value, .. } = err else {
        panic!("expected the typed PathError throw, got {err}");
    };
    assert!(value.message.contains("missing field"), "{}", value.message);
}

#[test]
fn test_json_returned_from_host_callback_supports_typed_narrowing() {
    let result =
        json_callback_kind_sync(|value: Json| json!({ "wrapped": value }), json!("payload"))
            .unwrap();
    assert_eq!(result, "object");
}

fn nested_json(depth: usize) -> Json {
    (0..depth).fold(json!(1), |inner, _| Json::Array(vec![inner]))
}

#[test]
fn test_json_nested_deeper_than_the_wire_carries_is_refused_as_an_argument() {
    let shallow = nested_json(30);
    assert_eq!(round_trip_json_sync(shallow.clone()).unwrap(), shallow);
    for depth in [60, 1000] {
        let err = round_trip_json_sync(nested_json(depth)).expect_err("too deep for the wire");
        let baml_sdk::baml_bridge::Error::Argument(ArgumentError { name, error }) = &err else {
            panic!("expected an invalid-argument refusal at depth {depth}, got {err}");
        };
        assert_eq!(name, "value", "depth {depth}");
        assert!(
            matches!(error, EncodeError::TooDeep { limit: 100 }),
            "depth {depth}: {error}"
        );
    }
}

#[test]
fn test_json_nested_deeper_than_the_wire_carries_is_refused_as_a_callback_result() {
    let shallow = nested_json(30);
    let returned = shallow.clone();
    assert_eq!(
        call_json_callback_sync(move |_: Json| returned.clone(), json!(null)).unwrap(),
        shallow
    );
    for depth in [60, 200] {
        let result = call_json_callback_sync(move |_: Json| nested_json(depth), json!(null));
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

#[test]
fn test_linking_the_sdk_leaves_serde_json_features_alone() {
    use baml_sdk::baml_bridge::serde_json;

    let object: Json = serde_json::from_str(r#"{"b": 1, "a": 2}"#).unwrap();
    assert_eq!(
        object.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["a", "b"],
        "baml_bridge turned on serde_json's `preserve_order`"
    );

    let number: Json = serde_json::from_str("12.50").unwrap();
    assert_eq!(
        number.to_string(),
        "12.5",
        "baml_bridge turned on serde_json's `arbitrary_precision`"
    );
}
