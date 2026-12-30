//! The union naming rules, as tests: each test is one row of the rule or one
//! case of `alias_cases.baml` / `edge_cases.baml` (review/union-names).

use baml_base::{Literal, Name as BaseName};

use super::*;
use crate::{CallableParam, Origin, ParamTy, TypeAlias};

fn name(leaf: &str) -> Name {
    Name::new(BaseName::new("user"), Vec::new(), BaseName::new(leaf))
}

fn in_ns(namespace: &str, leaf: &str) -> Name {
    Name::new(
        BaseName::new("user"),
        vec![BaseName::new(namespace)],
        BaseName::new(leaf),
    )
}

fn class(leaf: &str) -> Ty {
    Ty::Class(name(leaf), Box::new([]))
}

fn union(items: impl IntoIterator<Item = Ty>) -> Ty {
    Ty::Union(items.into_iter().collect())
}

fn list(item: Ty) -> Ty {
    Ty::List(Box::new(item))
}

fn map(key: Ty, value: Ty) -> Ty {
    Ty::Map {
        key: Box::new(key),
        value: Box::new(value),
    }
}

fn alias_ref(leaf: &str) -> Ty {
    Ty::TypeAlias(name(leaf))
}

fn string(value: &str) -> Ty {
    Ty::Literal(Literal::String(value.to_owned()), Freshness::Regular)
}

fn int(value: i64) -> Ty {
    Ty::Literal(Literal::Int(value), Freshness::Regular)
}

fn boolean(value: bool) -> Ty {
    Ty::Literal(Literal::Bool(value), Freshness::Fresh)
}

fn float(value: &str) -> Ty {
    Ty::Literal(Literal::Float(value.to_owned()), Freshness::Regular)
}

fn define(pool: &mut SymbolPool, leaf: &str, body: Ty, recursive: bool) {
    pool.insert(
        name(leaf),
        Symbol::TypeAlias(TypeAlias {
            name: name(leaf),
            resolves_to: body,
            recursive,
            origin: Origin {
                source_file_path: "main.baml".to_owned(),
                span_start: 0,
            },
        }),
    );
}

/// The name of the union `ty` denotes, in `PascalCase`.
fn named(pool: &SymbolPool, ty: &Ty) -> String {
    UnionNamer::new(pool).shape(ty).name().pascal()
}

/// The members' components, in the name's order.
fn components(pool: &SymbolPool, ty: &Ty) -> Vec<String> {
    UnionNamer::new(pool)
        .shape(ty)
        .members
        .iter()
        .map(|member| member.component.pascal())
        .collect()
}

/// `alias_cases.baml`.
fn alias_cases() -> SymbolPool {
    let mut pool = SymbolPool::new();
    define(
        &mut pool,
        "AnotherAlias",
        union([Ty::String, Ty::Bool]),
        false,
    );
    define(
        &mut pool,
        "DifferentAlias",
        union([Ty::Int, Ty::String]),
        false,
    );
    define(
        &mut pool,
        "Alias",
        union([alias_ref("AnotherAlias"), class("Klass"), Ty::Int]),
        false,
    );
    define(
        &mut pool,
        "SameAsAnother",
        union([Ty::Bool, Ty::String]),
        false,
    );
    define(&mut pool, "Chain", alias_ref("AnotherAlias"), false);
    define(
        &mut pool,
        "Maybe",
        union([Ty::Int, Ty::String, Ty::Null]),
        false,
    );
    pool
}

// Rule 1: one type per distinct union.

#[test]
fn the_order_a_union_is_written_in_does_not_matter() {
    let pool = SymbolPool::new();
    let namer = UnionNamer::new(&pool);
    let a = namer.shape(&union([Ty::String, Ty::Bool]));
    let b = namer.shape(&union([Ty::Bool, Ty::String]));
    assert_eq!(a.key(), b.key());
    assert_eq!(a.name().pascal(), "BoolOrString");
    assert_eq!(b.name().pascal(), "BoolOrString");
}

#[test]
fn aliases_and_nested_unions_are_spliced() {
    let pool = alias_cases();
    // `type Alias = AnotherAlias | Klass | int`
    assert_eq!(
        named(&pool, &alias_ref("Alias")),
        "BoolOrIntOrKlassOrString"
    );
    // ... is the same type as `string | bool | Klass | int`.
    let namer = UnionNamer::new(&pool);
    assert_eq!(
        namer.shape(&alias_ref("Alias")).key(),
        namer
            .shape(&union([Ty::String, Ty::Bool, class("Klass"), Ty::Int]))
            .key()
    );
    // A nested union is spliced like an alias.
    assert_eq!(
        named(&pool, &union([union([Ty::String, Ty::Bool]), Ty::Int])),
        "BoolOrIntOrString"
    );
}

#[test]
fn one_union_behind_several_aliases_is_one_type() {
    let pool = alias_cases();
    let namer = UnionNamer::new(&pool);
    let another = namer.shape(&alias_ref("AnotherAlias"));
    for written in ["SameAsAnother", "Chain"] {
        let shape = namer.shape(&alias_ref(written));
        assert_eq!(shape.key(), another.key(), "{written}");
        assert_eq!(shape.name().pascal(), "BoolOrString", "{written}");
    }
    assert_eq!(named(&pool, &alias_ref("DifferentAlias")), "IntOrString");
}

#[test]
fn duplicates_are_dropped() {
    let pool = alias_cases();
    let ty = union([Ty::Int, Ty::Int, alias_ref("AnotherAlias"), Ty::String]);
    assert_eq!(components(&pool, &ty), ["Bool", "Int", "String"]);
}

#[test]
fn null_is_taken_out_and_makes_the_union_optional() {
    let pool = alias_cases();
    let namer = UnionNamer::new(&pool);
    let maybe = namer.shape(&alias_ref("Maybe"));
    assert!(maybe.nullable);
    assert_eq!(maybe.name().pascal(), "IntOrString");
    assert_eq!(maybe.key(), namer.shape(&alias_ref("DifferentAlias")).key());
    assert!(!namer.shape(&alias_ref("DifferentAlias")).nullable);
}

#[test]
fn a_type_that_is_not_a_union_is_a_union_of_one_member() {
    let pool = SymbolPool::new();
    let shape = UnionNamer::new(&pool).shape(&union([Ty::Int, Ty::Null]));
    assert!(shape.nullable);
    assert_eq!(components(&pool, &Ty::Int), ["Int"]);
    assert_eq!(shape.members.len(), 1);
}

// Rule 2: the name comes from the members, sorted.

#[test]
fn components_are_sorted_and_joined_with_or() {
    let pool = SymbolPool::new();
    assert_eq!(
        named(
            &pool,
            &union([Ty::String, class("Klass"), Ty::Bool, Ty::Int])
        ),
        "BoolOrIntOrKlassOrString"
    );
    // Members come out in the name's order.
    assert_eq!(
        components(&pool, &union([Ty::String, Ty::Int])),
        ["Int", "String"]
    );
}

// Rule 3: components.

#[test]
fn primitive_components() {
    let pool = SymbolPool::new();
    for (ty, component) in [
        (Ty::Int, "Int"),
        (Ty::String, "String"),
        (Ty::Float, "Float"),
        (Ty::Bool, "Bool"),
        (Ty::Bigint, "Bigint"),
        (Ty::Uint8Array, "Uint8Array"),
        (Ty::Unknown, "Unknown"),
        (Ty::Media(baml_base::MediaKind::Image), "Image"),
    ] {
        assert_eq!(UnionNamer::new(&pool).component(&ty).pascal(), component);
    }
}

#[test]
fn compound_components_are_built_from_their_parts() {
    let pool = alias_cases();
    let namer = UnionNamer::new(&pool);
    let component = |ty: Ty| namer.component(&ty).pascal();
    assert_eq!(component(list(Ty::Int)), "IntList");
    assert_eq!(component(map(Ty::String, Ty::Int)), "StringToIntMap");
    assert_eq!(
        component(Ty::Tuple(Box::new([Ty::Int, Ty::String]))),
        "IntStringTuple"
    );
    assert_eq!(
        component(list(union([Ty::Int, Ty::Null]))),
        "OptionalIntList"
    );
    assert_eq!(
        component(list(union([Ty::String, Ty::Bool]))),
        "BoolOrStringList"
    );
    // An alias inside a member names nothing: the union behind it does.
    assert_eq!(
        component(list(alias_ref("AnotherAlias"))),
        "BoolOrStringList"
    );
    assert_eq!(
        component(map(Ty::String, alias_ref("Maybe"))),
        "StringToOptionalIntOrStringMap"
    );
    assert_eq!(
        component(Ty::Function {
            params: Box::new([CallableParam::required(None, Ty::Int)]),
            ret: Box::new(Ty::String),
            throws: Box::new(Ty::Never),
        }),
        "IntToStringFunction"
    );
    assert_eq!(
        component(Ty::Future(Box::new(Ty::Int), Box::new(Ty::Never))),
        "IntFuture"
    );
    assert_eq!(
        component(Ty::Class(name("Box"), Box::new([Ty::Int]))),
        "IntBox"
    );
    assert_eq!(
        component(Ty::TypeVar(ParamTy::new(0, BaseName::new("T")))),
        "T"
    );
    assert_eq!(
        component(Ty::EnumVariant(name("Color"), BaseName::new("red"))),
        "ColorRed"
    );
}

#[test]
fn a_type_parameter_is_its_name() {
    let pool = SymbolPool::new();
    let t = Ty::TypeVar(ParamTy::new(0, BaseName::new("T")));
    assert_eq!(named(&pool, &union([t, Ty::String])), "StringOrT");
}

#[test]
fn a_namespace_is_added_only_when_two_members_share_a_short_name() {
    let pool = SymbolPool::new();
    let a = Ty::Class(in_ns("shapes", "Point"), Box::new([]));
    let b = Ty::Class(in_ns("geo", "Point"), Box::new([]));
    assert_eq!(named(&pool, &union([a.clone(), Ty::Int])), "IntOrPoint");
    assert_eq!(
        components(&pool, &union([a.clone(), b.clone()])),
        ["GeoPoint", "ShapesPoint"]
    );
    // Inside a compound member too.
    assert_eq!(
        named(&pool, &union([list(a), list(b)])),
        "GeoPointListOrShapesPointList"
    );
}

#[test]
fn literal_components_are_their_values() {
    let pool = SymbolPool::new();
    // `type Flag = "active" | 1 | true` (edge_cases 3).
    assert_eq!(
        named(&pool, &union([string("active"), int(1), boolean(true)])),
        "ActiveOrInt1OrTrue"
    );
    assert_eq!(
        components(&pool, &union([int(-1), boolean(false), float("1.5")])),
        ["False", "Float1Point5", "IntNeg1"]
    );
    assert_eq!(
        components(&pool, &union([string("hello world"), string("dark-mode")])),
        ["DarkMode", "HelloWorld"]
    );
}

#[test]
fn a_literal_takes_its_kind_when_the_bare_value_is_not_a_name_or_collides() {
    let pool = SymbolPool::new();
    // `"1"` is not a name on its own.
    assert_eq!(
        components(&pool, &union([string("1"), int(1)])),
        ["Int1", "String1"]
    );
    // `"true"` and `true` would both be `True`.
    assert_eq!(
        components(&pool, &union([string("true"), boolean(true)])),
        ["BoolTrue", "StringTrue"]
    );
    // `"int"` would be the `int` member's `Int`.
    assert_eq!(
        components(&pool, &union([string("int"), Ty::Int])),
        ["Int", "StringInt"]
    );
    // Literals are the same member whatever their freshness.
    assert_eq!(
        components(
            &pool,
            &union([
                boolean(true),
                Ty::Literal(Literal::Bool(true), Freshness::Regular)
            ])
        ),
        ["True"]
    );
}

#[test]
fn a_literal_that_cannot_be_a_name_is_hashed() {
    let pool = SymbolPool::new();
    let long = "a".repeat(40);
    let got = components(
        &pool,
        &union([string(""), string("+"), string(&long), Ty::Int]),
    );
    assert_eq!(got.len(), 4);
    assert!(got.contains(&"Int".to_owned()));
    for component in got.iter().filter(|c| *c != "Int") {
        assert!(
            component.starts_with("String") && component.len() == "String".len() + 8,
            "{component}"
        );
    }
    // The hash is fixed: the same value always gives the same name.
    assert_eq!(
        UnionNamer::new(&pool).component(&string("")).pascal(),
        UnionNamer::new(&pool).component(&string("")).pascal()
    );
    // Two values with the same words collide even with their kind: hashed.
    let got = components(&pool, &union([string("a b"), string("a-b")]));
    assert_ne!(got[0], got[1]);
    assert!(
        got.iter().all(|c| c.starts_with("String") && c.len() == 14),
        "{got:?}"
    );
}

// Rule 4: long unions.

#[test]
fn a_long_union_names_three_members_and_counts_the_rest() {
    let pool = SymbolPool::new();
    // `type Big = int | string | float | bool | A1 | ... | A8` (edge_cases 7).
    let big = union(
        [Ty::Int, Ty::String, Ty::Float, Ty::Bool]
            .into_iter()
            .chain((1..=8).map(|i| class(&format!("A{i}")))),
    );
    assert_eq!(named(&pool, &big), "A1OrA2OrA3Or9More");
    // Five members are still named in full; six are not.
    let five = union([Ty::Int, Ty::String, Ty::Float, Ty::Bool, class("A1")]);
    assert_eq!(named(&pool, &five), "A1OrBoolOrFloatOrIntOrString");
    let six = union([
        Ty::Int,
        Ty::String,
        Ty::Float,
        Ty::Bool,
        class("A1"),
        class("A2"),
    ]);
    assert_eq!(named(&pool, &six), "A1OrA2OrBoolOr3More");
}

#[test]
fn two_long_unions_with_one_name_are_told_apart_by_a_suffix() {
    let pool = SymbolPool::new();
    let namer = UnionNamer::new(&pool);
    let base = [Ty::Bool, Ty::Float, Ty::Int, class("Klass"), Ty::String];
    let with = |extra: Ty| namer.shape(&union(base.iter().cloned().chain([extra])));
    let unknown = with(Ty::Unknown); // ... String, Unknown
    let bytes = with(Ty::Uint8Array); // ... String, Uint8Array
    let names: Vec<String> = name_unions(&[unknown.clone(), bytes, unknown])
        .iter()
        .map(Words::pascal)
        .collect();
    // `...StringOrUint8Array` sorts before `...StringOrUnknown`: it keeps the name.
    assert_eq!(
        names,
        [
            "BoolOrFloatOrIntOr3More2",
            "BoolOrFloatOrIntOr3More",
            "BoolOrFloatOrIntOr3More2"
        ]
    );
}

#[test]
fn two_short_unions_with_one_name_are_told_apart_by_a_suffix() {
    let pool = SymbolPool::new();
    let namer = UnionNamer::new(&pool);
    let a = namer.shape(&union([
        Ty::Class(in_ns("a", "Foo"), Box::new([])),
        Ty::Int,
    ]));
    let b = namer.shape(&union([
        Ty::Class(in_ns("b", "Foo"), Box::new([])),
        Ty::Int,
    ]));
    let names: Vec<String> = name_unions(&[b, a]).iter().map(Words::pascal).collect();
    // Same full component list: the tie is broken by the union's identity.
    assert_eq!(names.iter().filter(|n| *n == "FooOrInt").count(), 1);
    assert_eq!(names.iter().filter(|n| *n == "FooOrInt2").count(), 1);
}

#[test]
fn the_same_union_in_one_scope_has_one_name() {
    let pool = alias_cases();
    let namer = UnionNamer::new(&pool);
    let shapes = [
        namer.shape(&alias_ref("AnotherAlias")),
        namer.shape(&alias_ref("SameAsAnother")),
        namer.shape(&union([Ty::Bool, Ty::String, Ty::Null])),
    ];
    let names: Vec<String> = name_unions(&shapes).iter().map(Words::pascal).collect();
    assert_eq!(names, ["BoolOrString", "BoolOrString", "BoolOrString"]);
}

// `edge_cases.baml`.

#[test]
fn edge_cases() {
    let mut pool = SymbolPool::new();
    define(
        &mut pool,
        "Shape",
        union([class("Circle"), class("Square")]),
        false,
    );
    define(
        &mut pool,
        "Flag",
        union([string("active"), int(1), boolean(true)]),
        false,
    );
    define(
        &mut pool,
        "RecList",
        union([Ty::Int, list(alias_ref("RecList"))]),
        true,
    );
    let big_members: Vec<Ty> = [Ty::Int, Ty::String, Ty::Float, Ty::Bool]
        .into_iter()
        .chain((1..=8).map(|i| class(&format!("A{i}"))))
        .collect();
    define(&mut pool, "Big", union(big_members.clone()), false);
    let namer = UnionNamer::new(&pool);
    // 1. `int | string`
    assert_eq!(named(&pool, &union([Ty::Int, Ty::String])), "IntOrString");
    // 2. `type Shape = Circle | Square`
    assert_eq!(named(&pool, &alias_ref("Shape")), "CircleOrSquare");
    // 3. `type Flag = "active" | 1 | true`
    assert_eq!(named(&pool, &alias_ref("Flag")), "ActiveOrInt1OrTrue");
    // 4. `type RecList = int | RecList[]`: the recursive reference is the alias.
    assert_eq!(named(&pool, &alias_ref("RecList")), "IntOrRecListList");
    assert!(namer.is_recursive_alias(&name("RecList")));
    // 6. `map<string, int | string>` and `(int | string)?`
    assert_eq!(
        namer
            .component(&map(Ty::String, union([Ty::Int, Ty::String])))
            .pascal(),
        "StringToIntOrStringMap"
    );
    let optional = namer.shape(&union([union([Ty::Int, Ty::String]), Ty::Null]));
    assert!(optional.nullable);
    assert_eq!(optional.name().pascal(), "IntOrString");
    // 7 and 8. `Big` and the same union written inline: one type, one name.
    let big = namer.shape(&alias_ref("Big"));
    let inline = namer.shape(&union(big_members));
    assert_eq!(big.key(), inline.key());
    assert_eq!(big.name().pascal(), "A1OrA2OrA3Or9More");
}

#[test]
fn recursive_aliases_name_their_own_references() {
    let mut pool = SymbolPool::new();
    // `type MutualA = int | MutualB[]`, `type MutualB = MutualA[] | string`
    define(
        &mut pool,
        "MutualA",
        union([Ty::Int, list(alias_ref("MutualB"))]),
        true,
    );
    define(
        &mut pool,
        "MutualB",
        union([list(alias_ref("MutualA")), Ty::String]),
        true,
    );
    // `type Nested = Nested[]`: not a union; spliced into one, it is its body.
    define(&mut pool, "Nested", list(alias_ref("Nested")), true);
    assert_eq!(named(&pool, &alias_ref("MutualA")), "IntOrMutualBList");
    assert_eq!(named(&pool, &alias_ref("MutualB")), "MutualAListOrString");
    assert_eq!(
        UnionNamer::new(&pool)
            .component(&alias_ref("Nested"))
            .pascal(),
        "Nested"
    );
    assert_eq!(
        named(&pool, &union([alias_ref("Nested"), Ty::Int])),
        "IntOrNestedList"
    );
}

#[test]
fn words_carry_the_name_into_any_casing() {
    let pool = SymbolPool::new();
    let name = UnionNamer::new(&pool)
        .shape(&union([map(Ty::String, Ty::Int), int(-1)]))
        .name();
    assert_eq!(
        name.0,
        ["Int", "Neg", "1", "Or", "String", "To", "Int", "Map"]
    );
    assert_eq!(name.pascal(), "IntNeg1OrStringToIntMap");
}

#[test]
fn namespace_segments_are_pascal_case_words_and_an_empty_one_adds_nothing() {
    let pool = SymbolPool::new();
    let in_path = |path: &[&str], leaf: &str| {
        Ty::Class(
            Name::new(
                BaseName::new("user"),
                path.iter().map(|p| BaseName::new(*p)).collect(),
                BaseName::new(leaf),
            ),
            Box::new([]),
        )
    };
    // `_` renders as nothing; the segment above it tells the members apart.
    assert_eq!(
        components(
            &pool,
            &union([in_path(&["a", "_"], "Foo"), in_path(&["b", "_"], "Foo")])
        ),
        ["AFoo", "BFoo"]
    );
    assert_eq!(
        components(
            &pool,
            &union([in_path(&["my_ns"], "Foo"), in_path(&["other"], "Foo")])
        ),
        ["MyNsFoo", "OtherFoo"]
    );
}

#[test]
fn components_that_print_the_same_when_fully_qualified_are_numbered() {
    let pool = SymbolPool::new();
    let in_ns_class = |namespace: &str| Ty::Class(in_ns(namespace, "Foo"), Box::new([]));
    // `a_b` and `aB` both print `AB`.
    let forward = UnionNamer::new(&pool).shape(&union([in_ns_class("a_b"), in_ns_class("aB")]));
    let reversed = UnionNamer::new(&pool).shape(&union([in_ns_class("aB"), in_ns_class("a_b")]));
    assert_eq!(
        forward
            .members
            .iter()
            .map(|m| m.component.pascal())
            .collect::<Vec<_>>(),
        ["ABFoo", "ABFoo2"]
    );
    assert_eq!(forward.key(), reversed.key());
    assert_eq!(forward.name(), reversed.name());
    // Suffixed component names must not collide with an existing `ABFoo2` member.
    let with_third = components(
        &pool,
        &union([in_ns_class("a_b"), in_ns_class("aB"), class("ABFoo2")]),
    );
    let unique: std::collections::HashSet<_> = with_third.iter().collect();
    assert_eq!(unique.len(), 3);
}

#[test]
fn name_unions_suffixed_names_never_collide_with_natural_names() {
    let pool = SymbolPool::new();
    let namer = UnionNamer::new(&pool);
    let shapes = vec![
        namer.shape(&union([
            Ty::Class(in_ns("a", "Foo"), Box::new([])),
            Ty::Int,
        ])),
        namer.shape(&union([
            Ty::Class(in_ns("b", "Foo"), Box::new([])),
            Ty::Int,
        ])),
        namer.shape(&union([
            Ty::Class(in_ns("a", "Foo"), Box::new([])),
            class("Int2"),
        ])),
    ];
    let names: Vec<String> = name_unions(&shapes)
        .into_iter()
        .map(|w| w.pascal())
        .collect();
    let unique: std::collections::HashSet<_> = names.iter().collect();
    assert_eq!(unique.len(), 3, "got duplicate union names: {names:?}");
}

#[test]
fn the_written_order_keeps_where_each_member_is_written() {
    let pool = alias_cases();
    let namer = UnionNamer::new(&pool);
    // `type Alias = AnotherAlias | Klass | int`, `AnotherAlias = string | bool`.
    assert_eq!(
        namer.written_order(&alias_ref("Alias")),
        [Ty::String, Ty::Bool, class("Klass"), Ty::Int]
    );
    // A repeat stays at its first place; `null` is left out.
    assert_eq!(
        namer.written_order(&union([
            Ty::Int,
            Ty::Null,
            alias_ref("DifferentAlias"),
            Ty::Float
        ])),
        [Ty::Int, Ty::String, Ty::Float]
    );
    // The name does not depend on it.
    assert_eq!(
        namer.shape(&union([Ty::Float, Ty::Int])).key(),
        namer.shape(&union([Ty::Int, Ty::Float])).key()
    );
}

#[test]
fn aliases_are_expanded_in_every_position_but_a_projection() {
    let mut pool = SymbolPool::new();
    define(
        &mut pool,
        "Id",
        union([Ty::String, Ty::Int, Ty::String]),
        false,
    );
    let namer = UnionNamer::new(&pool);
    let containers = |child: Ty| {
        let one = || Box::new([child.clone()]);
        let boxed = || Box::new(child.clone());
        [
            Ty::Class(name("Head"), one()),
            Ty::Interface(
                name("Head"),
                one(),
                Box::new([(BaseName::new("Item"), child.clone())]),
            ),
            list(child.clone()),
            map(child.clone(), child.clone()),
            Ty::Tuple(Box::new([child.clone(), boolean(true)])),
            Ty::Future(boxed(), boxed()),
            Ty::Function {
                params: Box::new([CallableParam::optional(
                    Some(BaseName::new("x")),
                    child.clone(),
                )]),
                ret: boxed(),
                throws: boxed(),
            },
        ]
    };
    for (before, after) in containers(alias_ref("Id"))
        .iter()
        .zip(containers(union([Ty::Int, Ty::String])))
    {
        // `Ty` compares freshness, and a canonical literal is regular.
        let after = match after {
            Ty::Tuple(items) => Ty::Tuple(Box::new([
                items[0].clone(),
                Ty::Literal(Literal::Bool(true), Freshness::Regular),
            ])),
            other => other,
        };
        assert_eq!(namer.canonical(before), after);
    }

    let projection = Ty::AssociatedTypeProjection {
        base: Box::new(alias_ref("Id")),
        interface: Box::new(baml_type::CodegenInterface {
            name: name("Source"),
            generics: Box::new([alias_ref("Id")]),
            associated_types: Box::new([(BaseName::new("Item"), alias_ref("Id"))]),
        }),
        member: BaseName::new("Out"),
    };
    assert_eq!(namer.canonical(&projection), projection);
}
