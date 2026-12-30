//! Unit tests of the native back end (`Backend::Native`): pools built by
//! hand, assertions on the generated text, in the style of `lib.rs`'s tests.

use std::path::PathBuf;

use baml_sdkgen_types::{
    Class, ClassCrossing, ClassProperty, Function, FunctionArgument, Name, Origin, Symbol,
    SymbolPool, Ty,
};
use pretty_assertions::assert_eq;

use crate::{
    Backend, ClientMode, DEFAULT_LIB_NAME, FileContent, Generated, NamingConvention,
    RustGenOptions, to_source_code_for_backend,
};

fn options() -> RustGenOptions {
    RustGenOptions {
        naming_convention: NamingConvention::PreserveCase,
        client_mode: ClientMode::Async,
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
    assert!("bridge".parse::<Backend>().is_err());
    assert_eq!("native".parse::<Backend>(), Ok(Backend::Native));
    assert!("boundary".parse::<Backend>().is_err());
    assert_eq!(Backend::default(), Backend::Native);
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
        !manifest.contains("baml_native") && !manifest.contains("baml_bridge"),
        "generated Cargo.toml must not depend on an external BAML runtime crate:\n{manifest}"
    );
    assert!(manifest.contains("libloading ="), "{manifest}");
    assert!(
        generated
            .files
            .contains_key(&PathBuf::from("src/baml_bridge/mod.rs"))
    );
    assert!(
        generated
            .files
            .contains_key(&PathBuf::from("src/baml_bridge/library.rs"))
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains("mod_native;"), "{lib}");
    assert!(lib.contains("pubmodbaml_bridge;"), "{lib}");
    assert!(lib.contains(
        "pubuse_native::{abi_info,init,init_with_config,init_with_path,library_handle,library_path,};"
    ));
    assert!(!lib.contains("_inlinedbaml"));
}

#[test]
fn native_manifest_has_no_external_baml_runtime_dependency() {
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
    let manifest = text(&generated, "Cargo.toml");
    assert!(!manifest.contains("baml_native"), "{manifest}");
    assert!(!manifest.contains("baml_bridge"), "{manifest}");
    assert!(manifest.contains("indexmap ="), "{manifest}");
    assert!(manifest.contains("serde_json ="), "{manifest}");
}

#[test]
fn class_codec_is_straight_line_in_field_order() {
    let (pool, _) = person_pool();
    let lib = flat(text(&generate(&pool), "src/lib.rs"));
    // The struct itself is the bridge back end's.
    assert!(lib.contains("pubstructPerson{pubname:::std::string::String,pubage:::core::primitive::i64,pubnick:::std::option::Option<::std::string::String>,pubtags:::std::vec::Vec<::std::string::String>,}"), "{lib}");
    assert!(
        lib.contains(&flat(
            "impl crate::baml_bridge::codec::Encode for Person {
            fn encode(&self, __w: &mut crate::baml_bridge::Writer<'_>) {
                if !__w.enter() { return; }
                __w.str(&self.name);
                __w.i64(self.age);
                match &self.nick {
                    ::std::option::Option::Some(__some) => { __w.bool(true); __w.str(__some); }
                    ::std::option::Option::None => __w.bool(false),
                }
                __w.count(self.tags.len());
                for __item in self.tags.iter() { __w.str(__item); }
                __w.leave();
            }
        }"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat(
        "Self { name: __r.string()?, age: __r.i64()?,
                nick: if __r.bool()? { ::std::option::Option::Some(__r.string()?) } else { ::std::option::Option::None },"
    )), "{lib}");
    // Self-describing: tag 10, the library's id of type number 0.
    assert!(lib.contains(&flat(
        "__w.u8(crate::baml_bridge::tag::INSTANCE); let __id = __w.type_id(0usize); __w.u32(__id);"
    )));
}

#[test]
fn function_bodies_call_the_library_by_number_with_a_checked_shape() {
    let (pool, _) = person_pool();
    let generated = generate(&pool);
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(!lib.contains("birthday_sync"), "{lib}");
    assert!(
        lib.contains(&flat(
            "pub async fn birthday<'__baml_a>(p: impl ::std::convert::Into<crate::PersonArg<'__baml_a>>"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat(
        ".call_ref(0usize, crate::baml_bridge::CallOptions::new(),"
    )));
    assert!(
        lib.contains(&flat(
            "|__r: &mut crate::baml_bridge::Reader<'_>| <crate::PersonRef as crate::baml_bridge::DecodeRef>::decode_ref(__r,),"
        )),
        "{lib}"
    );
    let native = flat(text(&generated, "src/_native.rs"));
    assert!(
        native.contains(&flat(
            "crate::baml_bridge::FunctionDecl { name: \"birthday\", shape: \"(p:@Person)->@Person\","
        )),
        "{native}"
    );
    assert!(native.contains(&flat(
        "types: &[crate::baml_bridge::TypeDecl { name: \"Person\", shape: \"{name:string,age:int,nick:string?,tags:string[]}\","
    )), "{native}");
    assert!(native.contains(&flat(
        "crate::baml_bridge::LibrarySlot::new(&PROGRAM, \"baml_sdk\", \"BAML_SDK_LIBRARY\""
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
        lib.contains(&flat(
            "pub async fn echo_unknown(x: crate::baml_bridge::Value"
        )),
        "{lib}"
    );
    assert!(!lib.contains("echo_unknown_sync"), "{lib}");
    assert!(lib.contains(&flat("-> ::std::result::Result<crate::baml_bridge::Value,")));
    assert!(lib.contains(&flat("crate::baml_bridge::encode_dynamic(&x, __w);")));
    assert!(
        lib.contains(&flat(
            "|__r: &mut crate::baml_bridge::Reader<'_>| <crate::baml_bridge::Value as crate::baml_bridge::DecodeRef>::decode_ref(__r,)"
        )),
        "{lib}"
    );
}

#[test]
fn union_parameters_name_their_member_and_are_read_by_index() {
    let f = name("user", &[], "pick");
    let mut pool = SymbolPool::new();
    let union = Ty::Union(vec![Ty::Int, Ty::String].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", union.clone())], union)),
    );
    let lib = flat(text(&generate(&pool), "src/lib.rs"));
    // Host to library, typed or self-describing, the member is named:
    // tag 16, its index, its typed value.
    assert!(
        lib.contains(&flat(
            "__w.u8(crate::baml_bridge::tag::MEMBER);
            __w.u32(crate::baml_bridge::codec::EncodeMember::member(self));
            crate::baml_bridge::codec::EncodeMember::encode_member_value(self, __w);"
        )),
        "{lib}"
    );
    assert!(
        lib.contains(&flat(
            "match self { Self::Int(__value) => 0u32, Self::String(__value) => 1u32, }"
        )),
        "{lib}"
    );
    assert!(
        lib.contains(&flat(
            "match self { Self::Int(__value) => { __w.i64(*__value); } Self::String(__value) => { __w.str(__value); } }"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat(
        "0u32 => Self::Int(__r.i64()?), 1u32 => Self::String(__r.string()?),"
    )));
}

#[test]
fn what_the_library_cannot_run_is_skipped_with_a_reason_and_generics_are_not() {
    let mut pool = SymbolPool::new();
    let reflected = name("user", &[], "extract");
    pool.insert(
        reflected.clone(),
        Symbol::Function(function(&reflected, vec![("shape", Ty::Type)], Ty::String)),
    );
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
    assert!(
        reason("extract").contains("needs a handle"),
        "{}",
        reason("extract")
    );
    // A function of another package is generated: callable when the library
    // exports it, "not available natively" otherwise.
    assert!(
        generated
            .warnings
            .iter()
            .all(|w| !w.fqn.ends_with("now_ms"))
    );
    assert!(text(&generated, "src/baml/time/mod.rs").contains("pub async fn now_ms"));
    assert!(!text(&generated, "src/baml/time/mod.rs").contains("now_ms_sync"));
    let lib = text(&generated, "src/lib.rs");
    assert!(!lib.contains("fn extract"));
    // A generic function is generated: instantiated with its Rust type
    // arguments, then its derived function called.
    assert!(generated.warnings.iter().all(|w| !w.fqn.ends_with("ident")));
    assert!(lib.contains("pub async fn ident"));
    assert!(!lib.contains("ident_sync"));
    assert!(lib.contains("call_generic"));
}

#[test]
fn handle_classes_and_methods_are_generated() {
    let mut pool = SymbolPool::new();
    let opaque = name("user", &[], "Socket");
    let Symbol::Class(mut opaque_class) = class(&opaque, vec![("_fd", Ty::Int)]) else {
        unreachable!()
    };
    opaque_class.crossing = ClassCrossing::Opaque;
    opaque_class
        .instance_methods
        .push(function(&name("user", &[], "fd"), vec![], Ty::Int));
    pool.insert(opaque.clone(), Symbol::Class(opaque_class));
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
    let open = name("user", &[], "open");
    pool.insert(
        open.clone(),
        Symbol::Function(function(&open, vec![], Ty::Class(opaque, Box::new([])))),
    );
    let generated = generate(&pool);
    assert!(
        !generated.warnings.iter().any(|w| w.fqn.contains("Socket")
            || w.fqn.contains("Counter")
            || w.fqn.ends_with("open")),
        "{:?}",
        generated.warnings
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    // The opaque class owns a handle; its method sends it as `self`.
    assert!(
        lib.contains(&flat("pub struct Socket(crate::baml_bridge::Handle);")),
        "{lib}"
    );
    assert!(lib.contains(&flat("__w.handle(&self.0);")), "{lib}");
    assert!(lib.contains(&flat("pub async fn fd(&self")), "{lib}");
    assert!(lib.contains(&flat("pub async fn zero(")), "{lib}");
    assert!(!lib.contains("fd_sync"), "{lib}");
    assert!(!lib.contains("zero_sync"), "{lib}");
    let native = flat(text(&generated, "src/_native.rs"));
    assert!(
        native.contains(&flat(r#"name: "Socket.fd", shape: "(self:@Socket)->int""#)),
        "{native}"
    );
    assert!(
        native.contains(&flat(r#"name: "Socket", shape: "!opaque""#)),
        "{native}"
    );
}

#[test]
fn default_backend_output_is_native() {
    let (pool, _) = person_pool();
    let old = crate::to_source_code_with_bytecode(&pool, b"bytes", &options());
    let new = to_source_code_for_backend(&pool, b"bytes", None, &options(), Backend::Native);
    assert_eq!(old.files, new.files);
}

#[test]
fn generated_locals_never_shadow_a_parameter() {
    // The generator's names in the closures carry the `__` prefix, so a
    // parameter named `w` or `r` is used under its own name; one that starts
    // with `__` is bound under that name with `_` appended.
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
            "pub async fn f<'__baml_a>(w: ::core::primitive::i64, r: impl ::std::convert::Into<crate::baml_bridge::StringArg<'__baml_a>>, __baml_arg_0: ::core::primitive::bool"
        )),
        "{lib}"
    );
    assert!(
        lib.contains(&flat(
            "crate::baml_bridge::EncodeMixed::encode_mixed(&w, __w);"
        )),
        "{lib}"
    );
    assert!(
        lib.contains(&flat(
            "crate::baml_bridge::EncodeMixed::encode_arg(&r, __w);"
        )),
        "{lib}"
    );
}

#[test]
fn native_root_names_are_reserved_on_the_native_back_end_only() {
    let mut pool = SymbolPool::new();
    for root in [
        "library_path",
        "library_handle",
        "init_with_path",
        "init_with_config",
    ] {
        let f = name("user", &[], root);
        pool.insert(f.clone(), Symbol::Function(function(&f, vec![], Ty::Int)));
    }
    let native = text(&generate(&pool), "src/lib.rs").to_string();
    for root in [
        "library_path",
        "library_handle",
        "init_with_path",
        "init_with_config",
    ] {
        assert!(
            !native.contains(&format!("pub async fn {root}(")),
            "{native}"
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
        native.contains(&flat(r#"shape: "(a:@Node,b:@Node)->@Node","#)),
        "{native}"
    );
    // The class's own shape carries the literal's value.
    assert!(
        native.contains(&flat(
            r#"crate::baml_bridge::TypeDecl { name: "Node", shape: "{kind:lit:\"leaf\",next:@Node?}","#
        )),
        "{native}"
    );
}

#[test]
fn a_class_holding_a_handle_class_has_no_serde() {
    // `Secret` is opaque (a `rust class`): a handle natively (no serde
    // impls), so `Envelope { secret: Secret }` cannot derive serde;
    // `Plain { n: int }` still does.
    let secret = name("user", &[], "Secret");
    let envelope = name("user", &[], "Envelope");
    let plain = name("user", &[], "Plain");
    let f = name("user", &[], "open");
    let mut pool = SymbolPool::new();
    let mut opaque = class(&secret, vec![("_id", Ty::Int)]);
    if let Symbol::Class(c) = &mut opaque {
        c.crossing = ClassCrossing::Opaque;
    }
    pool.insert(secret.clone(), opaque);
    pool.insert(
        envelope.clone(),
        class(
            &envelope,
            vec![
                ("secret", Ty::Class(secret, Box::new([]))),
                ("plain", Ty::Class(plain.clone(), Box::new([]))),
            ],
        ),
    );
    pool.insert(plain.clone(), class(&plain, vec![("n", Ty::Int)]));
    pool.insert(
        f.clone(),
        Symbol::Function(function(
            &f,
            vec![("e", Ty::Class(envelope.clone(), Box::new([])))],
            Ty::Class(envelope, Box::new([])),
        )),
    );
    let generated = generate(&pool);
    let lib = text(&generated, "src/lib.rs");
    let derives_before = |item: &str| {
        let at = lib
            .find(item)
            .unwrap_or_else(|| panic!("no `{item}` in {lib}"));
        let start = lib[..at].rfind("\n\n").unwrap_or(0);
        lib[start..at].contains("::serde::Serialize")
    };
    assert!(!derives_before("pub struct Envelope"), "{lib}");
    assert!(derives_before("pub struct Plain"), "{lib}");
}

#[test]
fn a_skipped_alias_is_named_as_skipped_not_recursive() {
    // `type G = Missing`: the alias is skipped (it references a type the
    // pool lacks); a function taking it says that, not "recursive alias".
    let g = name("user", &[], "G");
    let f = name("user", &[], "takes_g");
    let mut pool = SymbolPool::new();
    pool.insert(
        g.clone(),
        Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
            name: g.clone(),
            resolves_to: Ty::Class(name("user", &[], "Missing"), Box::new([])),
            recursive: false,
            origin: origin(),
        }),
    );
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", Ty::TypeAlias(g))], Ty::Int)),
    );
    let generated = generate(&pool);
    let reason = generated
        .warnings
        .iter()
        .find(|__w| __w.fqn.ends_with("takes_g"))
        .map(|__w| __w.reason.clone())
        .unwrap_or_else(|| panic!("no skip for takes_g: {:?}", generated.warnings));
    assert!(reason.contains("references skipped type `"), "{reason}");
    assert!(!reason.contains("recursive"), "{reason}");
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
        native.contains(&flat(r#"shape: "(x:<@A|@B|@C>)-><@A|@B|@C>","#)),
        "{native} {:?}",
        generated
            .warnings
            .iter()
            .map(|__w| (&__w.fqn, &__w.reason))
            .collect::<Vec<_>>()
    );
    // The alias is spliced: one enum of the three members.
    let lib = flat(text(&generated, "src/lib.rs"));
    for (i, member) in ["A", "B", "C"].iter().enumerate() {
        assert!(
            lib.contains(&flat(&format!(
                "{i}u32 => Self::{member}(crate::baml_bridge::codec::Decode::decode(__r)?)"
            ))),
            "{lib}"
        );
    }
    assert!(lib.contains("pubtypeAB=crate::AOrB;"), "{lib}");
    assert!(lib.contains("pubenumAOrBOrC{"), "{lib}");
}

#[test]
fn a_union_of_two_lists_names_its_member() {
    let f = name("user", &[], "lists");
    let mut pool = SymbolPool::new();
    let union = Ty::Union(vec![Ty::List(Box::new(Ty::String)), Ty::List(Box::new(Ty::Int))].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", union.clone())], Ty::Int)),
    );
    let g = name("user", &[], "make_lists");
    pool.insert(g.clone(), Symbol::Function(function(&g, vec![], union)));
    let generated = generate(&pool);
    assert!(
        !generated
            .warnings
            .iter()
            .any(|__w| __w.fqn.ends_with("lists")),
        "{:?}",
        generated.warnings
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains("pubasyncfnlists"), "{lib}");
    assert!(lib.contains("pubasyncfnmake_lists"), "{lib}");
    // Host to library the member is named: tag 16 and its index.
    assert!(
        lib.contains(&flat("__w.u8(crate::baml_bridge::tag::MEMBER);")),
        "{lib}"
    );
    // Members are numbered in the canonical order (rule 9): `int[]` before
    // `string[]`, however the union is written.
    assert!(
        lib.contains(&flat("Self::IntList(__value) => 0u32,")),
        "{lib}"
    );
}

fn alias(n: &Name, ty: Ty) -> Symbol {
    Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
        name: n.clone(),
        resolves_to: ty,
        recursive: false,
        origin: origin(),
    })
}

#[test]
fn a_union_with_a_nullable_member_carries_its_own_presence_byte() {
    // `type OIS = (int | string)?; class OptU { v: OIS | bool }`: the library
    // describes the field as an optional union; the Rust enum's `OIS`
    // variant holds an `Option`, whose `None` is the null.
    let ois = name("user", &[], "OIS");
    let opt_u = name("user", &[], "OptU");
    let f = name("user", &[], "f");
    let mut pool = SymbolPool::new();
    pool.insert(
        ois.clone(),
        alias(&ois, Ty::Union(vec![Ty::Int, Ty::String, Ty::Null].into())),
    );
    let field = Ty::Union(vec![Ty::TypeAlias(ois), Ty::Bool].into());
    pool.insert(opt_u.clone(), class(&opt_u, vec![("v", field.clone())]));
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", field.clone())], field)),
    );
    let generated = generate(&pool);
    assert!(
        generated
            .warnings
            .iter()
            .all(|__w| __w.fqn.rsplit('.').next() != Some("f")),
        "{:?}",
        generated.warnings
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    // `null` inside the alias is the whole union's: the field is an optional
    // of the flat union of the rest.
    assert!(
        lib.contains("pubv:::std::option::Option<crate::BoolOrIntOrString>"),
        "{lib}"
    );
    assert!(lib.contains("pubenumBoolOrIntOrString{"), "{lib}");
}

#[test]
fn primitive_types_are_named_by_full_path() {
    // A class named `u32` or `str` must not change what generated code means.
    let u32_class = name("user", &[], "u32");
    let f = name("user", &[], "f");
    let mut pool = SymbolPool::new();
    pool.insert(u32_class.clone(), class(&u32_class, vec![("x", Ty::Int)]));
    let union = Ty::Union(vec![Ty::Int, Ty::String].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", union.clone())], union)),
    );
    let generated = generate(&pool);
    for path in ["src/lib.rs", "src/_native.rs"] {
        let src = text(&generated, path);
        for bare in [
            "index: u32",
            "-> u64",
            "Option<u32>",
            "timeout: u32",
            "AsRef::<str>",
        ] {
            assert!(!src.contains(bare), "{path} names `{bare}`:\n{src}");
        }
    }
}

#[test]
fn bigint_literals_are_literal_types_and_are_checked_on_the_host() {
    let f = name("user", &[], "big5");
    let mut pool = SymbolPool::new();
    let lit = Ty::Literal(
        baml_base::Literal::Bigint("5".parse().unwrap()),
        baml_sdkgen_types::Freshness::Regular,
    );
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", lit.clone())], lit)),
    );
    let generated = generate(&pool);
    let native = flat(text(&generated, "src/_native.rs"));
    assert!(
        native.contains(&flat(r#"shape: "(x:lit:5n)->lit:5n","#)),
        "{native}"
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains(&flat("__w.invalid(\"5n\");")), "{lib}");
    assert!(lib.contains(&flat("__w.bigint(&x);")), "{lib}");
    // The result's value is checked too.
    assert!(
        lib.contains(&flat("let __value = __r.bigint()?; if __value != <crate::baml_bridge::BigInt as ::std::str::FromStr>::from_str(\"5\").unwrap_or_default() {")),
        "{lib}"
    );
}

#[test]
fn a_class_with_a_private_field_crosses_by_its_fields() {
    // `baml.time.Duration { _nanoseconds: bigint }`: only a `rust class` is a
    // handle; a class with an underscore field crosses by its fields, as the
    // library describes it.
    let duration = name("baml", &["time"], "Duration");
    let f = name("user", &[], "wait");
    let mut pool = SymbolPool::new();
    pool.insert(
        duration.clone(),
        class(&duration, vec![("_nanoseconds", Ty::Bigint)]),
    );
    pool.insert(
        f.clone(),
        Symbol::Function(function(
            &f,
            vec![("d", Ty::Class(duration, Box::new([])))],
            Ty::Int,
        )),
    );
    let generated = generate(&pool);
    assert!(
        !generated.warnings.iter().any(|w| w.fqn.ends_with("wait")),
        "{:?}",
        generated.warnings
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains("pubasyncfnwait"), "{lib}");
    let all: String = generated
        .files
        .values()
        .filter_map(|content| match content {
            FileContent::Text(text) => Some(flat(text)),
            FileContent::Binary(_) => None,
        })
        .collect();
    assert!(
        all.contains(&flat(
            "pub struct Duration { pub _nanoseconds: crate::baml_bridge::BigInt, }"
        )),
        "{all}"
    );
    assert!(
        all.contains(&flat(r#"shape: "{_nanoseconds:bigint}""#)),
        "{all}"
    );
}

#[test]
fn native_root_renames_are_reported() {
    let f = name("user", &[], "library_path");
    let mut pool = SymbolPool::new();
    pool.insert(f.clone(), Symbol::Function(function(&f, vec![], Ty::Int)));
    let generated = generate(&pool);
    assert_eq!(generated.renames.len(), 1, "{:?}", generated.renames);
    assert_eq!(generated.renames[0].original, "library_path");
    assert_ne!(generated.renames[0].generated, "library_path");
}

#[test]
fn a_member_repeated_through_an_alias_is_listed_once() {
    // `type A1 = int | bool; f(x: A1 | bool) -> A1 | bool`: the library
    // lists `int | bool`, and `bool` belongs to `A1`.
    let a1 = name("user", &[], "A1");
    let f = name("user", &[], "f");
    let mut pool = SymbolPool::new();
    pool.insert(
        a1.clone(),
        Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
            name: a1.clone(),
            resolves_to: Ty::Union(vec![Ty::Int, Ty::Bool].into()),
            recursive: false,
            origin: origin(),
        }),
    );
    let arg = Ty::Union(vec![Ty::TypeAlias(a1), Ty::Bool].into());
    pool.insert(
        f.clone(),
        Symbol::Function(function(&f, vec![("x", arg.clone())], arg)),
    );
    let generated = generate(&pool);
    let native = flat(text(&generated, "src/_native.rs"));
    assert!(
        native.contains(&flat(r#"shape: "(x:<bool|int>)-><bool|int>","#)),
        "{native}"
    );
    let lib = flat(text(&generated, "src/lib.rs"));
    // The alias is spliced and the repeated `bool` dropped: `bool | int`.
    assert!(lib.contains("pubenumBoolOrInt{"), "{lib}");
    assert!(!lib.contains("Self::A1("), "{lib}");
}

/// A callback parameter's two generics are named after it, as its effect
/// parameter is (`cb` → `CbFn`, `CbFnMarker`, `CbError`), apart from a
/// declared generic of the same name.
#[test]
fn callback_generics_are_named_after_their_parameter() {
    let effect = Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
        1,
        baml_base::Name::new("__effect_param_0"),
    ));
    let callback = Ty::Function {
        params: Box::new([]),
        ret: Box::new(Ty::Int),
        throws: Box::new(effect.clone()),
    };
    let mut pool = SymbolPool::new();
    let apply = name("user", &[], "apply");
    let mut f = function(&apply, vec![("cb", callback.clone())], Ty::Int);
    f.throws = Some(effect.clone());
    pool.insert(apply, Symbol::Function(f));
    let clash = name("user", &[], "clash");
    let mut f = function(
        &clash,
        vec![
            ("cb", callback),
            (
                "x",
                Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                    0,
                    baml_base::Name::new("CbFn"),
                )),
            ),
        ],
        Ty::Int,
    );
    f.generic_params = vec![baml_base::Name::new("CbFn")];
    f.throws = Some(effect);
    pool.insert(clash, Symbol::Function(f));
    let generated = generate(&pool);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat(text(&generated, "src/lib.rs"))
        .replace(",>", ">")
        .replace(",)", ")");
    assert!(
        lib.contains("pubasyncfnapply<CbError:crate::baml_bridge::BamlThrows,CbFn:crate::baml_bridge::HostCallback<(),::core::primitive::i64,CbFnMarker,Throws=CbError>,CbFnMarker>(cb:CbFn)"),
        "{lib}"
    );
    assert!(lib.contains("CbFn_:crate::baml_bridge::HostCallback<(),::core::primitive::i64,CbFn_Marker,Throws=CbError>"), "{lib}");
    assert!(lib.contains("(cb:CbFn_,x:CbFn)"), "{lib}");
    assert!(!lib.contains("__BamlCb"), "{lib}");
}

fn recursive_alias(n: &Name, ty: Ty) -> Symbol {
    Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
        name: n.clone(),
        resolves_to: ty,
        recursive: true,
        origin: origin(),
    })
}

/// `alias_cases.baml` (review/union-names): one enum per distinct union,
/// named by its members; aliases stay `pub type`s; a spliced alias converts
/// into the wider union; the previous name stays, deprecated. Both back
/// ends share the type code.
#[test]
fn unions_are_flat_and_named_by_their_members() {
    let another = name("user", &[], "AnotherAlias");
    let same = name("user", &[], "SameAsAnother");
    let wide = name("user", &[], "Alias");
    let klass = name("user", &[], "Klass");
    let f = name("user", &[], "use_alias");
    let g = name("user", &[], "others");
    let mut pool = SymbolPool::new();
    pool.insert(
        another.clone(),
        alias(&another, Ty::Union(vec![Ty::String, Ty::Bool].into())),
    );
    pool.insert(
        same.clone(),
        alias(&same, Ty::Union(vec![Ty::Bool, Ty::String].into())),
    );
    pool.insert(
        wide.clone(),
        alias(
            &wide,
            Ty::Union(
                vec![
                    Ty::TypeAlias(another.clone()),
                    Ty::Class(klass.clone(), Box::new([])),
                    Ty::Int,
                ]
                .into(),
            ),
        ),
    );
    pool.insert(klass.clone(), class(&klass, vec![("t", Ty::Int)]));
    pool.insert(
        f.clone(),
        Symbol::Function(function(
            &f,
            vec![("a", Ty::TypeAlias(wide))],
            Ty::TypeAlias(another),
        )),
    );
    pool.insert(
        g.clone(),
        Symbol::Function(function(&g, vec![("a", Ty::TypeAlias(same))], Ty::Int)),
    );
    for backend in [Backend::Native] {
        let generated = to_source_code_for_backend(&pool, b"", None, &options(), backend);
        assert!(
            generated.warnings.is_empty(),
            "{backend:?}: {:?}",
            generated.warnings
        );
        let lib = flat(text(&generated, "src/lib.rs"));
        for expected in [
            "pubtypeAnotherAlias=crate::BoolOrString;",
            "pubtypeSameAsAnother=crate::BoolOrString;",
            "pubtypeAlias=crate::BoolOrIntOrKlassOrString;",
            "pubenumBoolOrIntOrKlassOrString{Bool(::core::primitive::bool),\
             Int(::core::primitive::i64),Klass(crate::Klass),String(::std::string::String),}",
            "impl::std::convert::From<crate::BoolOrString>forBoolOrIntOrKlassOrString{",
            "pubtypeStringOrBool=BoolOrString;",
        ] {
            assert!(
                lib.contains(expected),
                "{backend:?}: missing `{expected}` in {lib}"
            );
        }
        assert_eq!(
            lib.matches("pubenumBoolOrString{").count(),
            1,
            "{backend:?}: {lib}"
        );
    }
}

/// `edge_cases.baml`: literal members of every kind, a recursive alias of
/// a union (its enum breaks the cycle) and one of a list (a struct).
#[test]
fn literal_unions_and_recursive_aliases_are_represented() {
    let flag = name("user", &[], "Flag");
    let rec = name("user", &[], "RecList");
    let nested = name("user", &[], "Nested");
    let flip = name("user", &[], "flip");
    let depth = name("user", &[], "depth");
    let nest = name("user", &[], "nest");
    let literal =
        |value: baml_base::Literal| Ty::Literal(value, baml_sdkgen_types::Freshness::Regular);
    let mut pool = SymbolPool::new();
    pool.insert(
        flag.clone(),
        alias(
            &flag,
            Ty::Union(
                vec![
                    literal(baml_base::Literal::String("active".into())),
                    literal(baml_base::Literal::Int(1)),
                    literal(baml_base::Literal::Bool(true)),
                ]
                .into(),
            ),
        ),
    );
    pool.insert(
        rec.clone(),
        recursive_alias(
            &rec,
            Ty::Union(vec![Ty::Int, Ty::List(Box::new(Ty::TypeAlias(rec.clone())))].into()),
        ),
    );
    pool.insert(
        nested.clone(),
        recursive_alias(&nested, Ty::List(Box::new(Ty::TypeAlias(nested.clone())))),
    );
    for (f, ty) in [(&flip, &flag), (&depth, &rec), (&nest, &nested)] {
        pool.insert(
            f.clone(),
            Symbol::Function(function(
                f,
                vec![("x", Ty::TypeAlias(ty.clone()))],
                Ty::TypeAlias(ty.clone()),
            )),
        );
    }
    for backend in [Backend::Native] {
        let generated = to_source_code_for_backend(&pool, b"", None, &options(), backend);
        assert!(
            generated.warnings.is_empty(),
            "{backend:?}: {:?}",
            generated.warnings
        );
        let lib = flat(text(&generated, "src/lib.rs"));
        for expected in [
            "pubenumActiveOrInt1OrTrue{Active,Int1,True,}",
            "pubtypeRecList=crate::IntOrRecListList;",
            "RecListList(::std::vec::Vec<crate::RecList>)",
            "pubstructNested(pub::std::vec::Vec<crate::Nested>);",
            "pubasyncfnflip(",
            "pubasyncfndepth(",
            "pubasyncfnnest(",
        ] {
            assert!(
                lib.contains(expected),
                "{backend:?}: missing `{expected}` in {lib}"
            );
        }
        if backend == Backend::Native {
            // The library describes an alias's references to itself as
            // `unknown`; they cross self-describing.
            let native = flat(text(&generated, "src/_native.rs"));
            for expected in [
                r#"shape:"(x:<int|unknown[]>)-><int|unknown[]>""#,
                r#"shape:"(x:unknown[])->unknown[]""#,
            ] {
                assert!(
                    native.contains(expected),
                    "missing `{expected}` in {native}"
                );
            }
            // A self-reference is written without the member form.
            assert!(
                lib.contains(
                    "for__itemin__value.iter(){crate::IntOrRecListList::__encode_plain(__item,__w);"
                ) && lib.contains(
                    "<crate::RecListascrate::baml_bridge::codec::FromDynamic>::from_dynamic("
                ),
                "{lib}"
            );
            // Comment [16]: recursive newtype implements `BamlType`.
            assert!(
                lib.contains("implcrate::baml_bridge::codec::BamlTypeforNested{"),
                "{lib}"
            );
            // Comment [17]: recursive encoders guard depth with `__w.enter()` / `__w.leave()`.
            assert!(
                lib.contains("pubfn__encode_plain(&self,__w:&mutcrate::baml_bridge::Writer<'_>){if!__w.enter(){return;}"),
                "{lib}"
            );
        }
    }
}

#[test]
fn function_field_nested_unions_and_constructor_keyword_params_compile_cleanly() {
    let holder = name("user", &[], "Holder");
    let kw = name("user", &[], "Kw");
    let cb_ty = Ty::Function {
        params: Box::new([baml_sdkgen_types::CallableParam {
            name: None,
            ty: Ty::Union(vec![Ty::Int, Ty::String].into()),
            mode: baml_sdkgen_types::CodegenFunctionParamMode::Required,
        }]),
        ret: Box::new(Ty::Int),
        throws: Box::new(Ty::List(Box::new(Ty::String))),
    };
    let mut pool = SymbolPool::new();
    pool.insert(holder.clone(), class(&holder, vec![("cb", cb_ty)]));
    pool.insert(
        kw.clone(),
        class(&kw, vec![("Crate", Ty::Int), ("crate_", Ty::Int)]),
    );
    let generated = generate(&pool);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat(text(&generated, "src/lib.rs"));
    let native = flat(text(&generated, "src/_native.rs"));
    // Comment [12]: nested `int | string` inside function field synthesized `IntOrString`.
    assert!(lib.contains("pubenumIntOrString{"), "{lib}");
    assert!(
        lib.contains("pubcb:crate::baml_bridge::BamlFunction<(crate::IntOrString,),"),
        "{lib}"
    );
    // Comment [3]: throws type in function shape is delimited with `^{...}`.
    assert!(
        native.contains(r#"shape:"{cb:fn(<int|string>)->int^{string[]}}""#),
        "{native}"
    );
    // Comment [13]: `Crate` and `crate_` constructor params do not collide after normalization.
    let lib_no_trailing = lib.replace(",)", ")");
    assert!(
        lib_no_trailing
            .contains("pubfnnew(crate__:::core::primitive::i64,crate_:::core::primitive::i64)"),
        "{lib_no_trailing}"
    );
}

#[test]
fn interface_methods_and_hidden_bindings_avoid_collisions() {
    use baml_sdkgen_types::{
        Implementation, ImplementationMethod, Interface, InterfaceMethod, MethodAccess,
    };

    let animal = name("user", &[], "Animal");
    let dog = name("user", &[], "Dog");
    let read_fn = function(
        &name("user", &[], "read"),
        vec![("crate", Ty::Int), ("crate_", Ty::Int)],
        Ty::Int,
    );
    let read_sync_fn = function(&name("user", &[], "read_sync"), vec![], Ty::Int);
    let speak_fn = function(&name("user", &[], "speak"), vec![], Ty::String);

    let Symbol::Class(mut dog_class) = class(&dog, vec![("name", Ty::String)]) else {
        unreachable!();
    };
    // Authored method whose name would collide with `__animal_speak`.
    dog_class.instance_methods.push(function(
        &name("user", &[], "__animal_speak"),
        vec![],
        Ty::Int,
    ));

    let iface = Interface {
        name: animal.clone(),
        self_param: baml_base::Name::new("Self"),
        requires: Vec::new(),
        fields: Vec::new(),
        generic_params: Vec::new(),
        associated_types: Vec::new(),
        methods: vec![
            InterfaceMethod {
                function: read_fn.clone(),
                is_instance: true,
                default: false,
            },
            InterfaceMethod {
                function: read_sync_fn.clone(),
                is_instance: true,
                default: false,
            },
            InterfaceMethod {
                function: speak_fn.clone(),
                is_instance: true,
                default: false,
            },
        ],
        implementations: vec![Implementation {
            generic_params: Vec::new(),
            for_ty: Ty::Class(dog.clone(), Box::new([])),
            interface_args: Vec::new(),
            associated_types: Vec::new(),
            methods: vec![
                ImplementationMethod {
                    function: read_fn,
                    is_instance: true,
                    default: false,
                    access: MethodAccess::Plain,
                },
                ImplementationMethod {
                    function: read_sync_fn,
                    is_instance: true,
                    default: false,
                    access: MethodAccess::Plain,
                },
                ImplementationMethod {
                    function: speak_fn,
                    is_instance: true,
                    default: false,
                    access: MethodAccess::Plain,
                },
            ],
        }],
        origin: origin(),
    };

    let mut pool = SymbolPool::new();
    pool.insert(dog, Symbol::Class(dog_class));
    pool.insert(animal, Symbol::Interface(iface));

    let generated = generate(&pool);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat(text(&generated, "src/lib.rs")).replace(",)", ")");
    let native = flat(text(&generated, "src/_native.rs"));

    // Comment [14]: `crate` and `crate_` parameter names are allocated distinctly.
    assert!(
        lib.contains("fnread(&self,crate__:::core::primitive::i64,crate_:::core::primitive::i64)"),
        "{lib}"
    );
    // Authored `read_sync` method keeps its name; no synthesized `_sync` twins exist.
    assert!(lib.contains("fnread_sync(&self)"), "{lib}");
    assert!(!lib.contains("fnread_sync_sync("), "{lib}");
    // Comment [18]: authored `__animal_speak` keeps `Dog.__animal_speak`; hidden binding
    // is renamed to `__animal_speak_` targeting `<Dog as Animal>.speak`.
    assert!(native.contains(r#"name:"Dog.__animal_speak""#), "{native}");
    assert!(native.contains(r#"name:"<DogasAnimal>.speak""#), "{native}");
    assert!(lib.contains("self.__animal_speak_()"), "{lib}");
}

#[test]
fn sync_client_mode_emits_unsuffixed_sync_bindings() {
    let (pool, _) = person_pool();
    let generated = to_source_code_for_backend(
        &pool,
        b"",
        None,
        &RustGenOptions {
            client_mode: ClientMode::Sync,
            ..options()
        },
        Backend::Native,
    );
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat(text(&generated, "src/lib.rs"));
    assert!(lib.contains("pubfnbirthday<'__baml_a>("), "{lib}");
    assert!(
        lib.contains("pubfnbirthday_with_options<'__baml_a>("),
        "{lib}"
    );
    assert!(lib.contains(".call_ref_sync("), "{lib}");
    assert!(lib.contains("pubstructPersonRef("), "{lib}");
    assert!(lib.contains("pubenumPersonArg<'a>"), "{lib}");
    assert!(!lib.contains("pubasyncfnbirthday("), "{lib}");
    assert!(!lib.contains("birthday_sync"), "{lib}");
    assert!(!lib.contains(".await"), "{lib}");
}
