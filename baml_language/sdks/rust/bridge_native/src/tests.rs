//! Unit tests that need no library: the byte writer and reader, dynamic
//! values against a `describe` document, and the load-time linking and shape
//! check. Calls through a real library are covered end to end by
//! `baml_cli/tests/native_sdk_codegen.rs` and the `sdk_tests` fixtures.

use std::sync::Arc;

use num_bigint::BigInt;
use serde_json::json;

use crate::{
    EncodeError, Value, decode_dynamic, encode_dynamic,
    error::DecodeError,
    library::{FunctionDecl, Linked, Program, TypeDecl},
    wire::{EncodeBuf, INLINE_CAP, Reader, Writer},
};

fn describe() -> serde_json::Value {
    json!({
        "format": 5,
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

fn linked_with(
    functions: Vec<(&'static str, &'static str)>,
    types: [&'static str; 3],
) -> Arc<Linked> {
    let functions: &'static [FunctionDecl] = Box::leak(
        functions
            .into_iter()
            .map(|(name, shape)| FunctionDecl {
                name,
                shape,
                local: true,
            })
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
    Arc::new(Linked::new(program, &describe(), None))
}

fn linked(shape: &'static str) -> Arc<Linked> {
    linked_with(vec![("walk", shape)], [NODE, ADDRESS, COLOR])
}

const WALK: &str = r#"(a:@Node,?pick:<lit:"red"|lit:7>)->@Node"#;

fn write(linked: &Arc<Linked>, f: impl FnOnce(&mut Writer<'_>)) -> (Vec<u8>, Option<EncodeError>) {
    let mut buf = EncodeBuf::new();
    let mut w = Writer::new(&mut buf, linked);
    f(&mut w);
    let error = w.finish_sent().err().map(|(e, _)| e);
    (buf.into_vec(), error)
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
fn shapes_parse_and_compare_exactly() {
    use crate::{check, value::DescribedTy};
    let l = linked(WALK);
    // Format 3: the library lists every union flat, as the SDK does.
    let flat = DescribedTy::parse(
        &json!({"kind": "optional", "of": {"kind": "union", "members": [
        {"kind": "int"}, {"kind": "string"}, {"kind": "bool"}]}}),
    );
    let sdk = check::parse_function("(x:<int|string|bool>?)-><int|string|bool>?").unwrap();
    assert!(check::same(&flat, &sdk.params[0].2, &l));
    assert!(check::same(&flat, &sdk.returns, &l));
    // A nested union is another type (no library writes one any more).
    let nested = DescribedTy::parse(
        &json!({"kind": "optional", "of": {"kind": "union", "members": [
        {"kind": "union", "members": [{"kind": "int"}, {"kind": "string"}]},
        {"kind": "bool"}]}}),
    );
    assert!(!check::same(&nested, &sdk.returns, &l));
    let other = check::parse_function("(x:<int|bool>?)->null").unwrap();
    assert!(!check::same(&flat, &other.params[0].2, &l));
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

/// The reviewer's NC1 programs: the library's `Inner` has its fields
/// reordered and `Col` its variants; classes that only reach them, through a
/// field, a list, a map, an optional or another class, are unusable too.
#[test]
fn a_class_that_reaches_a_changed_class_or_enum_is_unusable() {
    let inner = |id: u32| json!({"kind": "class", "id": id, "name": "Inner"});
    let describe = json!({
        "format": 5,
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
    let l = Arc::new(Linked::new(program, &describe, None));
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

/// A cancel token goes in the options block (`BAML_LIB_TARGET_OPTIONS`),
/// only to a library whose `describe` lists the `call_options` capability.
#[test]
fn a_cancel_token_is_sent_in_the_options_block_when_the_library_takes_it() {
    struct Token(crate::Handle);
    impl crate::CancelHandle for Token {
        fn cancel_handle(&self) -> &crate::Handle {
            &self.0
        }
    }
    let token = Token(crate::Handle::new(7, 0, None));
    let with_token = crate::CallOptions::new().cancel(&token);
    let program: &'static Program = Box::leak(Box::new(Program {
        functions: &[],
        types: &[],
    }));
    // No `call_options`: refused with a clear error; without a token the
    // call goes as before.
    let old = Arc::new(Linked::new(program, &describe(), None));
    let err = crate::library::apply_options(&old, &with_token, 0, |_| Ok(()))
        .err()
        .expect("a library without call_options refuses a cancel token");
    assert!(err.to_string().contains("call_options"), "{err}");
    let (kind, _) =
        crate::library::apply_options(&old, &crate::CallOptions::new(), 0, |_| Ok(())).unwrap();
    assert_eq!(kind, 0);
    // With it: the flag, then bit 0, one token, its handle, the arguments.
    let mut doc = describe();
    doc["capabilities"] = serde_json::json!(["call_options", "instantiate"]);
    let new = Arc::new(Linked::new(program, &doc, None));
    let (kind, encode) = crate::library::apply_options(&new, &with_token, 1, |w| {
        w.u8(0xAA);
        Ok(())
    })
    .unwrap();
    assert_eq!(kind, 0x101);
    let mut bytes = EncodeBuf::new();
    let mut w = crate::wire::Writer::new(&mut bytes, &new);
    encode(&mut w).unwrap();
    drop(w);
    assert_eq!(
        bytes.as_slice(),
        &[1, 0, 0, 0, 1, 0, 0, 0, 7, 0, 0, 0, 0, 0, 0, 0, 0xAA],
        "options block"
    );
}

#[test]
fn a_projection_matches_the_templates_erased() {
    use crate::{check, value::DescribedTy};
    let l = linked(WALK);
    // `take_pair<T extends Source>(source: T, item: T.Item) -> T.Item[]`: the
    // template describes `T` by position and `T.Item` as `erased`.
    let sdk = check::parse_function("(source:$0,item:$0.Item)->$0.Item[]").unwrap();
    assert_eq!(
        sdk.params[1].2,
        check::ShapeTy::Projection(0, "Item".to_string())
    );
    let param = DescribedTy::parse(&json!({"kind": "erased", "type_param": 0}));
    let erased = DescribedTy::parse(&json!({"kind": "erased"}));
    let erased_list = DescribedTy::parse(&json!({"kind": "list", "of": {"kind": "erased"}}));
    assert!(check::same(&param, &sdk.params[0].2, &l));
    assert!(check::same(&erased, &sdk.params[1].2, &l));
    assert!(check::same(&erased_list, &sdk.returns, &l));
    // A projection is not the type parameter, nor `unknown`.
    assert!(!check::same(&param, &sdk.params[1].2, &l));
    let unknown = DescribedTy::parse(&json!({"kind": "unknown"}));
    assert!(!check::same(&unknown, &sdk.params[1].2, &l));
}

#[test]
fn a_generic_union_is_laid_out_per_instantiation() {
    use crate::UnionLayout;
    let string = json!({"kind": "string"});
    // `T | string` (arms in variant order `String`, `T`; written `T` first).
    let layout =
        |t: serde_json::Value| UnionLayout::of("StringOrT", &[string.clone(), t], &[1, 0]).unwrap();
    // T = int: two members, canonical numbers (`int` 0, `string` 1).
    let l = layout(json!({"kind": "int"}));
    assert!(!l.nullable() && !l.single());
    assert_eq!((l.number(0), l.number(1)), (1, 0));
    assert_eq!(l.arm("StringOrT", 0).unwrap(), 1);
    assert_eq!(l.arm("StringOrT", 1).unwrap(), 0);
    // T = string: one member, no number; read back as the first arm written.
    let l = layout(string.clone());
    assert!(l.single() && !l.nullable());
    assert_eq!(l.arm("StringOrT", 0).unwrap(), 1);
    // T = int?: nullable, `int` the member, null the T arm's own.
    let l = layout(json!({"kind": "optional", "of": {"kind": "int"}}));
    assert!(l.nullable() && !l.single() && l.optional(1) && !l.optional(0));
    assert_eq!(l.null_arm(), 1);
    assert_eq!((l.number(0), l.number(1)), (1, 0));
    // A union, `unknown` or a nested optional stands for several members.
    for t in [
        json!({"kind": "union", "members": [{"kind": "int"}, {"kind": "bool"}]}),
        json!({"kind": "unknown"}),
        json!({"kind": "optional", "of": {"kind": "optional", "of": {"kind": "int"}}}),
    ] {
        assert!(UnionLayout::of("StringOrT", &[string.clone(), t], &[1, 0]).is_err());
    }
}

#[test]
fn a_host_value_sent_twice_in_one_call_is_one_token() {
    let l = linked(WALK);
    let mut buf = EncodeBuf::new();
    let sent = crate::HostValue::new(3_i32);
    let other = crate::HostValue::new(3_i32);
    {
        let mut w = Writer::new(&mut buf, &l);
        sent.send(&mut w);
        sent.clone().send(&mut w);
        other.send(&mut w);
        let _ = w.finish_sent();
    }
    // Three times tag 17 and a u64 token.
    assert_eq!(buf.len(), 27);
    let token = |i: usize| u64::from_le_bytes(buf[i * 9 + 1..i * 9 + 9].try_into().unwrap());
    assert_eq!(token(0), token(1));
    assert_ne!(token(0), token(2));
}

#[test]
fn a_function_field_matches_the_librarys_bare_function() {
    use crate::{check, value::DescribedTy};
    let l = linked(WALK);
    let shape = check::parse_type(
        "{label:string,scale:fn(int)->int^{never},describe:fn(int)->string^{never}?}",
    );
    let Some(check::TypeShape::Class(fields)) = shape else {
        panic!("{shape:?}");
    };
    let bare = DescribedTy::parse(&json!({"kind": "function", "signature": {}}));
    let optional = DescribedTy::parse(&json!({"kind": "optional", "of": {"kind": "function"}}));
    assert!(
        check::same(&bare, &fields[1].1, &l),
        "{bare:?} {:?}",
        fields[1].1
    );
    assert!(
        check::same(&optional, &fields[2].1, &l),
        "{optional:?} {:?}",
        fields[2].1
    );
}

#[test]
fn function_throws_shape_distinguishes_throws_suffixes_from_function_suffixes() {
    use crate::{check, value::DescribedTy};
    let l = linked(WALK);

    let throws_list = check::parse_ty("fn()->int^{string[]}").expect("parse throws list");
    let lib_throws_list = DescribedTy::parse(&json!({
        "kind": "function",
        "params": [],
        "returns": {"kind": "int"},
        "throws": {"kind": "list", "of": {"kind": "string"}}
    }));
    assert!(check::same(&lib_throws_list, &throws_list, &l));

    let throws_opt = check::parse_ty("fn()->int^{string?}").expect("parse throws opt");
    let lib_throws_opt = DescribedTy::parse(&json!({
        "kind": "function",
        "params": [],
        "returns": {"kind": "int"},
        "throws": {"kind": "optional", "of": {"kind": "string"}}
    }));
    assert!(check::same(&lib_throws_opt, &throws_opt, &l));

    let opt_fn = check::parse_ty("fn()->int^{never}?").expect("parse opt fn");
    let lib_opt_fn = DescribedTy::parse(&json!({
        "kind": "optional",
        "of": {
            "kind": "function",
            "params": [],
            "returns": {"kind": "int"},
            "throws": {"kind": "never"}
        }
    }));
    assert!(check::same(&lib_opt_fn, &opt_fn, &l));
    assert!(!check::same(&lib_throws_opt, &opt_fn, &l));
    assert!(!check::same(&lib_opt_fn, &throws_opt, &l));

    let opt_fn_throwing_opt =
        check::parse_ty("fn()->int^{string?}?").expect("parse opt fn throwing opt");
    let lib_opt_fn_throwing_opt = DescribedTy::parse(&json!({
        "kind": "optional",
        "of": {
            "kind": "function",
            "params": [],
            "returns": {"kind": "int"},
            "throws": {"kind": "optional", "of": {"kind": "string"}}
        }
    }));
    assert!(check::same(
        &lib_opt_fn_throwing_opt,
        &opt_fn_throwing_opt,
        &l
    ));
}

#[test]
fn handles_in_two_wire_positions_keep_separate_owners_across_passes() {
    use std::{cell::RefCell, collections::HashMap};

    let l = linked(WALK);
    let mut bytes = Vec::new();
    // Two handle occurrences with the exact same handle id (42) at offsets 0 and 8.
    bytes.extend_from_slice(&42u64.to_le_bytes());
    bytes.extend_from_slice(&42u64.to_le_bytes());

    let shared = RefCell::new(HashMap::new());
    let mut r1 = Reader::new(&bytes, &l).with_handles(&shared);
    let h1_a = r1.handle().unwrap();
    let h1_b = r1.handle().unwrap();
    let mut r2 = Reader::new(&bytes, &l).with_handles(&shared);
    let h2_a = r2.handle().unwrap();
    let h2_b = r2.handle().unwrap();

    // Two distinct wire occurrences get two distinct entries in the shared cache,
    // and each pass shares the owner for its corresponding position.
    assert_eq!(shared.borrow().len(), 2);
    assert_eq!(h1_a, h2_a);
    assert_eq!(h1_b, h2_b);
    // Dropping h1_a + h2_a leaves the cache holding 1 ref; h1_a and h1_b have
    // independent `Arc<HandleInner>` owners.
    assert_eq!(h1_a.id(), 42);
    assert_eq!(h1_b.id(), 42);
}

#[test]
fn retire_generation_clears_target_generation_and_respects_other_libs_and_windows() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct Flag(Arc<AtomicBool>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    let l = linked(WALK);
    let gen_a1 = crate::host::Generation {
        load: 0xA001,
        generation: Some(1),
    };
    let gen_b1 = crate::host::Generation {
        load: 0xB002,
        generation: Some(1),
    };

    let dropped_a = Arc::new(AtomicBool::new(false));
    let dropped_b = Arc::new(AtomicBool::new(false));
    let guard_a = Flag(Arc::clone(&dropped_a));
    let guard_b = Flag(Arc::clone(&dropped_b));

    let id_a = crate::host::register(
        Box::new(move |_, _| {
            let _ = &guard_a;
            Err("a".to_string())
        }),
        &l,
        gen_a1,
    );
    let id_b = crate::host::register(
        Box::new(move |_, _| {
            let _ = &guard_b;
            Err("b".to_string())
        }),
        &l,
        gen_b1,
    );

    let hv_dropped = Arc::new(AtomicBool::new(false));
    let hv = crate::HostValue::new(Flag(Arc::clone(&hv_dropped)));
    let mut buf = EncodeBuf::new();
    let token = {
        let mut w = Writer::new(&mut buf, &l);
        hv.send(&mut w);
        let sent = w.finish_sent().ok().expect("encode host value");
        let (tok, owner) = sent.tokens[0];
        assert_eq!(owner.load, 0);
        tok
    };
    // Drop our local clone so the registry holds the last strong reference.
    drop(hv);

    // Open a decode window before retiring generation 0 (the unit-test Linked's owner).
    let win = crate::host::Window::open();
    crate::host::retire_generation(crate::host::Generation {
        load: 0,
        generation: None,
    });
    // Still decodable and not dropped while the decode window is open!
    assert!(crate::HostValue::from_token(token).is_ok());
    assert!(!hv_dropped.load(Ordering::SeqCst));
    drop(win);
    assert!(hv_dropped.load(Ordering::SeqCst));

    // Retiring gen_a1 drops id_a's closure but keeps id_b alive.
    crate::host::retire_generation(gen_a1);
    assert!(crate::host::linked_of(id_a).is_none());
    assert!(crate::host::linked_of(id_b).is_some());
    assert!(dropped_a.load(Ordering::SeqCst));
    assert!(!dropped_b.load(Ordering::SeqCst));

    // Clean up gen_b1.
    crate::host::retire_generation(gen_b1);
    assert!(crate::host::linked_of(id_b).is_none());
    assert!(dropped_b.load(Ordering::SeqCst));
}

#[test]
fn tuples_through_arity_32_implement_baml_value() {
    fn assert_baml_value<T: crate::BamlValue>() {}
    assert_baml_value::<(i64, i64, i64, i64, i64, i64, i64, i64, i64)>();
    assert_baml_value::<(
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    )>();

    let l = linked(WALK);
    let t9 = (1i64, 2, 3, 4, 5, 6, 7, 8, 9);
    let mut buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut buf, &l);
        <(_, _, _, _, _, _, _, _, _) as crate::codec::Encode>::encode(&t9, &mut w);
        assert!(w.finish_sent().is_ok());
    }
    let mut r = Reader::new(&buf, &l);
    let got: (i64, i64, i64, i64, i64, i64, i64, i64, i64) =
        crate::codec::Decode::decode(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(got, t9);
}

#[test]
fn generic_field_substitution_normalizes_and_round_trips() {
    let doc = json!({
        "format": 5,
        "functions": [],
        "types": [
            {
                "id": 0, "kind": "class", "name": "OptBox", "qualified_name": "OptBox",
                "fields": [
                    {"name": "value", "type": {"kind": "optional", "of": {"kind": "erased", "type_param": 0}}}
                ]
            },
            {
                "id": 1, "kind": "class", "name": "Envelope", "qualified_name": "Envelope",
                "fields": [
                    {"name": "item", "type": {"kind": "class", "id": 0, "args": [{"kind": "optional", "of": {"kind": "int"}}]}}
                ]
            },
            {
                "id": 2, "kind": "class", "name": "PlainBox", "qualified_name": "PlainBox",
                "fields": [
                    {"name": "value", "type": {"kind": "erased", "type_param": 0}}
                ]
            }
        ]
    });
    let program: &'static Program = Box::leak(Box::new(Program {
        functions: &[],
        types: &[],
    }));
    let l = Arc::new(Linked::new(program, &doc, None));

    // Comment [9] + [11]: Envelope { item: OptBox<int?> { value: 7 } }
    // OptBox<int?>.value normalizes Optional(Optional(Int)) -> Optional(Int) (1 presence byte).
    let env = Value::Instance {
        class: "Envelope".to_string(),
        fields: vec![(
            "item".to_string(),
            Value::Instance {
                class: "OptBox".to_string(),
                fields: vec![("value".to_string(), Value::Int(7))],
            },
        )],
    };
    let mut buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut buf, &l);
        encode_dynamic(&env, &mut w);
        assert!(w.finish_sent().is_ok());
    }
    // Tag INSTANCE(10) + u32(1) + 1 presence byte (1) + i64(7) = 1 + 4 + 1 + 8 = 14 bytes!
    assert_eq!(buf.len(), 14);
    let mut r = Reader::new(&buf, &l);
    assert_eq!(decode_dynamic(&mut r).unwrap(), env);
    r.finish().unwrap();

    // Comment [10]: Self-described tag-10 PlainBox { value: 7 } decodes its erased
    // TypeParam field dynamically, while sending a top-level generic instance without
    // type arguments is still refused.
    let mut erased_bytes = Vec::new();
    erased_bytes.push(crate::tag::INSTANCE);
    erased_bytes.extend_from_slice(&2u32.to_le_bytes());
    erased_bytes.push(crate::tag::INT);
    erased_bytes.extend_from_slice(&7i64.to_le_bytes());
    let mut r = Reader::new(&erased_bytes, &l);
    let decoded = decode_dynamic(&mut r).unwrap();
    r.finish().unwrap();
    assert_eq!(
        decoded,
        Value::Instance {
            class: "PlainBox".to_string(),
            fields: vec![("value".to_string(), Value::Int(7))],
        }
    );

    let mut out = EncodeBuf::new();
    let mut w = Writer::new(&mut out, &l);
    encode_dynamic(&decoded, &mut w);
    assert!(matches!(
        w.finish_sent(),
        Err((EncodeError::WrongValue { .. }, _))
    ));
}

#[test]
fn encode_buf_stays_inline_up_to_cap_and_spills_cleanly() {
    let mut buf = EncodeBuf::new();
    assert!(buf.is_inline());

    // Fill exactly to INLINE_CAP without spilling to the heap.
    let exact = vec![0xABu8; INLINE_CAP];
    buf.extend_from_slice(&exact);
    assert!(buf.is_inline());
    assert_eq!(buf.as_slice(), exact.as_slice());

    // Inline splice: shrink, replace, and insert while staying within INLINE_CAP.
    buf.splice(4, 10, &[1, 2, 3]);
    assert!(buf.is_inline());
    assert_eq!(buf.len(), INLINE_CAP - 7);
    assert_eq!(&buf.as_slice()[..7], &[0xAB, 0xAB, 0xAB, 0xAB, 1, 2, 3]);

    // Splice that pushes past INLINE_CAP promotes to Heap cleanly.
    let spill = [9u8; 16];
    buf.splice(4, 0, &spill);
    assert!(!buf.is_inline());
    assert_eq!(buf.len(), INLINE_CAP - 7 + 16);
    assert_eq!(&buf.as_slice()[..4], &[0xAB; 4]);
    assert_eq!(&buf.as_slice()[4..20], &spill);
    assert_eq!(&buf.as_slice()[20..23], &[1, 2, 3]);
    assert_eq!(&buf.as_slice()[23..], &vec![0xABu8; INLINE_CAP - 14][..]);

    // Push spillover from a fresh inline buffer.
    let mut push_buf = EncodeBuf::new();
    for i in 0..INLINE_CAP {
        push_buf.push(u8::try_from(i & 0xFF).unwrap());
    }
    assert!(push_buf.is_inline());
    push_buf.push(0xFE);
    assert!(!push_buf.is_inline());
    assert_eq!(push_buf.len(), INLINE_CAP + 1);
    assert_eq!(push_buf.as_slice()[INLINE_CAP], 0xFE);
}

#[test]
fn bulk_scalar_vecs_round_trip_and_validate_bounds() {
    use crate::codec::{Decode, Encode};

    let l = linked(WALK);

    // Small lists stay inline in EncodeBuf.
    let small_ints = vec![-100i64, 0, 42, i64::MIN, i64::MAX];
    let small_floats = vec![-0.0f64, 0.0, 1.5, f64::INFINITY, f64::NEG_INFINITY];
    let small_bools = vec![true, false, true, true, false];

    let mut small_buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut small_buf, &l);
        small_ints.encode(&mut w);
        small_floats.encode(&mut w);
        small_bools.encode(&mut w);
        assert!(w.finish_sent().is_ok());
    }
    assert!(small_buf.is_inline());

    let mut r = Reader::new(&small_buf, &l);
    assert_eq!(Vec::<i64>::decode(&mut r), Ok(small_ints));
    let got_floats = Vec::<f64>::decode(&mut r).unwrap();
    assert_eq!(got_floats.len(), small_floats.len());
    for (a, b) in got_floats.iter().zip(&small_floats) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
    assert_eq!(Vec::<bool>::decode(&mut r), Ok(small_bools));
    assert_eq!(r.finish(), Ok(()));

    // Large lists spill to heap and round-trip identically (including NaN bits and empty lists).
    let large_ints: Vec<i64> = (-200..200).map(|i| i * 1_000_003).collect();
    let large_floats: Vec<f64> = (0..100)
        .map(|i| {
            if i == 50 {
                f64::NAN
            } else {
                f64::from(i) * 0.25
            }
        })
        .collect();
    let large_bools: Vec<bool> = (0..400).map(|i| i % 3 == 0).collect();

    let mut big_buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut big_buf, &l);
        Vec::<i64>::new().encode(&mut w);
        large_ints.encode(&mut w);
        large_floats.encode(&mut w);
        large_bools.encode(&mut w);
        assert!(w.finish_sent().is_ok());
    }
    assert!(!big_buf.is_inline());

    let mut r = Reader::new(&big_buf, &l);
    assert_eq!(Vec::<i64>::decode(&mut r), Ok(vec![]));
    assert_eq!(Vec::<i64>::decode(&mut r), Ok(large_ints));
    let got_large_floats = Vec::<f64>::decode(&mut r).unwrap();
    assert_eq!(got_large_floats.len(), large_floats.len());
    for (a, b) in got_large_floats.iter().zip(&large_floats) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
    assert_eq!(Vec::<bool>::decode(&mut r), Ok(large_bools));
    assert_eq!(r.finish(), Ok(()));

    // Error paths: invalid bool byte and truncated payload / huge count.
    let mut bad_bool = Reader::new(&[3, 0, 0, 0, 0, 1, 7], &l);
    assert_eq!(
        bad_bool.bool_vec(),
        Err(DecodeError::InvalidBool { byte: 7 })
    );

    let mut truncated_ints = Reader::new(&[2, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9], &l);
    assert_eq!(truncated_ints.i64_vec(), Err(DecodeError::Truncated));

    let mut overflow_ints = Reader::new(&[0xFF, 0xFF, 0xFF, 0xFF], &l);
    assert_eq!(overflow_ints.i64_vec(), Err(DecodeError::Truncated));
}
