//! The generated SDK's optional `serde` impls agree with BAML's own JSON.
//!
//! `to_json` is `baml.json.stringify` and `from_json` is
//! `baml.json.decode<T>`, so each check runs serde_json and BAML on the
//! same value or the same text. Rust-only: the other SDKs have no `serde`
//! feature.

use std::fmt::Debug;

use baml_sdk::baml_bridge::{
    BamlValue, Map,
    serde_json::{self, json},
};
use baml_sdk::json_interchange::{
    FastOrSlow, FloatOrInt, IntOrLabel, JsonDoc, JsonFields, Label, Shade, WireAliased, WireCoded,
    WireConfig, WireDefault, WireOptionalTag, WireSettings, from_json, to_json,
};
use serde::{Serialize, de::DeserializeOwned};

fn label(text: &str, note: Option<&str>) -> Label {
    Label {
        text: text.to_string(),
        note: note.map(str::to_string),
    }
}

fn doc() -> JsonDoc {
    JsonDoc {
        title: "t".to_string(),
        count: 3,
        ratio: 1.0,
        done: true,
        shade: Shade::Dark,
        subtitle: None,
        tags: vec!["a".to_string(), "b".to_string()],
        scores: Map::from_iter([("z".to_string(), 1), ("a".to_string(), 2)]),
        label: label("x", Some("n")),
        labels: vec![label("y", None)],
        amount: FloatOrInt::Float(2.5),
        pick: IntOrLabel::Label(label("p", None)),
        speed: FastOrSlow::Slow,
        max_speed: Some(FastOrSlow::Fast),
        r#type: "kind".to_string(),
        crate_: 7,
    }
}

/// A JSON object for `JsonDoc` with every optional field absent.
fn sparse_doc_json() -> serde_json::Value {
    serde_json::json!({
        "title": "t", "count": 3, "ratio": 1, "done": false, "shade": "Light",
        "tags": [], "scores": {}, "label": {"text": "x"}, "labels": [],
        "amount": 1, "pick": {"text": "p"}, "speed": "fast", "type": "k", "crate": 0,
    })
}

/// serde_json writes the same text as BAML, and each reads the other's back.
async fn assert_serialize_agrees<T>(value: &T) -> String
where
    T: BamlValue + Clone + PartialEq + Debug + Serialize + DeserializeOwned,
{
    let baml = to_json(value.clone()).await.unwrap();
    let serde = serde_json::to_string(value).unwrap();
    assert_eq!(serde, baml);
    assert_eq!(&serde_json::from_str::<T>(&baml).unwrap(), value);
    assert_eq!(&from_json::<T>(serde.clone()).await.unwrap(), value);
    serde
}

/// serde_json reads `json` to the same value BAML does.
async fn assert_deserialize_agrees<T>(json: &str) -> T
where
    T: BamlValue + PartialEq + Debug + DeserializeOwned,
{
    let baml = from_json::<T>(json.to_string()).await.unwrap();
    let serde = serde_json::from_str::<T>(json).unwrap();
    assert_eq!(serde, baml);
    serde
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_serialize_matches_baml() {
    // BAML field names (the keyword ones too), the enum variant name, an
    // untagged union, `null` for `None`, and map insertion order.
    assert_eq!(
        assert_serialize_agrees(&doc()).await,
        r#"{"title":"t","count":3,"ratio":1.0,"done":true,"shade":"Dark","subtitle":null,"tags":["a","b"],"scores":{"z":1,"a":2},"label":{"text":"x","note":"n"},"labels":[{"text":"y","note":null}],"amount":2.5,"pick":{"text":"p","note":null},"speed":"slow","max_speed":"fast","type":"kind","crate":7}"#
    );
    // The other union arms, and an absent optional union.
    assert_serialize_agrees(&JsonDoc {
        amount: FloatOrInt::Int(4),
        pick: IntOrLabel::Int(9),
        speed: FastOrSlow::Fast,
        max_speed: None,
        ..doc()
    })
    .await;
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_serialize_matches_baml_outside_a_class() {
    assert_eq!(assert_serialize_agrees(&Shade::Light).await, r#""Light""#);
    assert_eq!(
        assert_serialize_agrees(&FastOrSlow::Fast).await,
        r#""fast""#
    );
    assert_eq!(
        assert_serialize_agrees(&FloatOrInt::Float(0.5)).await,
        "0.5"
    );
    assert_serialize_agrees(&vec![label("a", None), label("b", Some("c"))]).await;
    assert_serialize_agrees(&Map::from_iter([
        ("k".to_string(), label("v", None)),
        ("j".to_string(), label("w", Some("x"))),
    ]))
    .await;
    assert_eq!(assert_serialize_agrees(&None::<Label>).await, "null");
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_optional_fields_may_be_absent_or_null() {
    let absent = assert_deserialize_agrees::<JsonDoc>(&sparse_doc_json().to_string()).await;
    assert_eq!(absent.subtitle, None);
    assert_eq!(absent.max_speed, None);
    assert_eq!(absent.label.note, None);

    let mut nulls = sparse_doc_json();
    nulls["subtitle"] = serde_json::Value::Null;
    nulls["max_speed"] = serde_json::Value::Null;
    nulls["label"]["note"] = serde_json::Value::Null;
    assert_eq!(
        assert_deserialize_agrees::<JsonDoc>(&nulls.to_string()).await,
        absent
    );

    let mut present = sparse_doc_json();
    present["subtitle"] = "s".into();
    present["max_speed"] = "slow".into();
    let present = assert_deserialize_agrees::<JsonDoc>(&present.to_string()).await;
    assert_eq!(present.subtitle.as_deref(), Some("s"));
    assert_eq!(present.max_speed, Some(FastOrSlow::Slow));
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_deserialize_matches_baml() {
    let mut json = sparse_doc_json();
    json["labels"] = serde_json::json!([{"text": "y"}, {"text": "w", "note": "v"}]);
    json["unknown_key"] = "ignored".into();
    // Spliced into the text: a `serde_json::Value` object would sort the
    // keys (no `preserve_order`), and the map must keep the document's order.
    let json = json
        .to_string()
        .replace(r#""scores":{}"#, r#""scores":{"z":1,"a":2}"#);
    assert!(json.contains(r#""scores":{"z":1,"a":2}"#));
    let value = assert_deserialize_agrees::<JsonDoc>(&json).await;
    assert_eq!(value.ratio, 1.0);
    assert_eq!(value.shade, Shade::Light);
    assert_eq!(value.scores.keys().collect::<Vec<_>>(), ["z", "a"]);
    assert_eq!(value.labels, [label("y", None), label("w", Some("v"))]);
    assert_eq!(value.r#type, "k");
    assert_eq!(value.crate_, 0);
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_unions_take_the_first_arm_that_fits() {
    assert_eq!(
        assert_deserialize_agrees::<FloatOrInt>("1").await,
        FloatOrInt::Int(1)
    );
    assert_eq!(
        assert_deserialize_agrees::<FloatOrInt>("1.5").await,
        FloatOrInt::Float(1.5)
    );
    assert_eq!(
        assert_deserialize_agrees::<IntOrLabel>("5").await,
        IntOrLabel::Int(5)
    );
    assert_eq!(
        assert_deserialize_agrees::<IntOrLabel>(r#"{"text":"p","extra":1}"#).await,
        IntOrLabel::Label(label("p", None))
    );
    assert_eq!(
        assert_deserialize_agrees::<FastOrSlow>(r#""slow""#).await,
        FastOrSlow::Slow
    );
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_json_fields_match_baml() {
    // Object keys are written sorted: `serde_json::Map` sorts them unless
    // `serde_json`'s `preserve_order` feature is on, and BAML keeps the
    // order it received.
    let value = JsonFields {
        payload: json!({
            "a": [null, true, -3, 2.5, 2.0, "s"],
            "b": {"c": {}},
            "wide": [i64::MIN, u64::MAX],
        }),
        extra: None,
        items: vec![json!(1), json!("x"), json!([])],
    };
    assert_eq!(
        assert_serialize_agrees(&value).await,
        r#"{"payload":{"a":[null,true,-3,2.5,2.0,"s"],"b":{"c":{}},"wide":[-9223372036854775808,18446744073709551615]},"extra":null,"items":[1,"x",[]]}"#
    );
    assert_serialize_agrees(&JsonFields {
        extra: Some(json!({"k": "v"})),
        ..value
    })
    .await;

    // A `json?` field reads `null` and an absent key as `None`.
    for text in [
        r#"{"payload":7,"items":[]}"#,
        r#"{"payload":7,"extra":null,"items":[]}"#,
    ] {
        let read = assert_deserialize_agrees::<JsonFields>(text).await;
        assert_eq!(read.extra, None);
    }
    // A `json` field may be missing: its type admits `null`, so both read it as `null`.
    let read = assert_deserialize_agrees::<JsonFields>(r#"{"items":[]}"#).await;
    assert_eq!(read.payload, serde_json::Value::Null);
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_both_reject_what_baml_rejects() {
    let mut cases = Vec::new();
    for (key, bad) in [
        ("count", serde_json::json!("3")),
        ("count", serde_json::json!(1.5)),
        ("shade", serde_json::json!("Grey")),
        ("speed", serde_json::json!("medium")),
        ("amount", serde_json::json!("1")),
        ("pick", serde_json::json!({"note": "no text"})),
        ("tags", serde_json::json!("a")),
        ("scores", serde_json::json!({"a": "1"})),
    ] {
        let mut json = sparse_doc_json();
        json[key] = bad;
        cases.push(json);
    }
    let mut missing = sparse_doc_json();
    missing.as_object_mut().unwrap().remove("title");
    cases.push(missing);

    for json in cases {
        let text = json.to_string();
        assert!(
            from_json::<JsonDoc>(text.clone()).await.is_err(),
            "BAML read {text}"
        );
        assert!(
            serde_json::from_str::<JsonDoc>(&text).is_err(),
            "serde read {text}"
        );
    }
}

/// serde and BAML read `text` as the same value, and write it the same.
async fn assert_reads_and_writes_agree<T>(text: &str)
where
    T: BamlValue + Clone + PartialEq + Debug + Serialize + DeserializeOwned,
{
    let from_serde: T = serde_json::from_str(text).unwrap();
    let from_baml: T = from_json::<T>(text.to_string()).await.unwrap();
    assert_eq!(from_serde, from_baml);
    let written = serde_json::to_string(&from_serde).unwrap();
    let written_by_baml = to_json(from_baml).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&written).unwrap(),
        serde_json::from_str::<serde_json::Value>(&written_by_baml).unwrap(),
        "{text}"
    );
}

type Network = baml_sdk::json_interchange::WireDefaultOrWireOtherOrWireVpc;

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_renamed_keys_and_tags_match_baml() {
    assert_reads_and_writes_agree::<Network>(r#"{"type":"use-default"}"#).await;
    assert_reads_and_writes_agree::<Network>(r#"{"type":"byo-vpc","vpc-id":"v"}"#).await;
    assert_reads_and_writes_agree::<Network>(
        r#"{"type":"byo-vpc","vpc-id":"v","subnet_ids":["a"]}"#,
    )
    .await;
    let network: Network = serde_json::from_str(r#"{"type":"byo-vpc","vpc-id":"v"}"#).unwrap();
    assert!(matches!(network, Network::WireVpc(_)), "{network:?}");
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_an_object_no_member_matches_is_the_fallback_as_sent() {
    let text = r#"{"foo":1,"type":"future-mode"}"#;
    assert_reads_and_writes_agree::<Network>(text).await;
    let network: Network = serde_json::from_str(text).unwrap();
    assert!(matches!(network, Network::WireOther(_)), "{network:?}");
    assert_eq!(serde_json::to_string(&network).unwrap(), text);
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_member_whose_tag_matches_but_fields_do_not_is_an_error() {
    let text = r#"{"type":"byo-vpc"}"#;
    assert!(serde_json::from_str::<Network>(text).is_err());
    assert!(from_json::<Network>(text.to_string()).await.is_err());
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_unset_fields_are_left_out_and_nested_unions_keep_their_member() {
    let text = r#"{"network":{"type":"byo-vpc","vpc-id":"v"},"mode":"fast-mode"}"#;
    assert_reads_and_writes_agree::<WireSettings>(text).await;
    let settings: WireSettings = serde_json::from_str(text).unwrap();
    assert_eq!(
        serde_json::to_value(&settings).unwrap(),
        json!({"network": {"type": "byo-vpc", "vpc-id": "v"}, "mode": "fast-mode"})
    );
    assert_reads_and_writes_agree::<WireSettings>(
        r#"{"network":{"type":"future","x":1},"mode":"Slow"}"#,
    )
    .await;
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_flattened_keys_are_kept_and_a_declared_field_wins() {
    let text = r#"{"id":"i","a":{"k":1},"b":null}"#;
    assert_reads_and_writes_agree::<WireConfig>(text).await;
    let config: WireConfig = serde_json::from_str(text).unwrap();
    assert_eq!(config.extra.len(), 2);
    assert_eq!(config.extra["b"], serde_json::Value::Null);

    let clashing = WireConfig {
        id: "real".to_string(),
        kind: None,
        extra: Map::from_iter([
            ("id".to_string(), json!("from-extra")),
            ("kind".to_string(), json!("from-extra")),
            ("b".to_string(), json!(1)),
        ]),
    };
    // `kind` is unset, so the map's entry is the only one writing that key.
    let expected = json!({"id": "real", "kind": "from-extra", "b": 1});
    assert_eq!(serde_json::to_value(&clashing).unwrap(), expected);
    let written_by_baml = to_json(clashing).await.unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&written_by_baml).unwrap(),
        expected
    );
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_member_behind_an_alias_keeps_its_tag() {
    assert_reads_and_writes_agree::<WireAliased>(r#"{"network":{"type":"use-default"}}"#).await;
    assert_reads_and_writes_agree::<WireAliased>(r#"{"network":{"type":"future"}}"#).await;
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_an_optional_literal_is_checked_and_left_out() {
    assert_reads_and_writes_agree::<WireOptionalTag>(r#"{"name":"n"}"#).await;
    assert_reads_and_writes_agree::<WireOptionalTag>(r#"{"mode":"forward","name":"n"}"#).await;
    let wrong = r#"{"mode":"backward","name":"n"}"#;
    assert!(serde_json::from_str::<WireOptionalTag>(wrong).is_err());
    assert!(
        from_json::<WireOptionalTag>(wrong.to_string())
            .await
            .is_err()
    );
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_tag_of_the_fallbacks_kind_reaches_the_fallback() {
    assert_reads_and_writes_agree::<WireCoded>(r#"{"value":{"code":"two"}}"#).await;
    assert_reads_and_writes_agree::<WireCoded>(r#"{"value":{"code":0}}"#).await;
    let wrong_kind = r#"{"value":{"code":true}}"#;
    assert!(serde_json::from_str::<WireCoded>(wrong_kind).is_err());
    assert!(
        from_json::<WireCoded>(wrong_kind.to_string())
            .await
            .is_err()
    );
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_an_object_with_no_tag_is_an_error() {
    for text in [r#"{"kind":"no type"}"#, r#"{"type":1}"#] {
        assert!(serde_json::from_str::<Network>(text).is_err());
        assert!(from_json::<Network>(text.to_string()).await.is_err());
    }
}

// SDK_PARITY_LINT(skip): validates the Rust SDK's optional serde impls
#[tokio::test]
async fn test_json_interchange_a_tag_holding_another_string_is_not_the_class() {
    assert!(serde_json::from_str::<WireDefault>(r#"{"type":"other"}"#).is_err());
    assert!(
        from_json::<WireDefault>(r#"{"type":"other"}"#.to_string())
            .await
            .is_err()
    );
}
