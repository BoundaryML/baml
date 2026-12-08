//! The SDK symbol pool `baml generate` builds from a program's BCU files
//! (`baml_cli::sdk_pool::symbol_pool`): each test compiles a snippet and
//! reads the pool. These were the unit tests of the source-built pool
//! (`baml_ide::build_symbol_pool`), which the BCU builder replaced.

use std::path::Path;

use baml_db::{Name, ProjectDatabase, SourceRoot, testing::TestDbExt};
use baml_sdkgen_types::{self as cg, SymbolPool};

/// The pool of `root`'s program, read from its BCU files.
fn build_symbol_pool(db: &ProjectDatabase, root: SourceRoot) -> SymbolPool {
    baml_cli::sdk_pool::symbol_pool(db, root).expect("the program lowers to BCU files")
}

fn workspace_diagnostics(
    db: &ProjectDatabase,
) -> Vec<baml_db::baml_compiler_diagnostics::Diagnostic> {
    let files: std::collections::HashSet<_> = db
        .workspace_files()
        .iter()
        .map(|file| file.file_id(db))
        .collect();
    baml_db::collect_compiler2_diagnostics(db)
        .into_iter()
        .filter(|diagnostic| {
            diagnostic
                .primary_span()
                .is_some_and(|span| files.contains(&span.file_id))
        })
        .collect()
}

fn codegen_alias(name: cg::Name) -> cg::Ty {
    cg::Ty::TypeAlias(name)
}

fn codegen_list(inner: cg::Ty) -> cg::Ty {
    cg::Ty::List(Box::new(inner))
}

fn codegen_union(members: Vec<cg::Ty>) -> cg::Ty {
    cg::Ty::Union(members.into())
}

// ── Integration tests using ProjectDatabase ─────────────────────────────

/// Verifies that companions land in the pool as their own
/// `Symbol::Function` entries keyed on the suffixed name. A BAML
/// declarative function causes `@spec`, `@build_request`, `@render_prompt`,
/// `@parse`, and `@stream` companion functions to be synthesized by the
/// companion expander.
#[test]
fn test_companions_inserted_as_independent_pool_entries() {
    let root = Path::new("/tmp/bep030_companions");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        "class Resume { name string }\nfunction extract_resume(resume: string) -> Resume {\n    client: \"openai/gpt-4o\"\n    prompt: `extract resume from ${resume} ${ctx.output_format()}`\n}\n",
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    // Only the parent, spec, and stream functions cross into generated
    // host SDKs. The remaining companions stay internal BAML callables.
    for expected in [
        "extract_resume",
        "extract_resume@spec",
        "extract_resume@stream",
    ] {
        let key = pool
            .keys()
            .find(|k| k.name().as_str() == expected)
            .unwrap_or_else(|| panic!("{expected} must be in the pool"));
        assert!(
            matches!(pool.get(key), Some(cg::Symbol::Function(_))),
            "{expected} must be a Function symbol",
        );
    }
}

/// A builtin lowered at its call site has no function a host can call,
/// so no SDK exports it; a sibling with a body is exported.
#[test]
fn builtins_lowered_at_the_call_site_are_not_exported() {
    let root = Path::new("/tmp/call_site_builtins");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let exported = |namespace: &str, name: &str| {
        pool.keys().any(|key| {
            key.name().as_str() == name
                && matches!(key.namespace().as_slice(), [ns] if ns.as_str() == namespace)
        })
    };
    assert!(!exported("spawn", "__spawn"));
    assert!(exported("future", "race"));
    // An ordinary function with a trusted body, not a call-site builtin.
    assert!(exported("future", "__await_any"));
}

/// Nothing in `baml.sync` is callable from a host SDK, and its classes
/// reach hosts as opaque handles with no methods.
#[test]
fn sync_has_no_host_operations() {
    let root = Path::new("/tmp/sync_host_surface");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        "class Counter {\n    n int\n}\n",
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let in_sync = |name: &cg::Name| {
        name.package().as_str() == "baml" && name.namespace().iter().map(Name::as_str).eq(["sync"])
    };
    for (name, symbol) in &pool {
        if !in_sync(name) {
            continue;
        }
        match symbol {
            cg::Symbol::Class(class) => assert!(
                class.static_methods.is_empty() && class.instance_methods.is_empty(),
                "{name} must reach hosts without methods",
            ),
            cg::Symbol::Function(_) => panic!("{name} must not reach hosts"),
            _ => {}
        }
    }
}

/// The unit type reaches generators as `Null` however it is spelled, so a
/// generator's "returns nothing" form agrees with the checker's shorthand
/// rules: through an alias, a redundant union, or an uninhabited member.
#[test]
fn unit_equivalent_types_reach_generators_as_null() {
    let root = Path::new("/tmp/unit_equivalent_codegen");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r##"
type Nothing = null
type NothingAgain = Nothing

function via_alias() -> Nothing { null }
function via_alias_chain() -> NothingAgain { null }
function via_union() -> null | null { null }
function via_never() -> never | null { null }
function optional_int() -> int? { null }
function callback(cb: (x: int) -> Nothing throws never) -> null { null }
"##,
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let function = |name: &str| {
        let key = pool
            .keys()
            .find(|key| key.name().as_str() == name)
            .unwrap_or_else(|| panic!("{name} must be in the pool"));
        match pool.get(key) {
            Some(cg::Symbol::Function(function)) => function,
            _ => panic!("{name} must be a function"),
        }
    };
    for name in ["via_alias", "via_alias_chain", "via_union", "via_never"] {
        assert_eq!(function(name).return_type, cg::Ty::Null, "{name}");
    }
    assert!(!function("optional_int").return_type.is_unit());
    let cg::Ty::Function { ret, .. } = &function("callback").arguments[0].ty else {
        panic!("callback must take a function");
    };
    assert_eq!(**ret, cg::Ty::Null);
}

#[test]
fn test_llm_functions_hide_the_injected_client_argument() {
    let root = Path::new("/tmp/llm_default_client_arg");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r##"
class Resume { name string }

function extract_resume(resume: string) -> Resume {
  client: "openai/gpt-4o"
  prompt: `extract resume from ${resume} ${ctx.output_format()}`
}
"##,
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    // The compiler injects `client: ai.Client? = null` and
    // `on_event: ((ai.events.Event) -> void)? = null` onto the LLM
    // function. `ai.Client` is an interface, which no target language can
    // represent — leaving it in the pool made every generator classify
    // the function as unsupported and drop it entirely. `on_event` is a
    // representable function type and IS part of the SDK surface, on the
    // function and its `@stream` companion only.
    for (bare, expected) in [
        ("extract_resume", &["resume", "on_event"][..]),
        ("extract_resume@spec", &["resume"][..]),
        ("extract_resume@stream", &["resume", "on_event"][..]),
    ] {
        let key = cg::Name::new(Name::new("user"), vec![], Name::new(bare));
        let Some(cg::Symbol::Function(func)) = pool.get(&key) else {
            panic!("missing function {bare}");
        };
        let arg_names: Vec<&str> = func.arguments.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(arg_names, expected, "arguments for {bare}");
    }
}

#[test]
fn test_llm_class_method_companions_hide_spec_and_injected_client() {
    let root = Path::new("/tmp/llm_class_method_companions");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r##"
class Extractor {
  function extract(self, text: string, suffix: string = "!") -> string {
client: "openai/gpt-4o"
prompt: `Extract ${text}${suffix} ${ctx.output_format()}`
  }
  function summarize(text: string, suffix: string = "!") -> string {
client: "openai/gpt-4o"
prompt: `Summarize ${text}${suffix} ${ctx.output_format()}`
  }
}
"##,
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let key = cg::Name::new(Name::new("user"), vec![], Name::new("Extractor"));
    let Some(cg::Symbol::Class(class)) = pool.get(&key) else {
        panic!("Extractor must be a Class");
    };

    let find_method = |name: &str| {
        class
            .instance_methods
            .iter()
            .chain(class.static_methods.iter())
            .find(|method| method.name.as_str() == name)
            .unwrap_or_else(|| panic!("missing class method {name}"))
    };

    assert!(
        class
            .instance_methods
            .iter()
            .any(|method| method.name.as_str() == "extract@stream")
    );
    assert!(
        class
            .static_methods
            .iter()
            .any(|method| method.name.as_str() == "summarize@stream")
    );

    for name in ["extract", "extract@spec"] {
        let method = find_method(name);
        assert!(
            method
                .arguments
                .iter()
                .all(|arg| arg.name.as_str() != "client"),
            "injected client leaked into {name}: {:?}",
            method
                .arguments
                .iter()
                .map(|arg| arg.name.as_str())
                .collect::<Vec<_>>()
        );
    }
    assert!(
        class
            .instance_methods
            .iter()
            .chain(class.static_methods.iter())
            .all(|method| !method.name.as_str().contains("$spec")),
        "$spec must not appear in class SDK methods"
    );

    let expected = [
        ("extract", vec!["text", "suffix", "on_event"]),
        ("extract@spec", vec!["text", "suffix"]),
        ("extract@stream", vec!["text", "suffix", "on_event"]),
        ("summarize", vec!["text", "suffix", "on_event"]),
        ("summarize@spec", vec!["text", "suffix"]),
        ("summarize@stream", vec!["text", "suffix", "on_event"]),
    ];
    for (name, expected_args) in expected {
        let actual: Vec<&str> = find_method(name)
            .arguments
            .iter()
            .map(|arg| arg.name.as_str())
            .collect();
        assert_eq!(actual, expected_args, "arguments for {name}");
    }
}

#[test]
fn test_user_on_event_params_are_never_marked_injected() {
    // A user may name a parameter `on_event`; only the compiler-injected
    // listener (function typed, on an LLM function or real companion)
    // carries provenance.
    let root = Path::new("/tmp/user_on_event_params");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r##"
function Notify(on_event: string) -> string {
  on_event
}

function Watch(on_event: ((string) -> void throws never)? = null) -> string {
  let _ = on_event;
  "ok"
}
"##,
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    for bare in ["Notify", "Watch"] {
        let key = cg::Name::new(Name::new("user"), vec![], Name::new(bare));
        let Some(cg::Symbol::Function(func)) = pool.get(&key) else {
            panic!("missing function {bare}");
        };
        let arg = func
            .arguments
            .iter()
            .find(|a| a.name.as_str() == "on_event")
            .unwrap_or_else(|| panic!("{bare} lost its user on_event parameter"));
        assert!(
            !arg.injected,
            "user-declared on_event on {bare} must not carry injected provenance"
        );
    }
}

#[test]
fn test_llm_function_user_client_param_is_compiler_error() {
    let root = Path::new("/tmp/llm_reserved_client_arg");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r##"
const GPT4 = openai.ResponsesClient.new(model = "gpt-4o", api_key = "test");

function extract(client: string, text: string) -> string {
  client: GPT4
  prompt: `${text}`
}
"##,
    );

    let diagnostics = workspace_diagnostics(&db);
    assert!(
        diagnostics.iter().any(|diag| {
            diag.message
                .contains("cannot declare a parameter named `client`")
                && diag
                    .message
                    .contains("reserved for the compiler-injected LLM client override")
        }),
        "expected reserved `client` compiler error, got: {diagnostics:#?}"
    );
}

/// Smoke test: `///` on classes / fields / enums / variants must reach the
/// `SymbolPool`. Pre-existing failure mode here was that the symbol pool
/// was built but every `docstring` was `None` despite the AST carrying
/// it — hence the codegen produced bodies with no `"""…"""`.
#[test]
fn test_doc_comments_reach_symbol_pool() {
    let root = Path::new("/tmp/docstrings_repro");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        "/// A document with a title.\nclass Doc {\n  /// Title shown in lists.\n  title string\n}\n\n/// Sentiment labels.\nenum Sentiment {\n  /// Smiling face.\n  HAPPY\n  SAD\n}\n",
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    let doc_key = pool
        .keys()
        .find(|k| k.name().as_str() == "Doc")
        .expect("Doc class missing from pool");
    let cg::Symbol::Class(doc) = &pool[doc_key] else {
        panic!("Doc must be a Class");
    };
    assert_eq!(
        doc.docstring.as_deref(),
        Some("A document with a title."),
        "class /// must reach pool",
    );
    let title = doc
        .properties
        .iter()
        .find(|p| p.name.as_str() == "title")
        .expect("title field missing");
    assert_eq!(
        title.docstring.as_deref(),
        Some("Title shown in lists."),
        "field /// must reach pool",
    );

    let enum_key = pool
        .keys()
        .find(|k| k.name().as_str() == "Sentiment")
        .expect("Sentiment enum missing");
    let cg::Symbol::Enum(en) = &pool[enum_key] else {
        panic!("Sentiment must be an Enum");
    };
    assert_eq!(
        en.docstring.as_deref(),
        Some("Sentiment labels."),
        "enum /// must reach pool",
    );
    let happy = en
        .variants
        .iter()
        .find(|v| v.name.as_str() == "HAPPY")
        .expect("HAPPY variant missing");
    assert_eq!(
        happy.docstring.as_deref(),
        Some("Smiling face."),
        "variant /// must reach pool",
    );
}

/// 32d: the inferred throws contract (`callable_throws`) must reach the
/// `SymbolPool` as `Function.throws`. Covers both a declared union clause
/// and a no-clause-but-throwing body (the inferred-contract case — the
/// whole reason for sourcing from `callable_throws`, not the syntactic
/// clause).
#[test]
fn test_throws_reaches_symbol_pool() {
    fn walk(ty: &cg::Ty, out: &mut Vec<String>) {
        match ty {
            cg::Ty::Class(n, _) | cg::Ty::Enum(n) | cg::Ty::TypeAlias(n) => {
                out.push(n.name().as_str().to_string());
            }
            cg::Ty::Union(ms) => ms.iter().for_each(|m| walk(m, out)),
            _ => {}
        }
    }

    let root = Path::new("/tmp/throws_repro");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        concat!(
            "class E1 { message string }\n",
            "class E2 { code int }\n\n",
            "function f() -> int throws E1 | E2 {\n",
            "  throw E1 { message: \"x\" }\n",
            "}\n\n",
            "function g() -> int {\n",
            "  throw E1 { message: \"y\" }\n",
            "}\n",
        ),
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    let throws_names = |fn_name: &str| -> Vec<String> {
        let key = pool
            .keys()
            .find(|k| k.name().as_str() == fn_name)
            .unwrap_or_else(|| panic!("{fn_name} missing from pool"));
        let cg::Symbol::Function(f) = &pool[key] else {
            panic!("{fn_name} must be a Function");
        };
        let mut out = Vec::new();
        if let Some(t) = &f.throws {
            walk(t, &mut out);
        }
        out
    };

    // Declared union throws → both names, in declaration order.
    assert_eq!(
        throws_names("f"),
        vec!["E1".to_string(), "E2".to_string()],
        "declared union throws must reach pool in order",
    );
    // No `throws` clause but a throwing body → the inferred contract still
    // surfaces E1.
    assert_eq!(
        throws_names("g"),
        vec!["E1".to_string()],
        "inferred throws (no clause) must reach pool",
    );
}

/// Verifies that user-package classes with static and instance methods
/// land on the owning class as `static_methods` / `instance_methods`,
/// the receiver is dropped from instance-method `arguments`, and free
/// functions on the same file route through the standard pool entry.
#[test]
fn test_user_class_methods_attach_to_class() {
    let root = Path::new("/tmp/12b_user_methods");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        "class Counter {\n  count int\n  function bump(self, by: int) -> int { self.count + by }\n  function zero() -> int { 0 }\n}\n",
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    let key = pool
        .keys()
        .find(|k| k.name().as_str() == "Counter")
        .expect("Counter class missing from pool");
    let Some(cg::Symbol::Class(class)) = pool.get(key) else {
        panic!("Counter must be a Class");
    };

    let static_names: Vec<&str> = class
        .static_methods
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    let instance_names: Vec<&str> = class
        .instance_methods
        .iter()
        .map(|m| m.name.as_str())
        .collect();
    assert_eq!(static_names, vec!["zero"], "static methods mismatch");
    assert_eq!(instance_names, vec!["bump"], "instance methods mismatch");

    // Instance method's `arguments` excludes the `self` receiver — it's
    // a Python convention prepended at render time.
    let bump = &class.instance_methods[0];
    let bump_args: Vec<&str> = bump.arguments.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(bump_args, vec!["by"], "self should not be in arguments");
}

/// `Self` must be resolved by the compiler-owned type lowering before any
/// host generator sees the signature. This pins bare and nested positions
/// for both instance and static class methods.
#[test]
fn test_class_method_self_lowers_to_owning_codegen_class() {
    let root = Path::new("/tmp/12c_method_self");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r#"
class Mirror {
  value string
  function clone(self, other: Self?) -> map<string, Self> { {"value": self} }
  function pick(self, value: Self | int) -> Self | string { self }
  function wrap(value: Self[]) -> Self { value[0] }
}

class GenericMirror<T> {
  value T
  function nested(self, other: Self?) -> map<string, Self[]> { {"value": [self]} }
  function identity(value: Self) -> Self { value }
}
"#,
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let (owner, class) = pool
        .iter()
        .find_map(|(name, symbol)| match symbol {
            cg::Symbol::Class(class) if name.name().as_str() == "Mirror" => Some((name, class)),
            _ => None,
        })
        .expect("Mirror class missing from pool");

    let clone = class
        .instance_methods
        .iter()
        .find(|method| method.name.as_str() == "clone")
        .expect("clone instance method missing");
    assert!(matches!(
        &clone.arguments[0].ty,
        cg::Ty::Union(members)
            if members.iter().any(|ty| matches!(ty, cg::Ty::Class(name, args) if name == owner && args.is_empty()))
                && members.iter().any(|ty| matches!(ty, cg::Ty::Null))
    ));
    assert!(matches!(
        &clone.return_type,
        cg::Ty::Map { key, value, .. }
            if matches!(key.as_ref(), cg::Ty::String)
                && matches!(value.as_ref(), cg::Ty::Class(name, args) if name == owner && args.is_empty())
    ));

    let pick = class
        .instance_methods
        .iter()
        .find(|method| method.name.as_str() == "pick")
        .expect("pick instance method missing");
    assert!(matches!(
        &pick.arguments[0].ty,
        cg::Ty::Union(members)
            if members.iter().any(|ty| matches!(ty, cg::Ty::Class(name, args) if name == owner && args.is_empty()))
                && members.iter().any(|ty| matches!(ty, cg::Ty::Int))
    ));
    assert!(matches!(
        &pick.return_type,
        cg::Ty::Union(members)
            if members.iter().any(|ty| matches!(ty, cg::Ty::Class(name, args) if name == owner && args.is_empty()))
                && members.iter().any(|ty| matches!(ty, cg::Ty::String))
    ));

    let wrap = class
        .static_methods
        .iter()
        .find(|method| method.name.as_str() == "wrap")
        .expect("wrap static method missing");
    assert!(matches!(
        &wrap.arguments[0].ty,
        cg::Ty::List(inner)
            if matches!(inner.as_ref(), cg::Ty::Class(name, args) if name == owner && args.is_empty())
    ));
    assert!(matches!(
        &wrap.return_type,
        cg::Ty::Class(name, args) if name == owner && args.is_empty()
    ));

    let (generic_owner, generic_class) = pool
        .iter()
        .find_map(|(name, symbol)| match symbol {
            cg::Symbol::Class(class) if name.name().as_str() == "GenericMirror" => {
                Some((name, class))
            }
            _ => None,
        })
        .expect("GenericMirror class missing from pool");
    let nested = generic_class
        .instance_methods
        .iter()
        .find(|method| method.name.as_str() == "nested")
        .expect("nested generic instance method missing");
    let is_instantiated_self = |ty: &cg::Ty| {
        matches!(
            ty,
            cg::Ty::Class(name, args)
                if name == generic_owner
                    && matches!(&**args, [cg::Ty::TypeVar(name)] if name.as_str() == "T")
        )
    };
    assert!(matches!(
        &nested.arguments[0].ty,
        cg::Ty::Union(members)
            if members.iter().any(&is_instantiated_self)
                && members.iter().any(|ty| matches!(ty, cg::Ty::Null))
    ));
    assert!(matches!(
        &nested.return_type,
        cg::Ty::Map { key, value, .. }
            if matches!(key.as_ref(), cg::Ty::String)
                && matches!(value.as_ref(), cg::Ty::List(inner) if is_instantiated_self(inner))
    ));

    let identity = generic_class
        .static_methods
        .iter()
        .find(|method| method.name.as_str() == "identity")
        .expect("identity generic static method missing");
    assert!(is_instantiated_self(&identity.arguments[0].ty));
    assert!(is_instantiated_self(&identity.return_type));
}

/// Verifies that a class in a namespaced folder gets `namespace_path` populated.
/// A type alias resolves within its own package: two packages each
/// declaring `Id` reach the pool with their own expansion, the caches
/// keyed by the packages' identity and never by what they are labelled.
#[test]
fn type_aliases_resolve_per_package_identity() {
    use baml_db::{SourceRootKind, SourceRootSpec};
    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(Path::new("/alias-identity"));
    db.file(
        "/alias-identity/main.baml",
        "type Id = int\nfunction tag(x: Id) -> Id throws never { x }\n",
    );
    let lib = db
        .add_source_root(SourceRootSpec::new("/lib", SourceRootKind::Dependency))
        .expect("an unnamed dependency root");
    db.add_dependency(
        workspace,
        baml_db::Dependency {
            name: Name::new("lib"),
            root: lib,
        },
    )
    .expect("the workspace depends on it as `lib`");
    db.file(
        "/lib/main.baml",
        "type Id = string\nfunction tag(x: Id) -> Id throws never { x }\n",
    );

    let pool = build_symbol_pool(&db, workspace);
    let id = |package: &str| {
        let key = pool
            .keys()
            .find(|key| key.name().as_str() == "Id" && key.package().as_str() == package)
            .unwrap_or_else(|| panic!("`{package}.Id` must be in the pool"));
        match pool.get(key) {
            Some(cg::Symbol::TypeAlias(alias)) => alias.resolves_to.clone(),
            _ => panic!("`{package}.Id` must be a type alias"),
        }
    };
    assert_eq!(id("user"), cg::Ty::Int);
    assert_eq!(id("lib"), cg::Ty::String);
}

/// A file in the `ns_foo` subdirectory should produce a class with
/// `namespace_path == ["foo"]` and `pkg == "user"`.
#[test]
fn test_namespaced_class_has_path() {
    let root = Path::new("/tmp/bep030_ns_path");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("ns_foo").join("sentiment.baml").as_path(),
        "class Sentiment { label string }\n",
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    let sentiment_key = pool.keys().find(|k| k.name().as_str() == "Sentiment");
    assert!(sentiment_key.is_some(), "Sentiment must be in the pool");

    let key = sentiment_key.unwrap();
    assert_eq!(key.package().as_str(), "user", "pkg mismatch: {key:?}");
    assert_eq!(
        key.namespace(),
        &vec![Name::new("foo")],
        "namespace_path mismatch: {:?}",
        key.namespace(),
    );
}

/// Pure-expression functions (no `llm` declarative meta) must reach the
/// pool as `Symbol::Function` entries so Python codegen emits a factory
/// binding for them. Regression for 18b §2 / 18c2: a non-LLM,
/// non-internal parent function used to be filtered out, leaving the
/// only emission path through synthetic class-field workarounds.
#[test]
fn test_pure_expression_function_reaches_pool() {
    let root = Path::new("/tmp/18c2_pure_expression_function");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        "function return_int() -> int { 42 }\n",
    );

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    let key = pool
        .keys()
        .find(|k| k.name().as_str() == "return_int")
        .expect("return_int must be in the pool");
    assert!(
        matches!(pool.get(key), Some(cg::Symbol::Function(_))),
        "return_int must be a Function symbol",
    );
}

#[test]
fn test_interface_and_implements_methods_do_not_reach_free_function_pool() {
    let root = Path::new("/tmp/interface_methods_not_free_codegen_functions");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r#"
interface Callable {
  function run(self) -> int throws never { 1 }
}

class Box {
  implements Callable {}
}

implements Callable for int {
  function run(self) -> int throws never { self }
}

function top() -> int { 0 }
"#,
    );

    let diagnostics = workspace_diagnostics(&db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());

    assert!(
        !pool
            .keys()
            .any(|k| k.name().as_str() == "run" && k.namespace().is_empty()),
        "interface/default-impl methods must not become free SDK functions"
    );
    let key = pool
        .keys()
        .find(|k| k.name().as_str() == "top")
        .expect("top must be in the pool");
    assert!(
        matches!(pool.get(key), Some(cg::Symbol::Function(_))),
        "ordinary free functions should still reach the pool"
    );
}

#[test]
fn test_interface_typed_sdk_boundaries_preserve_compiler_type() {
    let root = Path::new("/tmp/interface_typed_sdk_boundaries_are_opaque");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r#"
interface Marker {}

class Box {
  implements Marker {}
}

function passthrough(x: Marker) -> Marker { x }
"#,
    );

    let diagnostics = workspace_diagnostics(&db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let key = pool
        .keys()
        .find(|k| k.name().as_str() == "passthrough")
        .expect("passthrough must be in the pool");
    let Some(cg::Symbol::Function(function)) = pool.get(key) else {
        panic!("passthrough must be a function");
    };

    for ty in [&function.arguments[0].ty, &function.return_type] {
        assert!(
            matches!(ty, cg::Ty::Interface(name, generics, associated)
                if name.name().as_str() == "Marker"
                    && generics.is_empty()
                    && associated.is_empty()),
            "interface identity should survive in shared codegen IR: {ty:?}"
        );
    }
}

#[test]
fn aliases_keep_identity_chains_and_canonical_targets_in_codegen() {
    let root = Path::new("/tmp/codegen_alias_identity");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r#"
type Text = string
type TextChain = Text
type MaybeText = null | TextChain | null
type Rec = int | Rec[]

class Holder {
  direct Text
  chain TextChain
  maybe MaybeText
  nested MaybeText[]
  mapped map<string, TextChain[]>
}

function normalize(value: null | string | null) -> null | string | null { value }
"#,
    );

    let diagnostics = workspace_diagnostics(&db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");

    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let name = |name: &str| cg::Name::new(Name::new("user"), vec![], Name::new(name));
    let text = name("Text");
    let text_chain = name("TextChain");
    let maybe_text = name("MaybeText");
    let rec = name("Rec");

    let cg::Symbol::TypeAlias(text_decl) = &pool[&text] else {
        panic!("Text must be an alias")
    };
    assert_eq!(text_decl.resolves_to, cg::Ty::String);

    let cg::Symbol::TypeAlias(chain_decl) = &pool[&text_chain] else {
        panic!("TextChain must be an alias")
    };
    assert_eq!(chain_decl.resolves_to, codegen_alias(text.clone()));

    let cg::Symbol::TypeAlias(maybe_decl) = &pool[&maybe_text] else {
        panic!("MaybeText must be an alias")
    };
    assert_eq!(
        maybe_decl.resolves_to,
        codegen_union(vec![codegen_alias(text_chain.clone()), cg::Ty::Null])
    );

    let cg::Symbol::TypeAlias(rec_decl) = &pool[&rec] else {
        panic!("Rec must be an alias")
    };
    assert!(rec_decl.recursive);
    assert_eq!(
        rec_decl.resolves_to,
        codegen_union(vec![cg::Ty::Int, codegen_list(codegen_alias(rec.clone())),])
    );

    let cg::Symbol::Class(holder) = &pool[&name("Holder")] else {
        panic!("Holder must be a class")
    };
    let property = |property_name: &str| {
        &holder
            .properties
            .iter()
            .find(|property| property.name.as_str() == property_name)
            .unwrap_or_else(|| panic!("missing Holder.{property_name}"))
            .ty
    };
    assert_eq!(property("direct"), &codegen_alias(text));
    assert_eq!(property("chain"), &codegen_alias(text_chain.clone()));
    assert_eq!(property("maybe"), &codegen_alias(maybe_text.clone()));
    assert_eq!(property("nested"), &codegen_list(codegen_alias(maybe_text)));
    assert_eq!(
        property("mapped"),
        &cg::Ty::Map {
            key: Box::new(cg::Ty::String),
            value: Box::new(codegen_list(codegen_alias(text_chain))),
        }
    );

    let cg::Symbol::Function(normalize) = &pool[&name("normalize")] else {
        panic!("normalize must be a function")
    };
    let nullable_string = codegen_union(vec![cg::Ty::String, cg::Ty::Null]);
    assert_eq!(normalize.arguments[0].ty, nullable_string);
    assert_eq!(normalize.return_type, nullable_string);
    cg::validate_symbol_pool_map_keys(&pool).expect("canonical alias map keys must validate");
}

#[test]
fn aliased_map_keys_are_checked_through_resolved_targets() {
    let legal_root = Path::new("/tmp/codegen_legal_alias_map_key");
    let mut legal_db = ProjectDatabase::new();
    legal_db.workspace(legal_root);
    legal_db.file(
        legal_root.join("main.baml").as_path(),
        "type Key = \"first\" | \"second\"\ntype KeyChain = Key\nclass Lookup { values map<KeyChain, int> }\n",
    );
    let diagnostics = workspace_diagnostics(&legal_db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let legal_pool = build_symbol_pool(&legal_db, legal_db.workspace_root().unwrap());
    let lookup_name = cg::Name::new(Name::new("user"), vec![], Name::new("Lookup"));
    let key_chain = cg::Name::new(Name::new("user"), vec![], Name::new("KeyChain"));
    let cg::Symbol::Class(lookup) = &legal_pool[&lookup_name] else {
        panic!("Lookup must be a class")
    };
    assert_eq!(
        lookup.properties[0].ty,
        cg::Ty::Map {
            key: Box::new(codegen_alias(key_chain)),
            value: Box::new(cg::Ty::Int)
        }
    );
    cg::validate_symbol_pool_map_keys(&legal_pool)
        .expect("string-denoting alias key must validate");

    let illegal_root = Path::new("/tmp/codegen_illegal_alias_map_key");
    let mut illegal_db = ProjectDatabase::new();
    illegal_db.workspace(illegal_root);
    illegal_db.file(
        illegal_root.join("main.baml").as_path(),
        "type BadKey = int\nclass Lookup { values map<BadKey, string> }\n",
    );
    let diagnostics = workspace_diagnostics(&illegal_db);
    assert!(
        diagnostics.is_empty(),
        "the compiler must accept a hashable alias map key: {diagnostics:#?}"
    );
    let illegal_pool = build_symbol_pool(&illegal_db, illegal_db.workspace_root().unwrap());
    assert!(matches!(
        cg::validate_symbol_pool_map_keys(&illegal_pool),
        Err(cg::CodegenTypeError::InvalidMapKey(key))
            if matches!(key.as_ref(), cg::Ty::TypeAlias(..))
    ));
}

#[test]
fn same_alias_name_in_different_namespaces_stays_qualified() {
    let root = Path::new("/tmp/codegen_namespaced_alias_identity");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("ns_left/types.baml").as_path(),
        "type Shared = string\nclass Left { value Shared }\n",
    );
    db.file(
        root.join("ns_right/types.baml").as_path(),
        "type Shared = int\nclass Right { value Shared }\n",
    );

    let diagnostics = workspace_diagnostics(&db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let qualified = |namespace: &str, name: &str| {
        cg::Name::new(
            Name::new("user"),
            vec![Name::new(namespace)],
            Name::new(name),
        )
    };
    let left_alias = qualified("left", "Shared");
    let right_alias = qualified("right", "Shared");
    assert_ne!(left_alias, right_alias);
    assert!(matches!(
        &pool[&left_alias],
        cg::Symbol::TypeAlias(alias)
            if alias.resolves_to == cg::Ty::String
    ));
    assert!(matches!(
        &pool[&right_alias],
        cg::Symbol::TypeAlias(alias)
            if alias.resolves_to == cg::Ty::Int
    ));

    for (class_name, alias_name) in [
        (qualified("left", "Left"), left_alias),
        (qualified("right", "Right"), right_alias),
    ] {
        let cg::Symbol::Class(class) = &pool[&class_name] else {
            panic!("{class_name} must be a class")
        };
        assert_eq!(class.properties[0].ty, codegen_alias(alias_name));
    }
}

/// Every form of parameter default reaches the pool: `null`, a scalar
/// literal, `[]`, `{}`, and any other expression as its source text; a
/// parameter without a default has none.
#[test]
fn parameter_defaults_reach_the_pool() {
    let root = Path::new("/tmp/parameter_defaults");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        r#"
const LIMIT: int = 10

function default_filter() -> string { "all" }

function defaults(plain: int, a: int = 10, c: string? = null, d: int[] = [], e: map<string, int> = {}, f: int = LIMIT + 2, g: string = default_filter(), h: bool = true) -> int {
  a
}
"#,
    );
    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let key = pool
        .keys()
        .find(|key| key.name().as_str() == "defaults")
        .expect("defaults must be in the pool");
    let Some(cg::Symbol::Function(function)) = pool.get(key) else {
        panic!("defaults must be a function");
    };
    let default = |name: &str| {
        function
            .arguments
            .iter()
            .find(|argument| argument.name.as_str() == name)
            .unwrap_or_else(|| panic!("argument {name}"))
            .default
            .clone()
    };
    assert_eq!(default("plain"), None);
    assert_eq!(
        default("a"),
        Some(cg::FunctionArgumentDefault::Literal(
            cg::DefaultLiteral::Scalar(baml_db::Literal::Int(10))
        ))
    );
    assert_eq!(default("c"), Some(cg::FunctionArgumentDefault::Null));
    assert_eq!(
        default("d"),
        Some(cg::FunctionArgumentDefault::Literal(
            cg::DefaultLiteral::EmptyList
        ))
    );
    assert_eq!(
        default("e"),
        Some(cg::FunctionArgumentDefault::Literal(
            cg::DefaultLiteral::EmptyMap
        ))
    );
    assert_eq!(
        default("f"),
        Some(cg::FunctionArgumentDefault::Expression {
            source: Some("LIMIT + 2".to_string())
        })
    );
    assert_eq!(
        default("g"),
        Some(cg::FunctionArgumentDefault::Expression {
            source: Some("default_filter()".to_string())
        })
    );
    assert_eq!(
        default("h"),
        Some(cg::FunctionArgumentDefault::Literal(
            cg::DefaultLiteral::Scalar(baml_db::Literal::Bool(true))
        ))
    );
}

/// Companions keep their parent's name before the `@`: an LLM function's
/// `@spec` and `@stream` are keyed `extract@spec` / `extract@stream`, the
/// others (`@build_request`, `@render_prompt`, `@parse`) stay out, and a
/// class's `@stream` companion is keyed on the class.
#[test]
fn companion_names_split_at_the_at_sign() {
    let root = Path::new("/tmp/companion_names");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        "class Resume { name string }\nfunction extract(resume: string) -> Resume {\n    client: \"openai/gpt-4o\"\n    prompt: `extract ${resume} ${ctx.output_format()}`\n}\n",
    );
    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let names: std::collections::BTreeSet<&str> =
        pool.keys().map(|key| key.name().as_str()).collect();
    for kept in ["extract", "extract@spec", "extract@stream"] {
        assert!(names.contains(kept), "{kept} must be in the pool");
    }
    for hidden in [
        "extract@build_request",
        "extract@render_prompt",
        "extract@parse",
    ] {
        assert!(
            !names.contains(hidden),
            "{hidden} must stay out of the pool"
        );
    }
}

const SOURCE_INTERFACE: &str = r#"
interface Source {
  type Item
  function get(self) -> Self.Item throws never
}

class TextSource {
  text string

  implements Source {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

class CountSource {
  count int

  implements Source {
    type Item = int

    function get(self) -> Self.Item {
      return self.count
    }
  }
}
"#;

fn source_pool(root: &str, extra: &str) -> SymbolPool {
    let root = Path::new(root);
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        &format!("{SOURCE_INTERFACE}{extra}"),
    );
    let diagnostics = workspace_diagnostics(&db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    build_symbol_pool(&db, db.workspace_root().unwrap())
}

fn local(name: &str) -> cg::Name {
    cg::Name::new(Name::new("user"), vec![], Name::new(name))
}

/// Whether `ty` is `T.Item` over the type parameter `param` of `Source`.
fn is_item_of(ty: &cg::Ty, param: &str) -> bool {
    matches!(
        ty,
        cg::Ty::AssociatedTypeProjection { base, interface, member }
            if matches!(base.as_ref(), cg::Ty::TypeVar(p) if p.name().as_str() == param)
                && interface.name == local("Source")
                && interface.generics.is_empty()
                && member.as_str() == "Item"
    )
}

fn function<'p>(pool: &'p SymbolPool, name: &str) -> &'p cg::Function {
    let Some(cg::Symbol::Function(function)) = pool.get(&local(name)) else {
        panic!("{name} should be a function in the pool");
    };
    function
}

/// `T.Item` with `T` a function's type parameter reaches the pool as the
/// projection, in every position; one a bound pins is the pinned type; the
/// interface's table lists its associated type and each implementation's
/// binding.
#[test]
fn take_any_returns_the_projection_of_its_type_parameter() {
    let pool = source_pool(
        "/tmp/codegen_projection_take_any",
        r#"
function take_any<T extends Source>(source: T) -> T.Item {
  source.get()
}

function take_pinned<T extends Source<Item = string>>(source: T) -> T.Item {
  source.get()
}

function take_list<T extends Source>(source: T) -> T.Item[] {
  [source.get()]
}

function take_pair<T extends Source>(source: T, item: T.Item) -> T.Item? {
  item
}
"#,
    );

    let take_any = function(&pool, "take_any");
    assert!(
        is_item_of(&take_any.return_type, "T"),
        "{:?}",
        take_any.return_type
    );
    assert!(matches!(
        &take_any.arguments[0].ty,
        cg::Ty::TypeVar(p) if p.name().as_str() == "T"
    ));

    // The bound pins `Item`: the compiler resolved it.
    assert_eq!(function(&pool, "take_pinned").return_type, cg::Ty::String);

    let take_list = function(&pool, "take_list");
    assert!(
        matches!(&take_list.return_type, cg::Ty::List(item) if is_item_of(item, "T")),
        "{:?}",
        take_list.return_type
    );

    let take_pair = function(&pool, "take_pair");
    assert!(is_item_of(&take_pair.arguments[1].ty, "T"));
    assert!(
        matches!(&take_pair.return_type, cg::Ty::Union(members)
            if matches!(&members[..], [item, cg::Ty::Null] if is_item_of(item, "T"))),
        "{:?}",
        take_pair.return_type
    );

    let Some(cg::Symbol::Interface(source)) = pool.get(&local("Source")) else {
        panic!("Source should be an interface table in the pool");
    };
    assert!(source.generic_params.is_empty());
    let associated: Vec<&str> = source
        .associated_types
        .iter()
        .map(|assoc| assoc.name.as_str())
        .collect();
    assert_eq!(associated, ["Item"]);
    let bindings: Vec<(cg::Ty, Vec<(String, cg::Ty)>)> = source
        .implementations
        .iter()
        .map(|implementation| {
            assert!(implementation.generic_params.is_empty());
            assert!(implementation.interface_args.is_empty());
            (
                implementation.for_ty.clone(),
                implementation
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.to_string(), ty.clone()))
                    .collect(),
            )
        })
        .collect();
    assert_eq!(
        bindings,
        [
            (
                cg::Ty::Class(local("TextSource"), Box::new([])),
                vec![("Item".to_owned(), cg::Ty::String)]
            ),
            (
                cg::Ty::Class(local("CountSource"), Box::new([])),
                vec![("Item".to_owned(), cg::Ty::Int)]
            ),
        ]
    );
}

/// A generic implementor's row: its pattern over its own type parameter,
/// the parameter, and a binding over it.
#[test]
fn a_generic_implementor_binds_over_its_own_parameter() {
    let pool = source_pool(
        "/tmp/codegen_projection_generic_implementor",
        r#"
class Boxed<V> {
  value V

  implements Source {
    type Item = V

    function get(self) -> Self.Item {
      return self.value
    }
  }
}

function take_any<T extends Source>(source: T) -> T.Item {
  source.get()
}

function open_box(source: Boxed<int>) -> int {
  take_any(source)
}
"#,
    );
    let Some(cg::Symbol::Interface(source)) = pool.get(&local("Source")) else {
        panic!("Source should be an interface table in the pool");
    };
    let boxed = source
        .implementations
        .iter()
        .find(|implementation| {
            matches!(&implementation.for_ty, cg::Ty::Class(name, _) if *name == local("Boxed"))
        })
        .expect("Boxed implements Source");
    let is_v = |ty: &cg::Ty| matches!(ty, cg::Ty::TypeVar(p) if p.name().as_str() == "V");
    assert!(
        matches!(&boxed.for_ty, cg::Ty::Class(_, args) if matches!(&args[..], [arg] if is_v(arg))),
        "{:?}",
        boxed.for_ty
    );
    let params: Vec<&str> = boxed.generic_params.iter().map(Name::as_str).collect();
    assert_eq!(params, ["V"]);
    assert!(
        matches!(&boxed.associated_types[..], [(name, ty)] if name.as_str() == "Item" && is_v(ty)),
        "{:?}",
        boxed.associated_types
    );
    assert!(is_item_of(&function(&pool, "take_any").return_type, "T"));
    assert_eq!(function(&pool, "open_box").return_type, cg::Ty::Int);
}

/// `projection_instances` writes `take_pair<T extends Source>(source: T,
/// item: T.Item) -> T.Item[]` once per implementation: `T` is the
/// implementing type, `T.Item` its binding, and a generic implementor's own
/// parameter stays a type parameter of its instance.
#[test]
fn projection_instances_write_one_signature_per_implementation() {
    let pool = source_pool(
        "/tmp/codegen_projection_instances",
        r#"
class Boxed<V> {
  value V

  implements Source {
    type Item = V[]

    function get(self) -> Self.Item {
      return [self.value]
    }
  }
}

function take_pair<T extends Source>(source: T, item: T.Item) -> T.Item[] {
  [source.get(), item]
}
"#,
    );
    let instances = cg::projection_instances(&pool, function(&pool, "take_pair"), 16)
        .expect("take_pair reads T.Item");
    // Each instance as text: (parameter types, return type, type parameters).
    let show = |ty: &cg::Ty| ty.to_string();
    let mut seen: Vec<(Vec<String>, String, Vec<String>)> = instances
        .iter()
        .map(|instance| {
            (
                instance.arg_tys.iter().map(show).collect(),
                show(&instance.return_ty),
                instance
                    .generic_params
                    .iter()
                    .map(|p| p.as_str().to_string())
                    .collect(),
            )
        })
        .collect();
    let class = |name: &str, args: Vec<cg::Ty>| cg::Ty::Class(local(name), args.into());
    let list = |ty: cg::Ty| cg::Ty::List(Box::new(ty));
    let v = cg::Ty::TypeVar(cg::ParamTy::new(0, Name::new("V")));
    let mut expected = vec![
        (
            vec![show(&class("TextSource", vec![])), show(&cg::Ty::String)],
            show(&list(cg::Ty::String)),
            vec![],
        ),
        (
            vec![show(&class("CountSource", vec![])), show(&cg::Ty::Int)],
            show(&list(cg::Ty::Int)),
            vec![],
        ),
        (
            vec![
                show(&class("Boxed", vec![v.clone()])),
                show(&list(v.clone())),
            ],
            show(&list(list(v))),
            vec!["V".to_string()],
        ),
    ];
    seen.sort();
    expected.sort();
    assert_eq!(seen, expected);
}

/// How a host reaches each method of an interface implementation, decided
/// in one place (`cg::resolve_method_access`), checked against the
/// compiler's own verdict on calls without `upcast` for the library's
/// cross-check fixture (`bex2_boundary/tests/fixtures/library_ifaces.baml`).
#[test]
fn interface_methods_are_plain_or_view_only_as_baml_resolves_them() {
    use cg::MethodAccess::{Plain, ViewAmbiguous, ViewOwnMethod};
    let root = Path::new("/tmp/codegen_interface_methods");
    let mut db = ProjectDatabase::new();
    db.workspace(root);
    db.file(
        root.join("main.baml").as_path(),
        include_str!("fixtures/library_ifaces.baml"),
    );
    let diagnostics = workspace_diagnostics(&db);
    assert!(diagnostics.is_empty(), "diagnostics: {diagnostics:#?}");
    let pool = build_symbol_pool(&db, db.workspace_root().unwrap());
    let iface = |name: &str| -> &cg::Interface {
        match pool.get(&local(name)) {
            Some(cg::Symbol::Interface(interface)) => interface,
            other => panic!("{name} should be an interface table: {other:?}"),
        }
    };
    // (class, interface, interface argument or "", method) → (access, default)
    let access = |class: &str, interface: &str, arg: Option<cg::Ty>, method: &str| {
        let table = iface(interface);
        let implementation = table
            .implementations
            .iter()
            .find(|i| {
                matches!(&i.for_ty, cg::Ty::Class(name, args) if *name == local(class)
                    && args.iter().all(|a| matches!(a, cg::Ty::TypeVar(_))))
                    && arg
                        .as_ref()
                        .is_none_or(|a| i.interface_args.first() == Some(a))
            })
            .unwrap_or_else(|| panic!("{class} implements {interface}"));
        let m = implementation
            .methods
            .iter()
            .find(|m| m.function.name.as_str() == method)
            .unwrap_or_else(|| panic!("{class} as {interface} has {method}"));
        (m.access, m.default)
    };
    // Dog: its own `speak` is the plain one; `greet` is Animal's default.
    assert_eq!(
        access("Dog", "Animal", None, "speak"),
        (ViewOwnMethod, false)
    );
    assert_eq!(access("Dog", "Animal", None, "greet"), (Plain, true));
    // Cyborg: Animal and Robot both give `speak`; it writes its own `greet`.
    assert_eq!(
        access("Cyborg", "Animal", None, "speak"),
        (ViewAmbiguous, false)
    );
    assert_eq!(
        access("Cyborg", "Robot", None, "speak"),
        (ViewAmbiguous, false)
    );
    assert_eq!(access("Cyborg", "Animal", None, "greet"), (Plain, false));
    // Num: Into<string> and Into<int> both give `into`.
    assert_eq!(
        access("Num", "Into", Some(cg::Ty::String), "into"),
        (ViewAmbiguous, false)
    );
    assert_eq!(
        access("Num", "Into", Some(cg::Ty::Int), "into"),
        (ViewAmbiguous, false)
    );
    // Crate<T>: `into` and `greet` plain; `speak` view only, since the
    // narrower `implements Robot for Crate<int>` makes it ambiguous there.
    assert_eq!(access("Crate", "Into", None, "into").0, Plain);
    assert_eq!(access("Crate", "Animal", None, "greet"), (Plain, true));
    assert_eq!(
        access("Crate", "Animal", None, "speak"),
        (ViewAmbiguous, false)
    );
    // A default method is instantiated for the implementor: `greet(name:
    // string) -> string`, an instance method.
    let crate_greet = iface("Animal")
        .implementations
        .iter()
        .find(|i| matches!(&i.for_ty, cg::Ty::Class(n, _) if *n == local("Crate")))
        .and_then(|i| {
            i.methods
                .iter()
                .find(|m| m.function.name.as_str() == "greet")
        })
        .expect("Crate's greet");
    assert!(crate_greet.is_instance);
    assert_eq!(crate_greet.function.return_type, cg::Ty::String);
    assert_eq!(crate_greet.function.arguments.len(), 1);
    // Generic Crate<T>.into returns its own `T`.
    let crate_into = iface("Into")
        .implementations
        .iter()
        .find(|i| matches!(&i.for_ty, cg::Ty::Class(n, _) if *n == local("Crate")))
        .and_then(|i| i.methods.first())
        .expect("Crate's into");
    assert!(
        matches!(&crate_into.function.return_type, cg::Ty::TypeVar(p) if p.name().as_str() == "T")
    );
    // A standard-library class: TcpStream's `read` and `write` are plain.
    let io = |name: &str| cg::Name::new(Name::new("baml"), vec![Name::new("io")], Name::new(name));
    let tcp = cg::Name::new(
        Name::new("baml"),
        vec![Name::new("net")],
        Name::new("TcpStream"),
    );
    for (interface, method) in [("Read", "read"), ("Write", "write")] {
        let Some(cg::Symbol::Interface(table)) = pool.get(&io(interface)) else {
            panic!("baml.io.{interface} should be an interface table");
        };
        let m = table
            .implementations
            .iter()
            .find(|i| matches!(&i.for_ty, cg::Ty::Class(n, _) if *n == tcp))
            .and_then(|i| {
                i.methods
                    .iter()
                    .find(|m| m.function.name.as_str() == method)
            })
            .unwrap_or_else(|| panic!("TcpStream as {interface} has {method}"));
        assert_eq!(m.access, Plain, "TcpStream.{method}");
    }
}
