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
        explicit_name: None,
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
        explicit_name: None,
        constructible: true,
        crossing: ClassCrossing::Fields,
        name: n.clone(),
        generic_params: Vec::new(),
        docstring: None,
        properties: fields
            .into_iter()
            .map(|(field, ty)| ClassProperty {
                explicit_name: None,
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

fn flat_sig(src: &str) -> String {
    flat(src).replace(",)", ")").replace(",>", ">")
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
    let lib = flat_sig(text(&generate(&pool), "src/lib.rs"));
    // Single handle struct: no plain serde struct, no PersonRef/PersonArg split.
    assert!(
        lib.contains("pubstructPerson(crate::baml_bridge::ObjectHandle);"),
        "{lib}"
    );
    assert!(!lib.contains("pubstructPersonRef"), "{lib}");
    assert!(!lib.contains("pubenumPersonArg"), "{lib}");
    assert!(!lib.contains("__baml_encode_field_slots"), "{lib}");
    assert!(!lib.contains("alloc_temp_instance"), "{lib}");
    assert!(!lib.contains("decode_instance_handle"), "{lib}");
    assert!(!lib.contains("from_rust"), "{lib}");
    assert!(!lib.contains("to_rust"), "{lib}");
    assert!(
        lib.contains(&flat_sig(
            "crate::baml_bridge::ObjectHandle::alloc(__linked, __type_id, |__w| {
                __w.count(4usize);"
        )),
        "{lib}"
    );
    assert!(
        lib.contains(&flat_sig(
            "read_ref_instance_dynamic(__r, 0usize, \"Person\")"
        )),
        "{lib}"
    );
    assert!(
        lib.contains("pubfnname(&self)->::std::result::Result<::std::string::String,"),
        "{lib}"
    );
    assert!(
        lib.contains(
            "pubfnset_name(&self,value:impl::core::convert::AsRef<::core::primitive::str>"
        ),
        "{lib}"
    );
    assert!(lib.contains("pubfnclear_nick(&self)"), "{lib}");
    assert!(
        lib.contains("pubfntags(&self)->::std::result::Result<crate::baml_bridge::ListRef<::std::string::String>,"),
        "{lib}"
    );
}

#[test]
fn function_bodies_call_the_library_by_number_with_a_checked_shape() {
    let (pool, _) = person_pool();
    let generated = generate(&pool);
    let lib = flat_sig(text(&generated, "src/lib.rs"));
    assert!(!lib.contains("birthday_sync"), "{lib}");
    assert!(
        lib.contains(&flat_sig(
            "pub async fn birthday(p: impl ::core::borrow::Borrow<crate::Person>)"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat_sig(
        ".call(0usize, crate::baml_bridge::CallOptions::new(),"
    )));
    assert!(
        lib.contains(&flat_sig(
            "|__r: &mut crate::baml_bridge::Reader<'_>| <crate::Person as crate::baml_bridge::codec::Decode>::decode(__r),"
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
            "|__r: &mut crate::baml_bridge::Reader<'_>| <crate::baml_bridge::Value as crate::baml_bridge::codec::Decode>::decode(__r,)"
        )),
        "{lib}"
    );
}

#[test]
fn union_parameters_encode_flat_slots_and_decode_by_slot_tag() {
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
            "Self::Int(__value) => { __w.slot_int(*__value); } Self::String(__value) => { __w.slot_string(__value); }"
        )),
        "{lib}"
    );
    assert!(!lib.contains("tag::MEMBER"), "{lib}");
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
    assert!(lib.contains(&flat("__w.slot_handle(&self.0);")), "{lib}");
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
    let lib = flat_sig(text(&generate(&pool), "src/lib.rs"));
    assert!(
        lib.contains(&flat_sig(
            "pub async fn f(w: ::core::primitive::i64, r: impl ::core::convert::AsRef<::core::primitive::str>, __baml_arg_0: ::core::primitive::bool)"
        )),
        "{lib}"
    );
    assert!(lib.contains(&flat_sig("__w.slot_int(w);")), "{lib}");
    assert!(
        lib.contains(&flat_sig(
            "__w.slot_string(::core::convert::AsRef::<::core::primitive::str>::as_ref(&r));"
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
fn native_handle_classes_emit_no_serde_derives() {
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
    assert!(!lib.contains("::serde::Serialize"), "{lib}");
    assert!(!lib.contains("::serde::Deserialize"), "{lib}");
    assert!(
        lib.contains("pub struct Envelope(crate::baml_bridge::ObjectHandle);"),
        "{lib}"
    );
    assert!(
        lib.contains("pub struct Plain(crate::baml_bridge::ObjectHandle);"),
        "{lib}"
    );
    let manifest = text(&generated, "Cargo.toml");
    assert!(!manifest.contains("dep:serde"), "{manifest}");
    assert!(manifest.contains("serde_json ="), "{manifest}");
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
    for member in ["A", "B", "C"] {
        assert!(
            lib.contains(&flat(&format!("Self::{member}(__value)"))),
            "{lib}"
        );
    }
    assert!(lib.contains("pubtypeAB=crate::AOrB;"), "{lib}");
    assert!(lib.contains("pubenumAOrBOrC{"), "{lib}");
}

#[test]
fn a_union_of_two_lists_encodes_typed_list_handles() {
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
    assert!(
        lib.contains("IntList(crate::baml_bridge::ListRef<::core::primitive::i64>)"),
        "{lib}"
    );
    assert!(
        lib.contains("StringList(crate::baml_bridge::ListRef<::std::string::String>)"),
        "{lib}"
    );
    assert!(lib.contains("resolve_handle_ty"), "{lib}");
    assert!(lib.contains("matches_handle_ty"), "{lib}");
    assert!(!lib.contains("alloc_temp_typed"), "{lib}");
    assert!(!lib.contains("tag::MEMBER"), "{lib}");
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
    let lib = flat_sig(text(&generated, "src/lib.rs"));
    // `null` inside the alias is the whole union's: the field getter returns an optional
    // of the flat union of the rest.
    assert!(
        lib.contains(
            "pubfnv(&self)->::std::result::Result<::std::option::Option<crate::BoolOrIntOrString>,"
        ),
        "{lib}"
    );
    assert!(lib.contains("pubfnclear_v(&self)"), "{lib}");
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
    assert!(lib.contains(&flat("__w.slot_bigint(x);")), "{lib}");
    // The result's value is checked too.
    assert!(
        lib.contains("BigIntascrate::baml_bridge::codec::Decode>::decode(__r,)?")
            && lib.contains("from_str(\"5\")"),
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
            FileContent::Text(text) => Some(flat_sig(text)),
            FileContent::Binary(_) => None,
        })
        .collect();
    assert!(
        all.contains(&flat_sig(
            "pub struct Duration(crate::baml_bridge::ObjectHandle);"
        )),
        "{all}"
    );
    assert!(
        all.contains(&flat_sig(
            "pub fn _nanoseconds(&self) -> ::std::result::Result<crate::baml_bridge::BigInt,"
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
            "RecListList(crate::baml_bridge::ListRef<crate::RecList>)",
            "pubstructNested(pubcrate::baml_bridge::ListRef<crate::Nested>);",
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
            // Recursive encoders guard depth with `__w.enter()` / `__w.leave()`
            // and recursive newtypes implement `BamlType`.
            assert!(
                lib.contains("implcrate::baml_bridge::codec::BamlTypeforNested{"),
                "{lib}"
            );
            assert!(
                lib.contains(
                    "fnencode(&self,__w:&mutcrate::baml_bridge::Writer<'_>){if!__w.enter(){return;}"
                ),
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
    let lib = flat_sig(text(&generated, "src/lib.rs"));
    let native = flat(text(&generated, "src/_native.rs"));
    // Comment [12]: nested `int | string` inside function field synthesized `IntOrString`.
    assert!(lib.contains("pubenumIntOrString{"), "{lib}");
    assert!(
        lib.contains(
            "pubfncb(&self)->::std::result::Result<crate::baml_bridge::FnRef<(crate::IntOrString),"
        ),
        "{lib}"
    );
    // Comment [3]: throws type in function shape is delimited with `^{...}`.
    assert!(
        native.contains(r#"shape:"{cb:fn(<int|string>)->int^{string[]}}""#),
        "{native}"
    );
    // Comment [13]: `Crate` and `crate_` constructor params do not collide.
    assert!(
        lib.contains("pubfnnew(Crate:::core::primitive::i64,crate_:::core::primitive::i64)"),
        "{lib}"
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
        generic_params: Vec::new(),
        associated_types: Vec::new(),
        fields: Vec::new(),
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
    assert!(lib.contains("pubfnbirthday("), "{lib}");
    assert!(lib.contains("pubfnbirthday_with_options("), "{lib}");
    assert!(lib.contains(".call_sync("), "{lib}");
    assert!(
        lib.contains("pubstructPerson(crate::baml_bridge::ObjectHandle);"),
        "{lib}"
    );
    assert!(!lib.contains("pubstructPersonRef"), "{lib}");
    assert!(!lib.contains("pubenumPersonArg"), "{lib}");
    assert!(!lib.contains("pubasyncfnbirthday("), "{lib}");
    assert!(!lib.contains("birthday_sync"), "{lib}");
    assert!(!lib.contains(".await"), "{lib}");
}

#[test]
fn bridge3_single_type_surface_emits_explicit_container_ctors_and_no_ref_split() {
    use baml_sdkgen_types::{CallableParam, CodegenFunctionParamMode};

    let mut pool = SymbolPool::new();
    let team = name("user", &[], "Team");
    let person = name("user", &[], "Person");
    let free = name("user", &[], "FreePlan");
    let pro = name("user", &[], "ProPlan");
    let billing = name("user", &[], "Billing");
    let account = name("user", &[], "Account");
    let progress = name("user", &[], "Progress");
    let counter = name("user", &[], "Counter");
    let document = name("user", &[], "Document");
    let invalid_age = name("user", &[], "InvalidAge");
    let cache_entry = name("user", &[], "CacheEntry");

    let cls = |n: &Name| Ty::Class(n.clone(), Box::new([]));
    let opt = |t: Ty| Ty::Union(vec![t, Ty::Null].into());

    pool.insert(
        team.clone(),
        class(
            &team,
            vec![
                ("name", Ty::String),
                ("tags", Ty::List(Box::new(Ty::String))),
                ("parent", opt(cls(&team))),
            ],
        ),
    );
    pool.insert(
        person.clone(),
        class(
            &person,
            vec![("name", Ty::String), ("age", Ty::Int), ("team", cls(&team))],
        ),
    );
    pool.insert(free.clone(), class(&free, vec![("max_teams", Ty::Int)]));
    pool.insert(
        pro.clone(),
        class(&pro, vec![("seats", Ty::Int), ("coupon", opt(Ty::String))]),
    );
    pool.insert(
        billing.clone(),
        alias(&billing, Ty::Union(vec![cls(&free), cls(&pro)].into())),
    );
    pool.insert(
        account.clone(),
        class(
            &account,
            vec![("owner", cls(&person)), ("billing", Ty::TypeAlias(billing))],
        ),
    );
    pool.insert(
        progress.clone(),
        class(&progress, vec![("step", Ty::Int), ("label", Ty::String)]),
    );
    let Symbol::Class(mut counter_cls) = class(&counter, vec![("value", Ty::Int)]) else {
        unreachable!();
    };
    counter_cls.instance_methods.push(function(
        &name("user", &[], "inc"),
        vec![("by", Ty::Int)],
        Ty::Int,
    ));
    pool.insert(counter.clone(), Symbol::Class(counter_cls));
    pool.insert(
        document.clone(),
        class(
            &document,
            vec![("title", Ty::String), ("payload", Ty::Uint8Array)],
        ),
    );
    pool.insert(
        invalid_age.clone(),
        class(&invalid_age, vec![("age", Ty::Int), ("reason", Ty::String)]),
    );
    pool.insert(
        cache_entry.clone(),
        class(&cache_entry, vec![("key", Ty::String), ("hits", Ty::Int)]),
    );

    let add_fn = |pool: &mut SymbolPool, fn_name: &str, args: Vec<(&str, Ty)>, ret: Ty| {
        let n = name("user", &[], fn_name);
        pool.insert(n.clone(), Symbol::Function(function(&n, args, ret)));
    };
    add_fn(
        &mut pool,
        "rename_team",
        vec![("t", cls(&team)), ("new_name", Ty::String)],
        cls(&team),
    );
    add_fn(
        &mut pool,
        "add_tag",
        vec![("t", cls(&team)), ("tag", Ty::String)],
        Ty::Int,
    );
    add_fn(
        &mut pool,
        "make_roster",
        vec![("a", cls(&person)), ("b", cls(&person))],
        Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(opt(cls(&person))),
        },
    );
    add_fn(
        &mut pool,
        "make_cycle",
        vec![("a", cls(&team)), ("b", cls(&team))],
        cls(&team),
    );
    add_fn(
        &mut pool,
        "process_steps",
        vec![
            ("p", cls(&progress)),
            (
                "on_step",
                Ty::Function {
                    params: Box::new([CallableParam {
                        name: None,
                        ty: cls(&progress),
                        mode: CodegenFunctionParamMode::Required,
                    }]),
                    ret: Box::new(Ty::Null),
                    throws: Box::new(Ty::Never),
                },
            ),
        ],
        Ty::String,
    );
    add_fn(
        &mut pool,
        "make_incrementer",
        vec![("c", cls(&counter))],
        Ty::Function {
            params: Box::new([CallableParam {
                name: None,
                ty: Ty::Int,
                mode: CodegenFunctionParamMode::Required,
            }]),
            ret: Box::new(Ty::Int),
            throws: Box::new(Ty::Never),
        },
    );
    add_fn(
        &mut pool,
        "make_async_team",
        vec![("name", Ty::String)],
        Ty::Future(Box::new(cls(&team)), Box::new(Ty::Never)),
    );
    add_fn(&mut pool, "force_gc", vec![], Ty::Null);
    add_fn(
        &mut pool,
        "echo_doc",
        vec![("d", cls(&document))],
        cls(&document),
    );
    let mut adult_fn = function(
        &name("user", &[], "set_adult_age"),
        vec![("p", cls(&person)), ("age", Ty::Int)],
        Ty::Null,
    );
    adult_fn.throws = Some(cls(&invalid_age));
    pool.insert(
        name("user", &[], "set_adult_age"),
        Symbol::Function(adult_fn),
    );
    add_fn(
        &mut pool,
        "echo_string",
        vec![("s", Ty::String)],
        Ty::String,
    );
    add_fn(
        &mut pool,
        "echo_bigint",
        vec![("n", Ty::Bigint)],
        Ty::Bigint,
    );
    add_fn(
        &mut pool,
        "make_pair",
        vec![("a", Ty::Int), ("b", Ty::String)],
        Ty::Tuple(Box::new([Ty::Int, Ty::String])),
    );
    add_fn(
        &mut pool,
        "inspect_cache",
        vec![("e", cls(&cache_entry))],
        cls(&cache_entry),
    );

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
    let lib = flat_sig(text(&generated, "src/lib.rs"));
    for forbidden in [
        "TeamRef",
        "TeamArg",
        "PersonRef",
        "PersonArg",
        "BillingRef",
        "BillingArg",
        "StringRef",
        "StringArg",
        "BytesRef",
        "BytesArg",
        "BigIntRef",
        "BigIntArg",
        "SnapshotType",
        "EncodeMixed",
        "IntoListArg",
        "IntoMapArg",
        "MaybeArg",
        "from_rust",
        "to_rust",
    ] {
        assert!(
            !lib.contains(forbidden),
            "unexpected `{forbidden}` in generated lib.rs"
        );
    }
    assert!(
        lib.contains("impl<T:crate::baml_bridge::codec::BamlType>crate::baml_bridge::ListRef<T>"),
        "{lib}"
    );
    assert!(
        lib.contains("pubfnempty()->::std::result::Result<Self,crate::baml_bridge::Error>"),
        "{lib}"
    );
    assert!(
        lib.contains("macro_rules!__baml_impl_tuple_ref_new"),
        "{lib}"
    );
}

#[test]
fn generic_union_t_or_float_tries_exact_leaf_before_widening() {
    let t_var = Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
        0,
        baml_base::Name::new("T"),
    ));
    let union_ty = Ty::Union(Box::new([t_var, Ty::Float]));
    let f = name("user", &[], "pick");
    let mut func = function(&f, vec![("x", union_ty.clone())], union_ty);
    func.generic_params = vec![baml_base::Name::new("T")];

    let mut pool = SymbolPool::new();
    pool.insert(f, Symbol::Function(func));

    let generated = generate(&pool);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat_sig(text(&generated, "src/lib.rs"));

    // Exact leaf pass checks `T::matches_exact_leaf_tag(__tag)` before `float`
    // widens `tag::INT`.
    let exact_pos = lib
        .find("if<Tascrate::baml_bridge::codec::BamlType>::matches_exact_leaf_tag(__tag)")
        .unwrap_or_else(|| panic!("missing exact leaf check for T in:\n{lib}"));
    let widen_pos = lib
        .find("if__tag==crate::baml_bridge::tag::INT")
        .unwrap_or_else(|| panic!("missing INT widening check for float in:\n{lib}"));
    assert!(
        exact_pos < widen_pos,
        "exact T leaf check must precede float INT widening:\n{lib}"
    );
    assert!(
        lib.contains(
            "fnmatches_exact_leaf_tag(__tag:::core::primitive::u8)->::core::primitive::bool"
        ),
        "generated union must implement matches_exact_leaf_tag:\n{lib}"
    );
}

#[test]
fn generic_class_named_h_allocates_distinct_hash_type_parameter() {
    let h_var = Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
        0,
        baml_base::Name::new("H"),
    ));
    let box_name = name("user", &[], "Box");
    let mut pool = SymbolPool::new();
    pool.insert(
        box_name.clone(),
        Symbol::Class(Class {
            explicit_name: None,
            constructible: true,
            crossing: ClassCrossing::Fields,
            name: box_name,
            generic_params: vec![baml_base::Name::new("H")],
            docstring: None,
            properties: vec![ClassProperty {
                explicit_name: None,
                name: baml_base::Name::new("value"),
                docstring: None,
                ty: h_var,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: origin(),
            json_omit_nulls: false,
        }),
    );

    // Also verify collision avoidance when the class param itself is `__H`.
    let double_h_var = Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
        0,
        baml_base::Name::new("__H"),
    ));
    let box2_name = name("user", &[], "Box2");
    pool.insert(
        box2_name.clone(),
        Symbol::Class(Class {
            explicit_name: None,
            constructible: true,
            crossing: ClassCrossing::Fields,
            name: box2_name,
            generic_params: vec![baml_base::Name::new("__H")],
            docstring: None,
            properties: vec![ClassProperty {
                explicit_name: None,
                name: baml_base::Name::new("value"),
                docstring: None,
                ty: double_h_var,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: origin(),
            json_omit_nulls: false,
        }),
    );

    let generated = generate(&pool);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat_sig(text(&generated, "src/lib.rs"));

    assert!(
        lib.contains(
            "impl<H:crate::baml_bridge::BamlValue>::std::hash::HashforBox<H>{fnhash<__H:::std::hash::Hasher>(&self,state:&mut__H)"
        ),
        "Box<H> must use a distinct Hasher type parameter:\n{lib}"
    );
    assert!(
        !lib.contains("fnhash<H:::std::hash::Hasher>"),
        "must not collide with class generic parameter H:\n{lib}"
    );
    assert!(
        lib.contains(
            "impl<__H:crate::baml_bridge::BamlValue>::std::hash::HashforBox2<__H>{fnhash<__H0:::std::hash::Hasher>(&self,state:&mut__H0)"
        ),
        "Box2<__H> must allocate __H0:\n{lib}"
    );
}

#[test]
fn generic_future_union_collects_type_vars_and_emits_parameterized_enum() {
    let t_var = Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
        0,
        baml_base::Name::new("T"),
    ));
    let future_union = Ty::Union(Box::new([
        Ty::Future(Box::new(t_var.clone()), Box::new(Ty::Never)),
        Ty::String,
    ]));
    let f = name("user", &[], "spawn_or_msg");
    let mut func = function(&f, vec![("x", t_var)], future_union);
    func.generic_params = vec![baml_base::Name::new("T")];

    let mut pool = SymbolPool::new();
    pool.insert(f, Symbol::Function(func));

    let generated = generate(&pool);
    assert!(
        generated.warnings.is_empty(),
        "expected no warnings for Future<T, never> | string, got: {:?}",
        generated.warnings
    );
    let lib = flat_sig(text(&generated, "src/lib.rs"));

    // The union enum is emitted as a parameterized enum over `T` with a
    // `FutureRef<T, Infallible>` variant, and the function references `<T>`.
    assert!(
        lib.contains("pubenumStringOrTFuture<T:crate::baml_bridge::BamlThrows>"),
        "expected parameterized Future union enum in:\n{lib}"
    );
    assert!(
        lib.contains("crate::baml_bridge::FutureRef<T,::core::convert::Infallible>"),
        "expected FutureRef<T, Infallible> arm in:\n{lib}"
    );
    assert!(
        lib.contains("crate::StringOrTFuture<T>"),
        "expected function to reference parameterized StringOrTFuture<T> in:\n{lib}"
    );
}

#[test]
fn class_constructors_check_sdk_type_ok_before_allocation() {
    let pair = name("user", &[], "Pair");
    let boxed = name("user", &[], "Box");
    let t_var = Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
        0,
        baml_base::Name::new("T"),
    ));

    let mut pool = SymbolPool::new();
    pool.insert(
        pair.clone(),
        class(&pair, vec![("a", Ty::Int), ("b", Ty::Int)]),
    );
    pool.insert(
        boxed.clone(),
        Symbol::Class(Class {
            explicit_name: None,
            constructible: true,
            crossing: ClassCrossing::Fields,
            name: boxed,
            generic_params: vec![baml_base::Name::new("T")],
            docstring: None,
            properties: vec![ClassProperty {
                explicit_name: None,
                name: baml_base::Name::new("value"),
                docstring: None,
                ty: t_var,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: origin(),
            json_omit_nulls: false,
        }),
    );

    let generated = generate(&pool);
    assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
    let lib = flat_sig(text(&generated, "src/lib.rs"));

    // Non-generic constructor: check_sdk_type_ok must precede ObjectHandle::alloc.
    let pair_impl = lib
        .find("implPair{")
        .unwrap_or_else(|| panic!("missing impl Pair in:\n{lib}"));
    let pair_section = &lib[pair_impl..];
    let pair_check = pair_section
        .find("__linked.check_sdk_type_ok(")
        .unwrap_or_else(|| panic!("missing check_sdk_type_ok in Pair::new:\n{pair_section}"));
    let pair_alloc = pair_section
        .find("crate::baml_bridge::ObjectHandle::alloc(__linked,__type_id")
        .unwrap_or_else(|| panic!("missing ObjectHandle::alloc in Pair::new:\n{pair_section}"));
    assert!(
        pair_check < pair_alloc,
        "Pair::new must call check_sdk_type_ok before ObjectHandle::alloc:\n{pair_section}"
    );

    // Generic constructor: check_sdk_type_ok must precede ObjectHandle::alloc_typed.
    let box_impl = lib
        .find("impl<T:crate::baml_bridge::BamlValue>Box<T>{")
        .unwrap_or_else(|| panic!("missing impl<T> Box<T> in:\n{lib}"));
    let box_section = &lib[box_impl..];
    let box_check = box_section
        .find("__linked.check_sdk_type_ok(")
        .unwrap_or_else(|| panic!("missing check_sdk_type_ok in Box::new:\n{box_section}"));
    let box_alloc = box_section
        .find("crate::baml_bridge::ObjectHandle::alloc_typed(__linked,&__tj")
        .unwrap_or_else(|| panic!("missing ObjectHandle::alloc_typed in Box::new:\n{box_section}"));
    assert!(
        box_check < box_alloc,
        "Box::new must call check_sdk_type_ok before ObjectHandle::alloc_typed:\n{box_section}"
    );
}
