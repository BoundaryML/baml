//! Unit tests of the native back end (`Backend::Native`): pools built by
//! hand, assertions on the generated text, in the style of `lib.rs`'s tests.

use std::path::PathBuf;

use baml_sdkgen_types::{
    Class, ClassCrossing, ClassProperty, Function, FunctionArgument, Name, Origin, Symbol,
    SymbolPool, Ty,
};
use pretty_assertions::assert_eq;

use crate::{
    Backend, DEFAULT_LIB_NAME, FileContent, Generated, NamingConvention, RustGenOptions,
    to_source_code_for_backend,
};

fn options() -> RustGenOptions {
    RustGenOptions {
        naming_convention: NamingConvention::PreserveCase,
        package_name: "baml_sdk".to_string(),
        lib_name: DEFAULT_LIB_NAME.to_string(),
        runtime_dep: "{ path = \"../bridge_native\" }".to_string(),
        manifest_extra: None,
        edition: "2024".to_string(),
    }
}

fn name(pkg: &str, ns: &[&str], leaf: &str) -> Name {
    Name::new(
        baml_base::Name::new(pkg),
        ns.iter().map(|s| baml_base::Name::new(*s)).collect(),
        baml_base::Name::new(leaf),
    )
}

fn origin() -> Origin {
    Origin {
        source_file_path: "main.baml".to_string(),
        span_start: 0,
    }
}

fn function(n: &Name, args: Vec<(&str, Ty)>, ret: Ty) -> Function {
    Function {
        name: n.name().clone(),
        generic_params: Vec::new(),
        docstring: None,
        arguments: args
            .into_iter()
            .map(|(arg, ty)| FunctionArgument {
                injected: false,
                name: baml_base::Name::new(arg),
                docstring: None,
                ty,
                default: None,
            })
            .collect(),
        return_type: ret,
        throws: None,
        watchers: Vec::new(),
        origin: origin(),
    }
}

fn class(n: &Name, fields: Vec<(&str, Ty)>) -> Symbol {
    Symbol::Class(Class {
        crossing: ClassCrossing::Fields,
        name: n.clone(),
        generic_params: Vec::new(),
        docstring: None,
        properties: fields
            .into_iter()
            .map(|(field, ty)| ClassProperty {
                name: baml_base::Name::new(field),
                docstring: None,
                ty,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            })
            .collect(),
        static_methods: Vec::new(),
        instance_methods: Vec::new(),
        origin: origin(),
        json_omit_nulls: false,
    })
}

fn text<'a>(generated: &'a Generated, path: &str) -> &'a str {
    match &generated.files[&PathBuf::from(path)] {
        FileContent::Text(s) => s,
        FileContent::Binary(_) => panic!("{path} is binary"),
    }
}

fn flat(src: &str) -> String {
    src.chars().filter(|c| !c.is_whitespace()).collect()
}

fn generate(pool: &SymbolPool) -> Generated {
    to_source_code_for_backend(pool, b"", None, &options(), Backend::Native)
}

fn person_pool() -> (SymbolPool, Name) {
    let person = name("user", &[], "Person");
    let f = name("user", &[], "birthday");
    let mut pool = SymbolPool::new();
    pool.insert(
        person.clone(),
        class(
            &person,
            vec![
                ("name", Ty::String),
                ("age", Ty::Int),
                ("nick", Ty::Union(vec![Ty::String, Ty::Null].into())),
                ("tags", Ty::List(Box::new(Ty::String))),
            ],
        ),
    );
    pool.insert(
        f.clone(),
        Symbol::Function(function(
            &f,
            vec![("p", Ty::Class(person.clone(), Box::new([])))],
            Ty::Class(person.clone(), Box::new([])),
        )),
    );
    (pool, person)
}

#[test]
fn backend_parses_from_the_manifest_values() {
    assert_eq!("bridge".parse::<Backend>(), Ok(Backend::Bridge));
    assert_eq!("native".parse::<Backend>(), Ok(Backend::Native));
    assert_eq!("boundary".parse::<Backend>(), Err(()));
    assert_eq!(Backend::default(), Backend::Bridge);
}

#[test]
fn native_crate_calls_the_library_instead_of_embedding_bytecode() {
    let (pool, _) = person_pool();
    let generated = generate(&pool);
    assert!(
        generated
            .files
            .contains_key(&PathBuf::from("src/_native.rs"))
    );
    assert!(
        !generated
            .files
            .contains_key(&PathBuf::from("src/_inlinedbaml.bin"))
    );
    assert!(
        !generated
            .files
            .contains_key(&PathBuf::from("src/_runtime.rs"))
    );
    let manifest = text(&generated, "Cargo.toml");
    assert!(
        manifest
            .contains("baml_bridge = { package = \"baml_native\", path = \"../bridge_native\" }"),
        "{manifest}"
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains("mod_native;"), "{lib}");
    assert!(lib.contains("pubuse_native::{init,init_with_path,library_handle,library_path};"));
    assert!(!lib.contains("_inlinedbaml"));
}

#[test]
fn native_manifest_pins_a_version_under_the_bridge_name() {
    let (pool, _) = person_pool();
    let generated = to_source_code_for_backend(
        &pool,
        b"",
        None,
        &RustGenOptions {
            runtime_dep: "\"=0.26.0\"".to_string(),
            ..options()
        },
        Backend::Native,
    );
    assert!(
        text(&generated, "Cargo.toml")
            .contains("baml_bridge = { package = \"baml_native\", version = \"=0.26.0\" }")
    );
}

#[test]
fn class_codec_is_straight_line_in_field_order() {
    let (pool, _) = person_pool();
    let lib = flat(text(&generate(&pool), "src/lib.rs"));
    // The struct itself is the bridge back end's.
    assert!(lib.contains("pubstructPerson{pubname:::std::string::String,pubage:::core::primitive::i64,pubnick:::std::option::Option<::std::string::String>,pubtags:::std::vec::Vec<::std::string::String>,}"), "{lib}");
    assert!(
        lib.contains(&flat(
            "impl ::baml_bridge::codec::Encode for Person {
            fn encode(&self, w: &mut ::baml_bridge::Writer<'_>) {
                if !w.enter() { return; }
                w.str(&self.name);
                w.i64(self.age);
                match &self.nick {
                    ::std::option::Option::Some(__some) => { w.bool(true); w.str(__some); }
                    ::std::option::Option::None => w.bool(false),
                }
                w.count(self.tags.len());
                for __item in self.tags.iter() { w.str(__item); }
                w.leave();
            }
        }"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat(
        "Self { name: r.string()?, age: r.i64()?,
                nick: if r.bool()? { ::std::option::Option::Some(r.string()?) } else { ::std::option::Option::None },"
    )), "{lib}");
    // Self-describing: tag 10, the library's id of type number 0.
    assert!(lib.contains(&flat(
        "w.u8(::baml_bridge::tag::INSTANCE); let __id = w.type_id(0usize); w.u32(__id);"
    )));
}

#[test]
fn function_bodies_call_the_library_by_number_with_a_checked_shape() {
    let (pool, _) = person_pool();
    let generated = generate(&pool);
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(
        lib.contains(&flat(
            "pub fn birthday_sync(p: impl ::std::borrow::Borrow<crate::Person>"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat(
        "crate::_native::library().map_err(::baml_bridge::Error::Sdk)?.call_sync(0usize, 0,"
    )));
    assert!(lib.contains(&flat("pub async fn birthday(")));
    assert!(lib.contains(&flat(".call(0usize, 0,")));
    assert!(lib.contains(&flat(
        "|r: &mut ::baml_bridge::Reader<'_>| ::baml_bridge::codec::Decode::decode(r),"
    )));
    let native = flat(text(&generated, "src/_native.rs"));
    assert!(native.contains(&flat(
        "::baml_bridge::FunctionDecl { name: \"birthday\", shape: \"(p:Person{name:string,age:int,nick:string?,tags:string[]})->Person\","
    )), "{native}");
    assert!(native.contains(&flat("types: &[\"Person\"]")));
    assert!(native.contains(&flat(
        "::baml_bridge::LibrarySlot::new(&PROGRAM, \"baml_sdk\", \"BAML_SDK_LIBRARY\""
    )));
}

#[test]
fn namespaced_items_use_the_library_names() {
    let f = name("user", &["a"], "make");
    let mut pool = SymbolPool::new();
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("v", Ty::Int)], Ty::Int)),
    );
    let native = flat(text(&generate(&pool), "src/_native.rs"));
    assert!(
        native.contains(&flat("name: \"a.make\", shape: \"(v:int)->int\"")),
        "{native}"
    );
}

#[test]
fn unknown_crosses_as_a_dynamic_value() {
    let f = name("user", &[], "echo_unknown");
    let mut pool = SymbolPool::new();
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", Ty::Unknown)], Ty::Unknown)),
    );
    let generated = generate(&pool);
    assert!(
        generated
            .warnings
            .iter()
            .all(|w| w.fqn != "user.echo_unknown")
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(
        lib.contains(&flat("pub fn echo_unknown_sync(x: ::baml_bridge::Value")),
        "{lib}"
    );
    assert!(lib.contains(&flat("-> ::std::result::Result<::baml_bridge::Value,")));
    assert!(lib.contains(&flat("let __baml_arg_0 = &x;")));
    assert!(lib.contains(&flat("::baml_bridge::encode_dynamic(__baml_arg_0, w);")));
    assert!(lib.contains(&flat(
        "|r: &mut ::baml_bridge::Reader<'_>| ::baml_bridge::decode_dynamic(r),"
    )));
}

#[test]
fn union_parameters_are_sent_self_describing_and_read_by_index() {
    let f = name("user", &[], "pick");
    let mut pool = SymbolPool::new();
    let union = Ty::Union(vec![Ty::Int, Ty::String].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", union.clone())], union)),
    );
    let lib = flat(text(&generate(&pool), "src/lib.rs"));
    assert!(
        lib.contains(&flat(
            "impl ::baml_bridge::codec::EncodeDynamic for IntOrString {
            fn encode_dynamic(&self, w: &mut ::baml_bridge::Writer<'_>) {
                match self {
                    Self::Int(__value) => { w.u8(::baml_bridge::tag::INT); w.i64(*__value); }
                    Self::String(__value) => { w.u8(::baml_bridge::tag::STRING); w.str(__value); }
                }
            }
        }"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat(
        "0u32 => Self::Int(r.i64()?), 1u32 => Self::String(r.string()?),"
    )));
}

#[test]
fn what_the_library_cannot_run_is_skipped_with_a_reason() {
    let mut pool = SymbolPool::new();
    let llm = name("user", &[], "extract");
    let mut llm_fn = function(&llm, vec![("text", Ty::String)], Ty::String);
    llm_fn.arguments.push(FunctionArgument {
        injected: true,
        name: baml_base::Name::new("on_event"),
        docstring: None,
        ty: Ty::Null,
        default: None,
    });
    pool.insert(llm, Symbol::Function(llm_fn));
    let generic = name("user", &[], "ident");
    let mut generic_fn = function(
        &generic,
        vec![(
            "x",
            Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                0,
                baml_base::Name::new("T"),
            )),
        )],
        Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
            0,
            baml_base::Name::new("T"),
        )),
    );
    generic_fn.generic_params = vec![baml_base::Name::new("T")];
    pool.insert(generic, Symbol::Function(generic_fn));
    let stream = name("user", &[], "extract@stream");
    pool.insert(
        stream.clone(),
        Symbol::Function(function(&stream, vec![], Ty::String)),
    );
    let stdlib = name("baml", &["time"], "now_ms");
    pool.insert(
        stdlib.clone(),
        Symbol::Function(function(&stdlib, vec![], Ty::Int)),
    );
    let generated = generate(&pool);
    let reason = |fqn: &str| {
        generated
            .warnings
            .iter()
            .find(|w| w.fqn.ends_with(fqn))
            .map(|w| w.reason.clone())
            .unwrap_or_else(|| panic!("no skip for {fqn}"))
    };
    assert!(reason("extract").contains("LLM functions do not compile natively yet"));
    assert!(reason("ident").contains("generic functions are not supported yet"));
    assert!(reason("extract@stream").contains("streaming"));
    assert!(reason("now_ms").contains("exports only the program's own functions"));
    let lib = text(&generated, "src/lib.rs");
    assert!(!lib.contains("fn extract"));
    assert!(!lib.contains("fn ident"));
}

#[test]
fn handle_classes_and_methods_are_skipped() {
    let mut pool = SymbolPool::new();
    let opaque = name("user", &[], "Socket");
    let Symbol::Class(mut opaque_class) = class(&opaque, vec![("_fd", Ty::Int)]) else {
        unreachable!()
    };
    opaque_class.crossing = ClassCrossing::Opaque;
    pool.insert(opaque, Symbol::Class(opaque_class));
    let counter = name("user", &[], "Counter");
    let Symbol::Class(mut counter_class) = class(&counter, vec![("n", Ty::Int)]) else {
        unreachable!()
    };
    counter_class.static_methods.push(function(
        &name("user", &[], "zero"),
        vec![],
        Ty::Class(counter.clone(), Box::new([])),
    ));
    pool.insert(counter, Symbol::Class(counter_class));
    let generated = generate(&pool);
    assert!(
        generated
            .warnings
            .iter()
            .any(|w| w.fqn.ends_with("Socket") && w.reason.contains("handle")),
        "{:?}",
        generated.warnings
    );
    assert!(
        generated
            .warnings
            .iter()
            .any(|w| w.reason.contains("does not export class methods")),
        "{:?}",
        generated.warnings
    );
    let lib = text(&generated, "src/lib.rs");
    assert!(lib.contains("pub struct Counter"));
    assert!(!lib.contains("Socket"));
}

#[test]
fn default_backend_output_is_unchanged() {
    let (pool, _) = person_pool();
    let old = crate::to_source_code_with_bytecode(&pool, b"bytes", &options());
    let new = to_source_code_for_backend(&pool, b"bytes", None, &options(), Backend::Bridge);
    assert_eq!(old.files, new.files);
}

#[test]
fn generated_locals_never_shadow_a_parameter() {
    // `w` is the writer's name inside the argument closure: a parameter
    // named `w` (or `r`, or one that starts with the generator's prefix) is
    // bound to a generator-owned local before the closure.
    let f = name("user", &[], "f");
    let mut pool = SymbolPool::new();
    pool.insert(
        f.clone(),
        Symbol::Function(function(
            &f,
            vec![
                ("w", Ty::Int),
                ("r", Ty::String),
                ("__baml_arg_0", Ty::Bool),
            ],
            Ty::Int,
        )),
    );
    let lib = flat(text(&generate(&pool), "src/lib.rs"));
    assert!(
        lib.contains(&flat(
            "let __baml_arg___0 = &w; let __baml_arg___1 = &r; let __baml_arg___2 = &__baml_arg_0;"
        )),
        "{lib}"
    );
    assert!(
        lib.contains(&flat("w.present(); w.i64(*__baml_arg___0);")),
        "{lib}"
    );
    assert!(
        lib.contains(&flat("w.present(); w.str(__baml_arg___1);")),
        "{lib}"
    );
}

#[test]
fn native_root_names_are_reserved_on_the_native_back_end_only() {
    let mut pool = SymbolPool::new();
    for root in ["library_path", "library_handle", "init_with_path"] {
        let f = name("user", &[], root);
        pool.insert(f.clone(), Symbol::Function(function(&f, vec![], Ty::Int)));
    }
    let native = text(&generate(&pool), "src/lib.rs").to_string();
    for root in ["library_path", "library_handle", "init_with_path"] {
        assert!(
            !native.contains(&format!("pub async fn {root}(")),
            "{native}"
        );
    }
    // The bridge back end declares none of them, so its names do not move.
    let bridge = to_source_code_for_backend(&pool, b"", None, &options(), Backend::Bridge);
    let bridge = text(&bridge, "src/lib.rs");
    for root in ["library_path", "library_handle", "init_with_path"] {
        assert!(
            bridge.contains(&format!("pub async fn {root}(")),
            "{bridge}"
        );
    }
}

#[test]
fn shapes_carry_literals_parameter_names_and_each_class_once() {
    let node = name("user", &[], "Node");
    let f = name("user", &[], "walk");
    let mut pool = SymbolPool::new();
    let node_ty = Ty::Class(node.clone(), Box::new([]));
    pool.insert(
        node.clone(),
        class(
            &node,
            vec![
                (
                    "kind",
                    Ty::Literal(
                        baml_base::Literal::String("leaf".into()),
                        baml_sdkgen_types::Freshness::Regular,
                    ),
                ),
                ("next", Ty::Union(vec![node_ty.clone(), Ty::Null].into())),
            ],
        ),
    );
    pool.insert(
        f.clone(),
        Symbol::Function(function(
            &f,
            vec![("a", node_ty.clone()), ("b", node_ty.clone())],
            node_ty,
        )),
    );
    let native = flat(text(&generate(&pool), "src/_native.rs"));
    assert!(
        native.contains(&flat(
            r#"shape: "(a:Node{kind:lit:\"leaf\",next:Node?},b:Node)->Node","#
        )),
        "{native}"
    );
}

#[test]
fn a_union_behind_an_alias_is_flattened_like_the_library() {
    // `type AB = A | B; f(x: AB | C)`: the library lists the members A, B, C.
    let (a, b, c) = (
        name("user", &[], "A"),
        name("user", &[], "B"),
        name("user", &[], "C"),
    );
    let ab = name("user", &[], "AB");
    let f = name("user", &[], "f");
    let mut pool = SymbolPool::new();
    for n in [&a, &b, &c] {
        pool.insert(n.clone(), class(n, vec![("v", Ty::Int)]));
    }
    let cls = |n: &Name| Ty::Class(n.clone(), Box::new([]));
    pool.insert(
        ab.clone(),
        Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
            name: ab.clone(),
            resolves_to: Ty::Union(vec![cls(&a), cls(&b)].into()),
            recursive: false,
            origin: origin(),
        }),
    );
    let arg = Ty::Union(vec![Ty::TypeAlias(ab), cls(&c)].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", arg.clone())], arg)),
    );
    let generated = generate(&pool);
    let native = flat(text(&generated, "src/_native.rs"));
    assert!(
        native.contains(&flat(
            r#"shape: "(x:<A{v:int}|B{v:int}|C{v:int}>)-><A|B|C>","#
        )),
        "{native} {:?}",
        generated
            .warnings
            .iter()
            .map(|w| (&w.fqn, &w.reason))
            .collect::<Vec<_>>()
    );
    // The two-member Rust enum reads the library's three indexes.
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains(&flat(
        "__index @ 0u32..=1u32 => { Self::AB(<crate::AB as ::baml_bridge::codec::DecodeMember>::decode_member(__index, r,)?,) }"
    )), "{lib}");
    assert!(
        lib.contains(&flat(
            "2u32 => Self::C(::baml_bridge::codec::Decode::decode(r)?)"
        )),
        "{lib}"
    );
}

#[test]
fn a_union_the_library_cannot_receive_is_skipped() {
    let f = name("user", &[], "lists");
    let mut pool = SymbolPool::new();
    let union = Ty::Union(vec![Ty::List(Box::new(Ty::String)), Ty::List(Box::new(Ty::Int))].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", union.clone())], Ty::Int)),
    );
    // As a result it is fine: the library sends the member index.
    let g = name("user", &[], "make_lists");
    pool.insert(g.clone(), Symbol::Function(function(&g, vec![], union)));
    let generated = generate(&pool);
    let skip = generated
        .warnings
        .iter()
        .find(|w| w.fqn.ends_with("lists") && !w.fqn.ends_with("make_lists"));
    assert!(
        skip.is_some_and(|w| w.reason.contains("refuses every such value")),
        "{:?}",
        generated.warnings
    );
    let lib = text(&generated, "src/lib.rs");
    assert!(!lib.contains("pub fn lists_sync"));
    assert!(lib.contains("pub fn make_lists_sync"));
}
