//! Rule 9's canonical member order against the library's own cases: each
//! case of `bex2_boundary/tests/fixtures/union_order.json` lists a union's
//! members in the canonical order; written in reverse, the order computed
//! here from the pool must give them back.

use baml_base::{LangPackage, Literal, Name as BaseName};
use serde_json::Value as Json;

use super::*;
use crate::{CallableParam, Freshness, ParamTy, UnionNamer};

const CASES: &str = include_str!("../../bex2_boundary/tests/fixtures/union_order.json");

/// A qualified name as `describe` writes it: a known package first, else
/// the root package's namespaces.
fn name(qualified: &str) -> Name {
    let mut parts: Vec<&str> = qualified.split('.').collect();
    let leaf = parts.pop().expect("a name");
    let (package, namespace) = match parts.first() {
        Some(first) if LangPackage::from_manifest_name(first).is_some() => (*first, &parts[1..]),
        _ => ("user", &parts[..]),
    };
    Name::new(
        BaseName::new(package),
        namespace.iter().map(|n| BaseName::new(*n)).collect(),
        BaseName::new(leaf),
    )
}

/// A member type in `describe`'s form, as the pool's type.
fn ty(json: &Json) -> Ty {
    let kind = json["kind"].as_str().expect("a kind");
    let sub = |key: &str| ty(&json[key]);
    match kind {
        "null" => Ty::Null,
        "bool" => Ty::Bool,
        "int" => Ty::Int,
        "float" => Ty::Float,
        "string" => Ty::String,
        "bytes" => Ty::Uint8Array,
        "bigint" => Ty::Bigint,
        "literal" => {
            let value = &json["value"];
            let literal = if json["bigint"].as_bool() == Some(true) {
                Literal::Bigint(
                    value
                        .as_str()
                        .expect("bigint text")
                        .parse()
                        .expect("a bigint"),
                )
            } else if let Some(b) = value.as_bool() {
                Literal::Bool(b)
            } else if let Some(i) = value.as_i64().filter(|_| value.is_i64()) {
                Literal::Int(i)
            } else if value.is_number() {
                Literal::Float(value.to_string())
            } else {
                Literal::String(value.as_str().expect("a string literal").to_owned())
            };
            Ty::Literal(literal, Freshness::Regular)
        }
        "enum" => Ty::Enum(name(json["qualified_name"].as_str().expect("a name"))),
        "class" => Ty::Class(
            name(json["qualified_name"].as_str().expect("a name")),
            json["args"]
                .as_array()
                .map(|args| args.iter().map(ty).collect())
                .unwrap_or_default(),
        ),
        "interface" => Ty::Interface(
            name(json["qualified_name"].as_str().expect("a name")),
            Box::new([]),
            Box::new([]),
        ),
        "host_value" => Ty::Class(name("baml.host.Value"), Box::new([])),
        "list" => Ty::List(Box::new(sub("of"))),
        "map" => Ty::Map {
            key: Box::new(sub("key")),
            value: Box::new(sub("value")),
        },
        "tuple" => Ty::Tuple(
            json["items"]
                .as_array()
                .expect("items")
                .iter()
                .map(ty)
                .collect(),
        ),
        "optional" => Ty::Union(Box::new([sub("of"), Ty::Null])),
        "union" => Ty::Union(
            json["members"]
                .as_array()
                .expect("members")
                .iter()
                .map(ty)
                .collect(),
        ),
        "function" => {
            let signature = &json["signature"];
            Ty::Function {
                params: signature["params"]
                    .as_array()
                    .expect("params")
                    .iter()
                    .map(|p| CallableParam::required(None, ty(p)))
                    .collect(),
                ret: Box::new(ty(&signature["returns"])),
                throws: Box::new(ty(&signature["throws"])),
            }
        }
        "future" => Ty::Future(Box::new(sub("of")), Box::new(sub("throws"))),
        "unknown" => Ty::Unknown,
        "never" => Ty::Never,
        "type" => Ty::Type,
        "erased" => match json["type_param"].as_u64() {
            Some(i) => Ty::TypeVar(ParamTy::new(
                u32::try_from(i).expect("a small index"),
                BaseName::new(format!("T{i}")),
            )),
            None => Ty::Resource,
        },
        other => panic!("no such kind in describe: {other}"),
    }
}

#[test]
fn the_libraries_cases_come_back_in_its_order() {
    let cases: Json = serde_json::from_str(CASES).expect("the cases are JSON");
    let pool = SymbolPool::new();
    let namer = UnionNamer::new(&pool);
    let cases = cases["cases"].as_array().expect("cases");
    assert!(cases.len() >= 10, "the library lists its cases");
    for case in cases {
        let label = case["name"].as_str().expect("a name");
        let members: Vec<Ty> = case["members"]
            .as_array()
            .expect("members")
            .iter()
            .map(ty)
            .collect();
        let reversed: Vec<&Ty> = members.iter().rev().collect();
        let order = namer.canonical_order(&reversed, None);
        let got: Vec<&Ty> = order.iter().map(|&i| reversed[i]).collect();
        let want: Vec<&Ty> = members.iter().collect();
        assert_eq!(got, want, "{label}");
    }
}

#[test]
fn member_numbers_follow_the_canonical_order_not_the_name() {
    let pool = SymbolPool::new();
    let namer = UnionNamer::new(&pool);
    // `string | bool` and `bool | string`: `bool` 0, `string` 1 either way.
    for written in [
        Ty::Union(Box::new([Ty::String, Ty::Bool])),
        Ty::Union(Box::new([Ty::Bool, Ty::String])),
    ] {
        let shape = namer.shape(&written);
        let numbered: Vec<(String, u32)> = shape
            .members
            .iter()
            .map(|m| m.component.pascal())
            .zip(namer.member_numbers(&shape, None))
            .collect();
        assert_eq!(numbered, [("Bool".to_owned(), 0), ("String".to_owned(), 1)]);
    }
    // A class sorts after the scalars though its name sorts first.
    let shape = namer.shape(&Ty::Union(Box::new([
        Ty::Class(name("Apple"), Box::new([])),
        Ty::Int,
    ])));
    let numbered: Vec<(String, u32)> = shape
        .members
        .iter()
        .map(|m| m.component.pascal())
        .zip(namer.member_numbers(&shape, None))
        .collect();
    assert_eq!(numbered, [("Apple".to_owned(), 1), ("Int".to_owned(), 0)]);
}

#[test]
fn a_recursive_alias_is_its_body_with_its_self_reference_unknown() {
    let rec = name("RecList");
    let mut pool = SymbolPool::new();
    pool.insert(
        rec.clone(),
        Symbol::TypeAlias(crate::TypeAlias {
            name: rec.clone(),
            resolves_to: Ty::Union(Box::new([
                Ty::Int,
                Ty::List(Box::new(Ty::TypeAlias(rec.clone()))),
            ])),
            recursive: true,
            origin: crate::Origin {
                source_file_path: "main.baml".to_owned(),
                span_start: 0,
            },
        }),
    );
    let namer = UnionNamer::new(&pool);
    let reference = Ty::List(Box::new(Ty::TypeAlias(rec.clone())));
    // In the alias's own body, the reference is `unknown`.
    assert_eq!(
        namer.describe(&reference, &mut vec![rec]),
        Describe::List(Box::new(Describe::Unknown))
    );
    // Elsewhere it is unrolled once.
    assert_eq!(
        namer.describe(&reference, &mut Vec::new()),
        Describe::List(Box::new(Describe::Union(
            2,
            vec![Describe::Int, Describe::List(Box::new(Describe::Unknown))]
        )))
    );
}
