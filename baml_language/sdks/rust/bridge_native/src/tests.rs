//! Unit tests that need no library: the byte writer and reader, dynamic
//! values against a `describe` document, and the load-time linking and shape
//! check. Calls through a real library are covered end to end by
//! `baml_cli/tests/native_sdk_codegen.rs` and the `sdk_tests` fixtures.

use num_bigint::BigInt;
use serde_json::json;

use crate::{
    EncodeError, Value, decode_dynamic, encode_dynamic,
    error::DecodeError,
    library::{FunctionDecl, Linked, Program},
    wire::{Reader, Writer},
};

fn describe() -> serde_json::Value {
    json!({
        "format": 2,
        "functions": [
            {"id": 0, "name": "walk", "qualified_name": "walk",
             "params": [
                {"name": "a", "has_default": false, "type": {"kind": "class", "id": 0, "name": "Node"}},
                {"name": "pick", "has_default": true,
                 "type": {"kind": "union", "members": [
                    {"kind": "literal", "value": "red"}, {"kind": "literal", "value": 7}]}}
             ],
             "returns": {"kind": "class", "id": 0, "name": "Node"}}
        ],
        "types": [
            {"id": 0, "kind": "class", "name": "Node", "qualified_name": "Node", "fields": [
                {"name": "kind", "type": {"kind": "literal", "value": "leaf"}},
                {"name": "next", "type": {"kind": "optional", "of": {"kind": "class", "id": 0, "name": "Node"}}}
            ]},
            {"id": 1, "kind": "class", "name": "Address", "qualified_name": "Address", "fields": [
                {"name": "street", "type": {"kind": "string"}},
                {"name": "zip", "type": {"kind": "int"}}
            ]},
            {"id": 2, "kind": "enum", "name": "Color", "qualified_name": "Color", "variants": ["Red", "Green"]}
        ]
    })
}

fn linked(shape: &'static str) -> Linked {
    let functions: &'static [FunctionDecl] = Box::leak(Box::new([FunctionDecl {
        name: "walk",
        shape,
    }]));
    let program: &'static Program = Box::leak(Box::new(Program {
        functions,
        types: &["Node", "Address", "Color"],
    }));
    Linked::new(program, &describe())
}

const WALK: &str = r#"(a:Node{kind:lit:"leaf",next:Node?},?pick:<lit:"red"|lit:7>)->Node"#;

fn write(linked: &Linked, f: impl FnOnce(&mut Writer<'_>)) -> (Vec<u8>, Option<EncodeError>) {
    let mut buf = Vec::new();
    let mut w = Writer::new(&mut buf, linked);
    f(&mut w);
    let error = w.finish().err();
    (buf, error)
}

#[test]
fn scalars_round_trip_little_endian() {
    let l = linked(WALK);
    let big = BigInt::from(1u8) << 128u32;
    let (bytes, error) = write(&l, |w| {
        w.i64(-2);
        w.f64(1.5);
        w.bool(true);
        w.str("Ada");
        w.bigint(&BigInt::from(0));
        w.bigint(&-big.clone());
    });
    assert_eq!(error, None);
    assert_eq!(&bytes[..8], &(-2i64).to_le_bytes());
    let mut r = Reader::new(&bytes, &l);
    assert_eq!(r.i64(), Ok(-2));
    assert_eq!(r.f64(), Ok(1.5));
    assert_eq!(r.bool(), Ok(true));
    assert_eq!(r.string().as_deref(), Ok("Ada"));
    assert_eq!(r.bigint(), Ok(BigInt::from(0)));
    assert_eq!(r.bigint(), Ok(-big));
    assert_eq!(r.finish(), Ok(()));
}

#[test]
fn reads_are_bounds_checked() {
    let l = linked(WALK);
    let mut r = Reader::new(&[5, 0, 0, 0, b'a'], &l);
    assert_eq!(r.string(), Err(DecodeError::Truncated));
    let mut r = Reader::new(&[2], &l);
    assert_eq!(r.bool(), Err(DecodeError::InvalidBool { byte: 2 }));
    let r = Reader::new(&[1, 2, 3], &l);
    assert_eq!(r.capacity(1_000_000), 3);
    assert_eq!(r.finish(), Err(DecodeError::TrailingBytes { count: 3 }));
}

#[test]
fn dynamic_values_round_trip_through_listed_classes_and_enums() {
    let l = linked(WALK);
    let value = Value::Map(vec![
        (
            Value::String("who".into()),
            Value::Instance {
                class: "Address".into(),
                fields: vec![
                    ("street".into(), Value::String("Main".into())),
                    ("zip".into(), Value::Int(7)),
                ],
            },
        ),
        (
            Value::String("c".into()),
            Value::Enum {
                name: "Color".into(),
                variant: "Green".into(),
            },
        ),
        (
            Value::String("xs".into()),
            Value::List(vec![Value::Null, Value::Float(2.5), Value::Bool(false)]),
        ),
    ]);
    let (bytes, error) = write(&l, |w| encode_dynamic(&value, w));
    assert_eq!(error, None);
    let mut r = Reader::new(&bytes, &l);
    assert_eq!(decode_dynamic(&mut r), Ok(value));
    assert_eq!(r.finish(), Ok(()));
}

#[test]
fn typed_fields_of_a_dynamic_value_are_checked() {
    let l = linked(WALK);
    // A literal field must hold its literal.
    let wrong_literal = Value::Instance {
        class: "Node".into(),
        fields: vec![
            ("kind".into(), Value::String("branch".into())),
            ("next".into(), Value::Null),
        ],
    };
    assert!(matches!(
        write(&l, |w| encode_dynamic(&wrong_literal, w)).1,
        Some(EncodeError::WrongValue { .. })
    ));
    // A field typed `Node` must hold a `Node`, not another class.
    let wrong_class = Value::Instance {
        class: "Node".into(),
        fields: vec![
            ("kind".into(), Value::String("leaf".into())),
            (
                "next".into(),
                Value::Instance {
                    class: "Address".into(),
                    fields: vec![],
                },
            ),
        ],
    };
    assert!(matches!(
        write(&l, |w| encode_dynamic(&wrong_class, w)).1,
        Some(EncodeError::WrongValue { .. })
    ));
    let fine = Value::Instance {
        class: "Node".into(),
        fields: vec![
            ("kind".into(), Value::String("leaf".into())),
            ("next".into(), Value::Null),
        ],
    };
    assert_eq!(write(&l, |w| encode_dynamic(&fine, w)).1, None);
}

#[test]
fn a_value_deeper_than_the_library_reads_is_too_deep_not_a_stack_overflow() {
    let l = linked(WALK);
    let mut deep = Value::Int(0);
    for _ in 0..100_000 {
        deep = Value::List(vec![deep]);
    }
    let (_, error) = write(&l, |w| encode_dynamic(&deep, w));
    assert_eq!(error, Some(EncodeError::TooDeep { limit: 256 }));
    // Dropping a 100,000-deep value recurses too; unwind it by hand.
    while let Value::List(mut items) = deep {
        deep = items.pop().unwrap_or(Value::Null);
    }
}

#[test]
fn shapes_match_with_literals_names_and_back_references() {
    assert_eq!(linked(WALK).link_errors_for_tests(), Vec::<String>::new());
}

#[test]
fn a_changed_literal_or_parameter_name_does_not_link() {
    let swapped = r#"(a:Node{kind:lit:"leaf",next:Node?},?pick:<lit:7|lit:"red">)->Node"#;
    let renamed = r#"(b:Node{kind:lit:"leaf",next:Node?},?pick:<lit:"red"|lit:7>)->Node"#;
    for shape in [swapped, renamed] {
        let errors = linked(shape).link_errors_for_tests();
        assert_eq!(errors.len(), 1, "{shape}");
        assert!(errors[0].contains("another signature"), "{errors:?}");
    }
}
