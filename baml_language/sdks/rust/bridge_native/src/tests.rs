//! Unit tests that need no library: the byte writer and reader, dynamic
//! values against a `describe` document, and the load-time linking and shape
//! check. Calls through a real library are covered end to end by
//! `baml_cli/tests/native_sdk_codegen.rs` and the `sdk_tests` fixtures.

use num_bigint::BigInt;
use serde_json::json;

use crate::{
    EncodeError, Value, decode_dynamic, encode_dynamic,
    error::DecodeError,
    library::{FunctionDecl, Linked, Program, TypeDecl},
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

const NODE: &str = r#"{kind:lit:"leaf",next:@Node?}"#;
const ADDRESS: &str = "{street:string,zip:int}";
const COLOR: &str = "#(Red,Green)";

fn linked_with(functions: Vec<(&'static str, &'static str)>, types: [&'static str; 3]) -> Linked {
    let functions: &'static [FunctionDecl] = Box::leak(
        functions
            .into_iter()
            .map(|(name, shape)| FunctionDecl { name, shape })
            .collect::<Vec<_>>()
            .into_boxed_slice(),
    );
    let types: &'static [TypeDecl] = Box::leak(Box::new([
        TypeDecl {
            name: "Node",
            shape: types[0],
        },
        TypeDecl {
            name: "Address",
            shape: types[1],
        },
        TypeDecl {
            name: "Color",
            shape: types[2],
        },
    ]));
    let program: &'static Program = Box::leak(Box::new(Program { functions, types }));
    Linked::new(program, &describe())
}

fn linked(shape: &'static str) -> Linked {
    linked_with(vec![("walk", shape)], [NODE, ADDRESS, COLOR])
}

const WALK: &str = r#"(a:@Node,?pick:<lit:"red"|lit:7>)->@Node"#;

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
    let swapped = r#"(a:@Node,?pick:<lit:7|lit:"red">)->@Node"#;
    let renamed = r#"(b:@Node,?pick:<lit:"red"|lit:7>)->@Node"#;
    for shape in [swapped, renamed] {
        let errors = linked(shape).link_errors_for_tests();
        assert_eq!(errors.len(), 1, "{shape}");
        assert!(errors[0].contains("another signature"), "{errors:?}");
    }
}

#[test]
fn a_changed_class_or_enum_disables_what_reaches_it_and_its_thrown_values() {
    // The library's `Address` has `zip` as an int; an SDK generated for a
    // float `zip`, and for `Color` with its variants reordered.
    let l = linked_with(
        vec![("walk", WALK)],
        [NODE, "{street:string,zip:float}", "#(Green,Red)"],
    );
    let errors = l.link_errors_for_tests();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors.iter().any(|e| e.contains("`Address` differs")),
        "{errors:?}"
    );
    // `walk` reaches neither, so it still links.
    assert!(!errors.iter().any(|e| e.contains("walk")), "{errors:?}");
    // A thrown `Address` (library id 1, SDK number 1) is an error, not a value.
    assert!(matches!(
        l.is_type(1, 1),
        Err(DecodeError::TypeMismatch { .. })
    ));
    assert_eq!(l.is_type(0, 0), Ok(true));
    assert_eq!(l.is_type(0, 1), Ok(false));
    // Sending one is refused too.
    let (_, error) = write(&l, |w| {
        w.type_id(1);
    });
    assert!(
        matches!(error, Some(EncodeError::TypeMismatch { .. })),
        "{error:?}"
    );
}

#[test]
fn a_function_that_reaches_a_changed_class_is_disabled() {
    let l = linked_with(
        vec![("walk", WALK)],
        [r#"{kind:lit:"leaf",next:@Node}"#, ADDRESS, COLOR],
    );
    let errors = l.link_errors_for_tests();
    assert!(
        errors.iter().any(|e| e.contains("`walk` cannot be called")),
        "{errors:?}"
    );
}

#[test]
fn shapes_parse_and_compare_modulo_union_nesting() {
    use crate::{check, value::DescribedTy};
    let l = linked(WALK);
    // The library nests a nullable member union; the SDK reads it flat.
    let lib = DescribedTy::parse(
        &json!({"kind": "optional", "of": {"kind": "union", "members": [
        {"kind": "union", "members": [{"kind": "int"}, {"kind": "string"}]},
        {"kind": "bool"}]}}),
    );
    let sdk = check::parse_function("(x:<int|string|bool>?)-><int|string|bool>?").unwrap();
    assert_eq!(check::same(&lib, &sdk.params[0].2, &l), Some(true));
    let flat = DescribedTy::parse(
        &json!({"kind": "optional", "of": {"kind": "union", "members": [
        {"kind": "int"}, {"kind": "string"}, {"kind": "bool"}]}}),
    );
    assert_eq!(check::same(&flat, &sdk.returns, &l), Some(false));
    let other = check::parse_function("(x:<int|bool>?)->null").unwrap();
    assert_eq!(check::same(&lib, &other.params[0].2, &l), None);
    assert_eq!(
        check::parse_type(r#"{a:lit:"x,|y",b:map<string,@Node[]>}"#),
        Some(check::TypeShape::Class(vec![
            ("a".into(), check::ShapeTy::Literal(r#""x,|y""#.into())),
            (
                "b".into(),
                check::ShapeTy::Map(
                    Box::new(check::ShapeTy::String),
                    Box::new(check::ShapeTy::List(Box::new(check::ShapeTy::Named(
                        "Node".into()
                    )))),
                )
            ),
        ]))
    );
}

#[test]
fn nested_union_bytes_are_rewritten_to_the_flat_layout() {
    use crate::{check, value::DescribedTy};
    let l = linked(WALK);
    let lib = DescribedTy::parse(
        &json!({"kind": "optional", "of": {"kind": "union", "members": [
        {"kind": "union", "members": [{"kind": "int"}, {"kind": "string"}]},
        {"kind": "bool"}]}}),
    );
    // present, member 0 (the nested union), its member 1 (string) "hi".
    let mut bytes = vec![1u8];
    bytes.extend_from_slice(&0u32.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&2u32.to_le_bytes());
    bytes.extend_from_slice(b"hi");
    let mut out = Vec::new();
    check::transcode(&lib, &mut Reader::new(&bytes, &l), &mut out, &l, 0).unwrap();
    // present, flat member 1 (string), "hi".
    let mut want = vec![1u8];
    want.extend_from_slice(&1u32.to_le_bytes());
    want.extend_from_slice(&2u32.to_le_bytes());
    want.extend_from_slice(b"hi");
    assert_eq!(out, want);
    // member 1 of the outer union (bool) is flat member 2.
    let mut bytes = vec![1u8];
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.push(1);
    let mut out = Vec::new();
    check::transcode(&lib, &mut Reader::new(&bytes, &l), &mut out, &l, 0).unwrap();
    let mut want = vec![1u8];
    want.extend_from_slice(&2u32.to_le_bytes());
    want.push(1);
    assert_eq!(out, want);
}

/// The reviewer's NC1 programs: the library's `Inner` has its fields
/// reordered and `Col` its variants; classes that only reach them, through a
/// field, a list, a map, an optional or another class, are unusable too.
#[test]
fn a_class_that_reaches_a_changed_class_or_enum_is_unusable() {
    let inner = |id: u32| json!({"kind": "class", "id": id, "name": "Inner"});
    let describe = json!({
        "format": 2,
        "functions": [],
        "types": [
            {"id": 0, "kind": "class", "name": "Inner", "qualified_name": "Inner", "fields": [
                {"name": "b", "type": {"kind": "int"}}, {"name": "a", "type": {"kind": "int"}}]},
            {"id": 1, "kind": "class", "name": "TE", "qualified_name": "TE", "fields": [
                {"name": "i", "type": inner(0)}]},
            {"id": 2, "kind": "class", "name": "TL", "qualified_name": "TL", "fields": [
                {"name": "l", "type": {"kind": "list", "of": inner(0)}},
                {"name": "m", "type": {"kind": "map", "key": {"kind": "string"}, "value": inner(0)}},
                {"name": "o", "type": {"kind": "optional", "of": inner(0)}}]},
            {"id": 3, "kind": "class", "name": "Wrap", "qualified_name": "Wrap", "fields": [
                {"name": "w", "type": {"kind": "class", "id": 1, "name": "TE"}}]},
            {"id": 4, "kind": "enum", "name": "Col", "qualified_name": "Col", "variants": ["Y", "X"]},
            {"id": 5, "kind": "class", "name": "TE2", "qualified_name": "TE2", "fields": [
                {"name": "c", "type": {"kind": "enum", "id": 4, "name": "Col"}}]},
            {"id": 6, "kind": "class", "name": "Fine", "qualified_name": "Fine", "fields": [
                {"name": "x", "type": {"kind": "int"}}]}
        ]
    });
    let types: &'static [TypeDecl] = Box::leak(Box::new([
        TypeDecl {
            name: "Inner",
            shape: "{a:int,b:int}",
        },
        TypeDecl {
            name: "TE",
            shape: "{i:@Inner}",
        },
        TypeDecl {
            name: "TL",
            shape: "{l:@Inner[],m:map<string,@Inner>,o:@Inner?}",
        },
        TypeDecl {
            name: "Wrap",
            shape: "{w:@TE}",
        },
        TypeDecl {
            name: "Col",
            shape: "#(X,Y)",
        },
        TypeDecl {
            name: "TE2",
            shape: "{c:@Col}",
        },
        TypeDecl {
            name: "Fine",
            shape: "{x:int}",
        },
    ]));
    let program: &'static Program = Box::leak(Box::new(Program {
        functions: &[],
        types,
    }));
    let l = Linked::new(program, &describe);
    for index in 0..6 {
        let id = u32::try_from(index).unwrap();
        assert!(
            matches!(l.is_type(id, index), Err(DecodeError::TypeMismatch { .. })),
            "type {index} must be refused"
        );
        let (_, error) = write(&l, |w| {
            w.type_id(index);
        });
        assert!(
            matches!(error, Some(EncodeError::TypeMismatch { .. })),
            "{error:?}"
        );
    }
    assert_eq!(l.is_type(6, 6), Ok(true));
    let te = l.type_error(1).unwrap();
    assert!(
        te.contains("`TE` holds a type") && te.contains("`Inner` differs"),
        "{te}"
    );
    let te2 = l.type_error(5).unwrap();
    assert!(te2.contains("`Col` differs"), "{te2}");
}
