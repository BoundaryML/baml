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
        "format": 7,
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
fn flat_dynamic_scalars_enums_and_panic_records_round_trip() {
    let l = linked(WALK);
    let values = vec![
        Value::Null,
        Value::Bool(true),
        Value::Int(-42),
        Value::Float(2.5),
        Value::String("hello".into()),
        Value::Bytes(vec![1, 2, 3]),
        Value::BigInt(BigInt::from(1u8) << 80u32),
        Value::Enum {
            name: "Color".into(),
            variant: "Green".into(),
        },
        Value::Enum {
            name: "Unlisted".into(),
            variant: "Foo".into(),
        },
    ];
    for value in values {
        let (bytes, error) = write(&l, |w| encode_dynamic(&value, w));
        assert_eq!(error, None);
        let mut r = Reader::new(&bytes, &l);
        assert_eq!(decode_dynamic(&mut r), Ok(value));
        assert_eq!(r.finish(), Ok(()));
    }

    // PANIC_RECORD decodes into Value::Instance for error reporting.
    let mut panic_bytes = Vec::new();
    panic_bytes.push(crate::tag::PANIC_RECORD);
    let cls = b"baml.panics.DivisionByZero";
    panic_bytes.extend_from_slice(&u32::try_from(cls.len()).unwrap().to_le_bytes());
    panic_bytes.extend_from_slice(cls);
    panic_bytes.extend_from_slice(&1u32.to_le_bytes());
    let fname = b"message";
    panic_bytes.extend_from_slice(&u32::try_from(fname.len()).unwrap().to_le_bytes());
    panic_bytes.extend_from_slice(fname);
    panic_bytes.push(crate::tag::STRING);
    let msg = b"divide by zero";
    panic_bytes.extend_from_slice(&u32::try_from(msg.len()).unwrap().to_le_bytes());
    panic_bytes.extend_from_slice(msg);
    let mut r = Reader::new(&panic_bytes, &l);
    let got = decode_dynamic(&mut r).unwrap();
    assert_eq!(got.class_name(), Some("baml.panics.DivisionByZero"));
    assert_eq!(got.message(), "divide by zero");
    assert_eq!(r.finish(), Ok(()));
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
    assert_baml_value::<crate::TupleRef<(i64, i64, i64, i64, i64, i64, i64, i64, i64)>>();
    assert_baml_value::<
        crate::TupleRef<(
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
        )>,
    >();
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
fn bulk_scalar_slices_round_trip_and_validate_bounds() {
    let l = linked(WALK);

    // Small lists stay inline in EncodeBuf.
    let small_ints = vec![-100i64, 0, 42, i64::MIN, i64::MAX];
    let small_floats = vec![-0.0f64, 0.0, 1.5, f64::INFINITY, f64::NEG_INFINITY];
    let small_bools = vec![true, false, true, true, false];

    let mut small_buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut small_buf, &l);
        w.i64_slice(&small_ints);
        w.f64_slice(&small_floats);
        w.bool_slice(&small_bools);
        assert!(w.finish_sent().is_ok());
    }
    assert!(small_buf.is_inline());

    let mut r = Reader::new(&small_buf, &l);
    assert_eq!(r.i64_vec(), Ok(small_ints));
    let got_floats = r.f64_vec().unwrap();
    assert_eq!(got_floats.len(), small_floats.len());
    for (a, b) in got_floats.iter().zip(&small_floats) {
        assert_eq!(a.to_bits(), b.to_bits());
    }
    assert_eq!(r.bool_vec(), Ok(small_bools));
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

#[test]
fn realized_type_cache_invalidates_dynamic_entries_on_generation_bump() {
    use crate::realized_ty::{RealizedTy, WireHead};

    let l = linked(WALK);
    // Start in runtime generation 1 and cache a dynamic rtid (100) plus a
    // nominal entry override for type_id 0 with a runtime type_tag.
    l.set_test_generation_for_tests(Some(1));
    l.cache_realized_type_for_tests(100, RealizedTy::List(Box::new(RealizedTy::Int)));
    l.cache_realized_type_for_tests(
        0,
        RealizedTy::Class(WireHead::new(777, Some(0), "Node"), Box::new([])),
    );

    assert_eq!(
        *l.resolve_realized_type(1, 100).expect("gen 1 cache hit"),
        RealizedTy::List(Box::new(RealizedTy::Int))
    );
    assert_eq!(l.wire_head(0).type_tag, 777);

    // Bump to runtime generation 2 (simulating shutdown + restart where the
    // interner re-assigns dynamic rtids from scratch).
    l.set_test_generation_for_tests(Some(2));
    assert!(
        l.resolve_realized_type(1, 100).is_err(),
        "stale gen-1 dynamic rtid must not be returned in gen 2"
    );
    assert_eq!(
        l.wire_head(0).type_tag,
        0,
        "stale gen-1 wire_head must not be returned in gen 2"
    );

    // Caching a different RealizedTy under the reused rtid 100 in gen 2 resets
    // old entries and serves the gen-2 type cleanly while preserving static
    // nominal fallback entries.
    l.cache_realized_type_for_tests(100, RealizedTy::List(Box::new(RealizedTy::String)));
    assert_eq!(
        *l.resolve_realized_type(1, 100).expect("gen 2 cache hit"),
        RealizedTy::List(Box::new(RealizedTy::String))
    );
    assert_eq!(
        *l.resolve_realized_type(1, 1)
            .expect("nominal fallback preserved after gen bump"),
        RealizedTy::Class(WireHead::new(0, Some(1), "Address"), Box::new([]))
    );
}

#[test]
fn encode_dynamic_rejects_deeply_nested_values_with_too_deep() {
    use crate::wire::MAX_DEPTH;

    let l = linked(WALK);
    let check_too_deep = |val: &Value, pre_enter: bool| {
        let mut buf = EncodeBuf::new();
        let mut w = Writer::new(&mut buf, &l);
        if pre_enter {
            assert!(w.enter());
        }
        encode_dynamic(val, &mut w);
        let err = w
            .finish_sent()
            .err()
            .expect("deeply nested Value must fail with TooDeep")
            .0;
        assert_eq!(err, EncodeError::TooDeep { limit: MAX_DEPTH });
    };

    // Nested Value::List deeper than MAX_DEPTH (257 levels).
    let mut deep_list = Value::Int(1);
    for _ in 0..=MAX_DEPTH {
        deep_list = Value::List(vec![deep_list]);
    }
    check_too_deep(&deep_list, false);

    // Nested Value::Tuple deeper than MAX_DEPTH (257 levels).
    let mut deep_tuple = Value::Int(1);
    for _ in 0..=MAX_DEPTH {
        deep_tuple = Value::Tuple(vec![deep_tuple]);
    }
    check_too_deep(&deep_tuple, false);

    // Nested Value::Map (both value and key paths) deeper than MAX_DEPTH.
    let mut deep_map_val = Value::Int(1);
    for _ in 0..=MAX_DEPTH {
        deep_map_val = Value::Map(vec![(Value::String("k".to_string()), deep_map_val)]);
    }
    check_too_deep(&deep_map_val, false);

    let mut deep_map_key = Value::Int(1);
    for _ in 0..=MAX_DEPTH {
        deep_map_key = Value::Map(vec![(deep_map_key, Value::Null)]);
    }
    check_too_deep(&deep_map_key, false);

    // Nested Value::Instance deeper than MAX_DEPTH.
    let mut deep_instance = Value::Null;
    for _ in 0..=MAX_DEPTH {
        deep_instance = Value::Instance {
            class: "Node".to_string(),
            fields: vec![("next".to_string(), deep_instance)],
        };
    }
    check_too_deep(&deep_instance, false);

    // Exactly MAX_DEPTH nested inside an already-entered Writer (total depth MAX_DEPTH + 1).
    let mut exact_max_list = Value::Int(1);
    for _ in 0..MAX_DEPTH {
        exact_max_list = Value::List(vec![exact_max_list]);
    }
    check_too_deep(&exact_max_list, true);
}

#[test]
fn generic_union_exact_leaf_dispatch_preserves_int_over_float_widening() {
    use crate::codec::{BamlType, FromDynamic};

    // Mirrors the generated two-pass dispatch of `T | float`:
    // Pass 1 checks exact leaf tag matches (`f64` only on `FLOAT`, `T` via
    // `T::matches_exact_leaf_tag`), Pass 2 checks widening/catch-all matches
    // (`f64` on `INT`, `T` via `!matches_exact_leaf_tag && matches_leaf_tag`).
    #[derive(Debug, PartialEq)]
    enum FloatOrT<T> {
        Float(f64),
        T(T),
    }

    fn decode_float_or_t<T: BamlType + FromDynamic>(
        r: &mut Reader<'_>,
    ) -> Result<Option<FloatOrT<T>>, DecodeError> {
        let start = r.position();
        let t = r.u8()?;
        // Pass 1: exact leaf matches.
        if t == crate::tag::FLOAT {
            r.seek(start);
            if let Some(v) = <f64 as FromDynamic>::from_dynamic(r)? {
                return Ok(Some(FloatOrT::Float(v)));
            }
        }
        if T::matches_exact_leaf_tag(t) {
            r.seek(start);
            if let Some(v) = T::from_dynamic(r)? {
                return Ok(Some(FloatOrT::T(v)));
            }
        }
        // Pass 2: widening (`float` accepting `INT`) and catch-all `T`.
        if t == crate::tag::INT {
            r.seek(start);
            if let Some(v) = <f64 as FromDynamic>::from_dynamic(r)? {
                return Ok(Some(FloatOrT::Float(v)));
            }
        }
        if !T::matches_exact_leaf_tag(t) && T::matches_leaf_tag(t) {
            r.seek(start);
            if let Some(v) = T::from_dynamic(r)? {
                return Ok(Some(FloatOrT::T(v)));
            }
        }
        r.seek(start);
        Ok(None)
    }

    // Verify `matches_exact_leaf_tag` trait semantics directly.
    assert!(i64::matches_exact_leaf_tag(crate::tag::INT));
    assert!(!f64::matches_exact_leaf_tag(crate::tag::INT));
    assert!(f64::matches_exact_leaf_tag(crate::tag::FLOAT));
    assert!(!BigInt::matches_exact_leaf_tag(crate::tag::INT));
    assert!(BigInt::matches_exact_leaf_tag(crate::tag::BIGINT));
    assert!(!Value::matches_exact_leaf_tag(crate::tag::INT));
    assert!(!serde_json::Value::matches_exact_leaf_tag(crate::tag::INT));
    assert!(Option::<i64>::matches_exact_leaf_tag(crate::tag::INT));
    assert!(!Option::<f64>::matches_exact_leaf_tag(crate::tag::INT));
    assert!(!Option::<Value>::matches_exact_leaf_tag(crate::tag::INT));

    let l = linked(WALK);
    let big_int: i64 = 9_007_199_254_740_993; // 2^53 + 1 (not exactly representable as f64)
    let mut int_buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut int_buf, &l);
        w.slot_int(big_int);
        assert!(w.finish_sent().is_ok());
    }
    let mut float_buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut float_buf, &l);
        w.slot_float(3.5);
        assert!(w.finish_sent().is_ok());
    }
    let mut str_buf = EncodeBuf::new();
    {
        let mut w = Writer::new(&mut str_buf, &l);
        w.slot_string("hello");
        assert!(w.finish_sent().is_ok());
    }

    // T = i64: INT slot (> 2^53) decodes losslessly as T(i64), not widened Float(f64).
    let mut r = Reader::new(&int_buf, &l);
    assert_eq!(
        decode_float_or_t::<i64>(&mut r),
        Ok(Some(FloatOrT::T(big_int)))
    );
    assert_eq!(r.finish(), Ok(()));

    // T = i64: FLOAT slot still decodes as Float(3.5).
    let mut r = Reader::new(&float_buf, &l);
    assert_eq!(
        decode_float_or_t::<i64>(&mut r),
        Ok(Some(FloatOrT::Float(3.5)))
    );
    assert_eq!(r.finish(), Ok(()));

    // T = String: INT slot widens to Float; STRING slot decodes as T("hello").
    let mut r = Reader::new(&int_buf, &l);
    #[allow(clippy::cast_precision_loss)]
    let expected_widened = big_int as f64;
    assert_eq!(
        decode_float_or_t::<String>(&mut r),
        Ok(Some(FloatOrT::Float(expected_widened)))
    );
    let mut r = Reader::new(&str_buf, &l);
    assert_eq!(
        decode_float_or_t::<String>(&mut r),
        Ok(Some(FloatOrT::T("hello".to_string())))
    );

    // T = Value (catch-all): INT widens to Float rather than being swallowed by Value,
    // while STRING falls through to Value.
    let mut r = Reader::new(&int_buf, &l);
    assert_eq!(
        decode_float_or_t::<Value>(&mut r),
        Ok(Some(FloatOrT::Float(expected_widened)))
    );
    let mut r = Reader::new(&str_buf, &l);
    assert_eq!(
        decode_float_or_t::<Value>(&mut r),
        Ok(Some(FloatOrT::T(Value::String("hello".to_string()))))
    );

    // T = Json (catch-all): INT widens to Float, STRING falls through to Json::String.
    let mut r = Reader::new(&int_buf, &l);
    assert_eq!(
        decode_float_or_t::<serde_json::Value>(&mut r),
        Ok(Some(FloatOrT::Float(expected_widened)))
    );
    let mut r = Reader::new(&str_buf, &l);
    assert_eq!(
        decode_float_or_t::<serde_json::Value>(&mut r),
        Ok(Some(FloatOrT::T(json!("hello"))))
    );
}

#[test]
fn decode_batch_releases_unadopted_handles_on_failure_and_preserves_adopted() {
    use std::sync::Mutex;

    use crate::{Handle, codec::Decode, error::Error, tag, wire};

    static RELEASED: Mutex<Vec<u64>> = Mutex::new(Vec::new());

    #[allow(unsafe_code)]
    unsafe extern "C" fn mock_release(id: u64) -> i32 {
        RELEASED.lock().unwrap().push(id);
        0
    }

    fn push_ref_handle(buf: &mut Vec<u8>, hid: u64, kind: u8) {
        buf.push(tag::REF_HANDLE);
        buf.extend_from_slice(&hid.to_le_bytes());
        buf.push(kind);
        buf.extend_from_slice(&0u32.to_le_bytes());
    }

    fn push_string(buf: &mut Vec<u8>, s: &str) {
        buf.push(tag::STRING);
        buf.extend_from_slice(&u32::try_from(s.len()).unwrap().to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    let linked = linked(r#"{"format": 7, "functions": [], "types": []}"#);
    linked.set_test_field_get_hooks_for_tests(None, Some(mock_release));

    // 1. List slice batch [101, 102, 101]: first handle rejected before adoption.
    // Every occurrence (including duplicate ID 101) must be released once.
    RELEASED.lock().unwrap().clear();
    let mut list_buf = Vec::new();
    list_buf.extend_from_slice(&3u32.to_le_bytes());
    push_ref_handle(&mut list_buf, 101, 1);
    push_ref_handle(&mut list_buf, 102, 1);
    push_ref_handle(&mut list_buf, 101, 1);

    let err: Result<Vec<String>, Error> = wire::decode_batch(&list_buf, &linked, 1, |r, count| {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            out.push(String::decode(r)?);
        }
        Ok(out)
    });
    assert!(err.is_err());
    assert_eq!(*RELEASED.lock().unwrap(), vec![101, 102, 101]);

    // 2. List slice batch [201, 202, 201]: first element adopted, second rejected before adoption.
    // First drops via `out`, second & third (including duplicate 201) drop via BatchHandleGuard.
    RELEASED.lock().unwrap().clear();
    let mut list_buf2 = Vec::new();
    list_buf2.extend_from_slice(&3u32.to_le_bytes());
    push_ref_handle(&mut list_buf2, 201, 1);
    push_ref_handle(&mut list_buf2, 202, 1);
    push_ref_handle(&mut list_buf2, 201, 1);

    let err: Result<Vec<Handle>, Error> = wire::decode_batch(&list_buf2, &linked, 1, |r, count| {
        let mut out = Vec::with_capacity(count);
        for idx in 0..count {
            let tag = r.u8()?;
            assert_eq!(tag, tag::REF_HANDLE);
            let id_pos = r.position();
            let hid = r.u64()?;
            let _kind = r.u8()?;
            let _rtid = r.u32()?;
            if idx == 1 {
                return Err(Error::Decode(DecodeError::WrongType {
                    expected: "accepted",
                    got: "rejected",
                }));
            }
            out.push(r.adopt_handle(id_pos, hid)?);
        }
        Ok(out)
    });
    assert!(err.is_err());
    let mut got = RELEASED.lock().unwrap().clone();
    got.sort_unstable();
    assert_eq!(got, vec![201, 201, 202]);

    // 3. Map entries batch [("a", 301), ("b", 302), ("c", 303)]:
    // first entry adopted, second value rejected before adoption -> all 3 released once each.
    RELEASED.lock().unwrap().clear();
    let mut map_buf = Vec::new();
    map_buf.extend_from_slice(&3u32.to_le_bytes());
    push_string(&mut map_buf, "a");
    push_ref_handle(&mut map_buf, 301, 2);
    push_string(&mut map_buf, "b");
    push_ref_handle(&mut map_buf, 302, 2);
    push_string(&mut map_buf, "c");
    push_ref_handle(&mut map_buf, 303, 2);

    let err: Result<Vec<(String, Handle)>, Error> =
        wire::decode_batch(&map_buf, &linked, 2, |r, count| {
            let mut out = Vec::with_capacity(count);
            for idx in 0..count {
                let k = String::decode(r)?;
                let tag = r.u8()?;
                assert_eq!(tag, tag::REF_HANDLE);
                let id_pos = r.position();
                let hid = r.u64()?;
                let _kind = r.u8()?;
                let _rtid = r.u32()?;
                if idx == 1 {
                    return Err(Error::Decode(DecodeError::WrongType {
                        expected: "accepted",
                        got: "rejected",
                    }));
                }
                out.push((k, r.adopt_handle(id_pos, hid)?));
            }
            Ok(out)
        });
    assert!(err.is_err());
    let mut got = RELEASED.lock().unwrap().clone();
    got.sort_unstable();
    assert_eq!(got, vec![301, 302, 303]);

    // 4. Success path: adopted handles remain live until returned values are dropped.
    RELEASED.lock().unwrap().clear();
    let ok: Vec<(String, Handle)> = wire::decode_batch(&map_buf, &linked, 2, |r, count| {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let k = String::decode(r)?;
            let tag = r.u8()?;
            assert_eq!(tag, tag::REF_HANDLE);
            let id_pos = r.position();
            let hid = r.u64()?;
            let _kind = r.u8()?;
            let _rtid = r.u32()?;
            out.push((k, r.adopt_handle(id_pos, hid)?));
        }
        Ok::<_, Error>(out)
    })
    .unwrap();
    assert!(RELEASED.lock().unwrap().is_empty());
    drop(ok);
    let mut got = RELEASED.lock().unwrap().clone();
    got.sort_unstable();
    assert_eq!(got, vec![301, 302, 303]);
}
