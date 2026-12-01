//! Round-trip, parity, and regression tests for `BcuModule` lowering & resolution.

use std::{
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

use baml_base::{
    Dependency, FileId, Name, SourceFile, SourceRoot, SourceRootKind, SourceRootTable,
};
use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, LocalTypeDecl, TableEntry, TypeDefId,
    mir as bcu_mir,
};
use baml_compiler2_hir::item_data::{file_functions, function_data, is_required_interface_method};
use baml_compiler2_hir_ty::package_interface::interface_digest;
use baml_type::wire::{DepSlot, Locator};
use rustc_hash::FxHashMap;
use salsa::Setter;

use super::{BcuLookup, BcuResolver, ResolvedFunc, lower_package, lower_package_local};
use crate::OptLevel;

#[salsa::db]
struct BridgeTestDb {
    storage: salsa::Storage<BridgeTestDb>,
    next_file_id: AtomicU32,
    roots: Option<SourceRootTable>,
    lang_roots: Option<baml_compiler2_hir::inputs::LangRootsInput>,
    prelude: Vec<Dependency>,
}

impl BridgeTestDb {
    fn new_with_stdlib() -> (Self, Vec<(String, SourceRoot)>) {
        let mut db = Self {
            storage: salsa::Storage::default(),
            next_file_id: AtomicU32::new(0),
            roots: None,
            lang_roots: None,
            prelude: Vec::new(),
        };
        let stdlib_roots = db.install_stdlib_sources();
        (db, stdlib_roots)
    }

    fn install_stdlib_sources(&mut self) -> Vec<(String, SourceRoot)> {
        struct StdPkg {
            name: &'static str,
            prelude: bool,
            deps: Vec<(Name, &'static str)>,
        }
        let known: Vec<&'static str> = baml_builtins2::MANIFESTS
            .iter()
            .map(|m| m.package)
            .collect();

        let mut pending: Vec<StdPkg> = baml_builtins2::MANIFESTS
            .iter()
            .map(|manifest| {
                let table: toml::Value =
                    toml::from_str(manifest.contents).expect("valid stdlib baml.toml");
                let prelude = table
                    .get("package")
                    .and_then(|p| p.get("prelude"))
                    .and_then(toml::Value::as_bool)
                    .unwrap_or(false);
                let mut deps = Vec::new();
                if let Some(dep_table) = table.get("dependencies").and_then(toml::Value::as_table) {
                    for (edge, spec) in dep_table {
                        let rel_path = spec
                            .get("path")
                            .and_then(toml::Value::as_str)
                            .expect("stdlib dep has path");
                        let joined = lexically_normalize(
                            &PathBuf::from(format!("<builtin>/{}", manifest.package))
                                .join(rel_path),
                        );
                        let target = joined
                            .strip_prefix("<builtin>")
                            .ok()
                            .and_then(Path::to_str)
                            .and_then(|s| known.iter().copied().find(|k| *k == s))
                            .unwrap_or_else(|| {
                                panic!(
                                    "stdlib `{}` dep `{edge}` -> `{rel_path}` not found",
                                    manifest.package
                                )
                            });
                        deps.push((Name::new(edge.as_str()), target));
                    }
                }
                StdPkg {
                    name: manifest.package,
                    prelude,
                    deps,
                }
            })
            .collect();

        // Topological sort (Kahn), preserving manifest order.
        let mut ordered = Vec::with_capacity(pending.len());
        let mut placed: Vec<&'static str> = Vec::new();
        while !pending.is_empty() {
            let idx = pending
                .iter()
                .position(|p| p.deps.iter().all(|(_, t)| placed.contains(t)))
                .expect("acyclic stdlib");
            let pkg = pending.remove(idx);
            placed.push(pkg.name);
            ordered.push(pkg);
        }

        let mut root_map: FxHashMap<&'static str, SourceRoot> = FxHashMap::default();
        let mut all_roots: Vec<SourceRoot> = Vec::new();
        let mut named_roots: Vec<(String, SourceRoot)> = Vec::new();
        let mut prelude_deps: Vec<Dependency> = Vec::new();

        for pkg in ordered {
            let dependencies: Vec<Dependency> = pkg
                .deps
                .iter()
                .map(|(edge, target)| Dependency {
                    name: edge.clone(),
                    root: root_map[target],
                })
                .collect();
            let root = SourceRoot::new(
                self,
                PathBuf::from(format!("<builtin>/{}", pkg.name)),
                SourceRootKind::Stdlib,
                Some(Name::new(pkg.name)),
                Vec::new(),
                None,
                dependencies,
            );
            let files: Vec<SourceFile> = baml_builtins2::ALL
                .iter()
                .filter(|b| b.package == pkg.name)
                .map(|b| {
                    let fid = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
                    SourceFile::new(
                        self,
                        b.contents.to_owned(),
                        PathBuf::from(b.virtual_path()),
                        fid,
                        root,
                    )
                })
                .collect();
            root.set_files(self).to(files);
            root_map.insert(pkg.name, root);
            all_roots.push(root);
            named_roots.push((pkg.name.to_owned(), root));
            if pkg.prelude {
                prelude_deps.push(Dependency {
                    name: Name::new(pkg.name),
                    root,
                });
            }
        }

        let lang = baml_base::LangPackage::ALL
            .into_iter()
            .filter_map(|pkg| root_map.get(pkg.manifest_name()).map(|&root| (pkg, root)))
            .fold(baml_base::LangRoots::default(), |lang, (pkg, root)| {
                lang.with(pkg, root)
            });
        self.lang_roots = Some(baml_compiler2_hir::inputs::LangRootsInput::new(self, lang));
        self.roots = Some(SourceRootTable::new(self, all_roots));
        self.prelude = prelude_deps;
        named_roots
    }

    fn add_package(
        &mut self,
        path: impl Into<PathBuf>,
        kind: SourceRootKind,
        self_name: Option<&str>,
        extra_deps: Vec<(&str, SourceRoot)>,
    ) -> SourceRoot {
        let mut deps = self.prelude.clone();
        for (edge, target) in extra_deps {
            deps.push(Dependency {
                name: Name::new(edge),
                root: target,
            });
        }
        let root = SourceRoot::new(
            self,
            path.into(),
            kind,
            self_name.map(Name::new),
            Vec::new(),
            None,
            deps,
        );
        let table = self.roots.expect("roots initialized");
        let mut roots = table.roots(self).clone();
        roots.push(root);
        table.set_roots(self).to(roots);
        root
    }

    fn add_file(
        &mut self,
        root: SourceRoot,
        path: impl Into<PathBuf>,
        content: &str,
    ) -> SourceFile {
        let fid = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
        let file = SourceFile::new(self, content.to_owned(), path.into(), fid, root);
        let mut files = root.files(self).clone();
        files.push(file);
        root.set_files(self).to(files);
        file
    }
}

#[salsa::db]
impl salsa::Database for BridgeTestDb {}

#[salsa::db]
impl baml_compiler2_hir::Db for BridgeTestDb {
    fn source_roots(&self) -> SourceRootTable {
        self.roots.expect("roots initialized")
    }

    fn lang_roots_input(&self) -> Option<baml_compiler2_hir::inputs::LangRootsInput> {
        self.lang_roots
    }
}

#[salsa::db]
impl crate::Db for BridgeTestDb {}

fn lexically_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Strip quoted string literals (`"..."`) so we inspect only `.bcu`
/// structural syntax for forbidden sigils (`@`, `::`, `#`), while not
/// false-positiving on real BAML/stdlib string constants (e.g. `"foo@bar"`).
fn strip_string_literals(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            out.push('"');
            let mut escaped = false;
            for sc in chars.by_ref() {
                if escaped {
                    escaped = false;
                } else if sc == '\\' {
                    escaped = true;
                } else if sc == '"' {
                    out.push('"');
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn check_fn_spans(func: &bcu_mir::MirFunction, check: &dyn Fn(Option<BcuSpan>, &str)) {
    check(func.span, "fn");
    for scope in &func.inline_scopes {
        check(scope.call_span, "inline_scope");
    }
    if let bcu_mir::MirFunctionKind::Bytecode(body) = &func.kind {
        for local in &body.locals {
            check(local.span, "local");
            check(local.scope_span, "local scope");
        }
        for block in &body.blocks {
            check(block.span, "block");
            check(block.terminator_span, "terminator");
            for stmt in &block.statements {
                check(stmt.span, "statement");
            }
        }
    }
    for lambda in &func.lambdas {
        check_fn_spans(lambda, check);
    }
}

/// Run all parity & round-trip assertions on a single lowered `BcuModule`.
fn verify_bcu_module(
    db: &BridgeTestDb,
    root: SourceRoot,
    pkg_label: &str,
    module: &BcuModule,
    strict_no_sigils_anywhere: bool,
) {
    // 1. Structural validation (package mode: no DepSlot::SELF imports).
    module
        .validate(false)
        .unwrap_or_else(|e| panic!("[{pkg_label}] BcuModule::validate(false) failed: {e}"));

    // 2. Lossless Borsh + artifact envelope round-trip.
    let encoded = module
        .encode_artifact()
        .unwrap_or_else(|e| panic!("[{pkg_label}] encode_artifact failed: {e}"));
    let decoded = BcuModule::decode_artifact(&encoded)
        .unwrap_or_else(|e| panic!("[{pkg_label}] decode_artifact failed: {e}"));
    assert_eq!(
        &decoded, module,
        "[{pkg_label}] artifact round-trip mismatch"
    );
    assert_eq!(
        baml_artifact::payload_digest(baml_artifact::ArtifactKind::BcuModule, &encoded)
            .expect("valid envelope"),
        module.payload_digest(),
        "[{pkg_label}] payload digest mismatch"
    );

    // 3. Deterministic, sigil-free text printer.
    let text = module.format_text();
    assert!(!text.is_empty(), "[{pkg_label}] empty format_text");
    let check_text = if strict_no_sigils_anywhere {
        text.clone()
    } else {
        strip_string_literals(&text)
    };
    assert!(
        !check_text.contains('@'),
        "[{pkg_label}] forbidden '@' sigil in .bcu syntax:\n{text}"
    );
    assert!(
        !check_text.contains("::"),
        "[{pkg_label}] forbidden '::' sigil in .bcu syntax:\n{text}"
    );
    assert!(
        !check_text.contains('#'),
        "[{pkg_label}] forbidden '#' sigil in .bcu syntax:\n{text}"
    );

    // 4. BcuResolver resolves every DepSlot, file, TypeDefId, GlobalId, and FuncId.
    let resolver = BcuResolver::new(db, root, module)
        .unwrap_or_else(|e| panic!("[{pkg_label}] BcuResolver::new failed: {e}"));

    assert_eq!(resolver.resolve_slot(DepSlot::SELF), Some(root));
    for idx in 0..module.dependencies.len() {
        let slot = DepSlot::of_dependency_index(idx);
        let dep_root = resolver
            .resolve_slot(slot)
            .unwrap_or_else(|| panic!("[{pkg_label}] unresolved DepSlot({})", slot.0));
        if let Locator::Direct { digest, .. } = &module.dependencies[idx] {
            assert_eq!(
                *digest,
                interface_digest(db, dep_root),
                "[{pkg_label}] direct dep digest mismatch for slot {}",
                slot.0
            );
        }
    }

    for idx in 0..module.files.len() {
        let fid = BcuFileId::new(u32::try_from(idx).unwrap());
        assert!(
            resolver.resolve_file(fid).is_some(),
            "[{pkg_label}] unresolved file f{idx} = {:?}",
            module.files[idx]
        );
    }

    for idx in 0..module.type_defs.len() {
        let id = TypeDefId::new(u32::try_from(idx).unwrap());
        let decl = resolver
            .resolve_type_def(id)
            .unwrap_or_else(|| panic!("[{pkg_label}] unresolved TypeDefId({idx})"));
        let resolved_any = resolver.resolve_class(id).is_some()
            || resolver.resolve_enum(id).is_some()
            || resolver.resolve_interface(id).is_some()
            || resolver.resolve_alias(id).is_some();
        assert!(
            resolved_any,
            "[{pkg_label}] TypeDefId({idx}) ({}) resolved to no class/enum/interface/alias",
            decl.name()
        );
        if let Some(TableEntry::Local(local)) = module.type_defs.get(id) {
            match &local.decl {
                LocalTypeDecl::Class(_) => assert!(resolver.resolve_class(id).is_some()),
                LocalTypeDecl::Enum(_) => assert!(resolver.resolve_enum(id).is_some()),
                LocalTypeDecl::Interface(_) => {
                    assert!(resolver.resolve_interface(id).is_some());
                }
                LocalTypeDecl::RecursiveTypeAlias { .. } => {
                    assert!(resolver.resolve_alias(id).is_some());
                }
            }
        }
    }

    for idx in 0..module.globals.len() {
        let id = GlobalId::new(u32::try_from(idx).unwrap());
        assert!(
            resolver.resolve_global_name(id).is_some(),
            "[{pkg_label}] unresolved GlobalId({idx}) name"
        );
        assert!(
            resolver.resolve_global(id).is_some(),
            "[{pkg_label}] unresolved GlobalId({idx}) ref"
        );
    }

    for idx in 0..module.funcs.len() {
        let id = FuncId::new(u32::try_from(idx).unwrap());
        let resolved = resolver
            .resolve_func(id)
            .unwrap_or_else(|| panic!("[{pkg_label}] unresolved FuncId({idx})"));
        let key = match module.funcs.get(id).unwrap() {
            TableEntry::Local(l) => &l.key,
            TableEntry::Import(k) => k,
        };
        match key {
            FuncKey::Free(_)
            | FuncKey::Method { .. }
            | FuncKey::InterfaceDefault { .. }
            | FuncKey::ImplMethod { .. } => {
                assert!(
                    matches!(resolved, ResolvedFunc::Function(_)),
                    "[{pkg_label}] FuncId({idx}) expected Function, got {resolved:?}"
                );
            }
            FuncKey::GlobalInit(_) => {
                assert!(matches!(resolved, ResolvedFunc::GlobalInit(_)));
            }
            FuncKey::PackageInit => {
                assert_eq!(resolved, ResolvedFunc::PackageInit(root));
            }
            FuncKey::TestInit => {
                assert_eq!(resolved, ResolvedFunc::TestInit(root));
            }
        }
    }

    // 5. ImplRule methods agree with LocalFunc keys.
    for rule in &module.impl_rules {
        let expected_key = rule.key();
        for (method_name, func_id) in &rule.methods {
            let local_func = module
                .funcs
                .get_local(*func_id)
                .unwrap_or_else(|| panic!("[{pkg_label}] impl method is not local"));
            assert_eq!(
                local_func.key,
                FuncKey::ImplMethod {
                    slot: DepSlot::SELF,
                    impl_key: Box::new(expected_key.clone()),
                    name: method_name.clone(),
                },
                "[{pkg_label}] ImplRule key disagrees with LocalFunc key"
            );
        }
    }

    // 6. Every BcuSpan across globals and functions resolves cleanly back to a `baml_base::Span`.
    let check_span = |opt_span: Option<BcuSpan>, what: &str| {
        if let Some(span) = opt_span {
            assert!(
                resolver.resolve_span(span).is_some(),
                "[{pkg_label}] unresolved span {span:?} on {what}"
            );
        }
    };
    for g in module.globals.locals() {
        check_span(g.span, "local global");
    }
    for lf in module.funcs.locals() {
        check_fn_spans(&lf.body, &check_span);
    }

    // 7. `$init` calls every global initializer via `Constant::GlobalInitializer`.
    if let Some(init_id) = module.init_func {
        let init_func = module.funcs.get_local(init_id).expect("init_func is local");
        let bcu_mir::MirFunctionKind::Bytecode(body) = &init_func.body.kind else {
            panic!("[{pkg_label}] $init must be a bytecode function");
        };
        let mut init_calls = Vec::new();
        for block in &body.blocks {
            if let Some(bcu_mir::Terminator::Call { callee, .. }) = &block.terminator {
                match callee {
                    bcu_mir::Operand::Constant(bcu_mir::Constant::GlobalInitializer(id)) => {
                        init_calls.push(*id);
                    }
                    other => {
                        panic!("[{pkg_label}] $init called non-GlobalInitializer callee: {other:?}")
                    }
                }
            }
        }
        let expected: Vec<FuncId> = module
            .global_init_order
            .iter()
            .map(|(init_fn, _)| *init_fn)
            .collect();
        assert_eq!(
            init_calls, expected,
            "[{pkg_label}] $init GlobalInitializer calls must match global_init_order"
        );
    }
}

#[test]
fn round_trip_all_stdlib_packages_o0() {
    let (db, stdlib_roots) = BridgeTestDb::new_with_stdlib();
    assert!(
        !stdlib_roots.is_empty(),
        "expected embedded stdlib packages"
    );
    for (name, root) in &stdlib_roots {
        let module = lower_package(&db, *root, OptLevel::Zero)
            .as_ref()
            .unwrap_or_else(|e| panic!("lowering stdlib `{name}` failed: {e}"));
        verify_bcu_module(&db, *root, &format!("stdlib:{name}@O0"), module, false);
    }
}

#[test]
fn round_trip_rich_multi_file_multi_package_fixture_o0_and_o2() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

    // Package C (transitive dependency): defines a shared type and helper.
    let pkg_c = db.add_package(
        "/deps/core",
        SourceRootKind::Dependency,
        Some("core"),
        vec![],
    );
    db.add_file(
        pkg_c,
        "/deps/core/core.baml",
        r#"
class Tag {
  label string @description("A core tag")
}

function make_tag(s: string) -> Tag {
  Tag { label: s }
}
"#,
    );

    // Package B (direct dependency of app, depends on core): defines an
    // interface, a class, and a global.
    let pkg_b = db.add_package(
        "/deps/lib",
        SourceRootKind::Dependency,
        Some("lib"),
        vec![("core", pkg_c)],
    );
    db.add_file(
        pkg_b,
        "/deps/lib/lib.baml",
        r#"
interface Describable {
  function describe(self) -> string throws never
  function banner(self) -> string throws never {
    self.describe()
  }
}

class Tagged {
  tag core.Tag
}

const LIB_PREFIX: string = "LIB";

function wrap_tag(s: string) -> Tagged {
  Tagged { tag: core.make_tag(s) }
}
"#,
    );

    // Package A (workspace app, multi-file, depends on lib): exercises all
    // BAML features: attrs, cleanup, generics, enums, interfaces + defaults
    // + out-of-body implements, recursive alias, lambdas/closures, globals
    // + `$init`, `test` blocks, stdlib calls, and transitive types.
    let app = db.add_package(
        "/app",
        SourceRootKind::Workspace,
        Some("app"),
        vec![("lib", pkg_b)],
    );
    db.add_file(
        app,
        "/app/types.baml",
        r#"
/// A documented resource class.
class Resource<T> {
  id int @description("Numeric ID") @alias("resource_id") @json.rename("resourceId")
  secret string @trace.redact
  payload T
  note string?

  function get_id(self) -> int throws never {
    self.id
  }

  function cleanup(self) -> null throws never {
    null
  }
}

enum Status {
  Active @description("Currently active") @alias("active")
  Paused @skip
  Done
}

type JsonNode = int | string | JsonNode[]

interface Printable {
  label string
  function fmt(self) -> string throws never
  function fmt_loud(self) -> string throws never {
    self.fmt() + "!"
  }
}

class Entry {
  label string
  implements Printable {
    function fmt(self) -> string throws never {
      self.label
    }
  }
}

implements lib.Describable for Entry {
  function describe(self) -> string throws never {
    lib.LIB_PREFIX + ":" + self.label
  }
}
"#,
    );
    db.add_file(
        app,
        "/app/logic.baml",
        r#"
const BASE_COUNT: int = 10;
const DERIVED_COUNT: int = BASE_COUNT + 5;

function apply_closure(x: int) -> int {
  let factor = 2;
  let f = (v: int) -> int { v * factor + DERIVED_COUNT };
  f(x)
}

function run_all() -> string {
  let r = Resource<string> { id: 1, secret: "shh", payload: "ok", note: null };
  let e = Entry { label: r.payload };
  let t = lib.wrap_tag(e.banner());
  let tags = [t.tag];
  let arr = [1, 2, 3];
  let doubled = arr.map((n: int) -> int { n * 2 });
  let _n = doubled.length() + apply_closure(r.get_id());
  let _s = Status.Active;
  let _j: JsonNode = [1, "two", [3]];
  e.fmt_loud() + " " + tags[0].label
}

test "smoke_test" {
  let out = run_all();
  assert.is_true(out.length() > 0)
}
"#,
    );

    // Ensure every function in the fixture type-checks cleanly before lowering.
    for (label, root) in [("core", pkg_c), ("lib", pkg_b), ("app", app)] {
        for &file in root.files(&db) {
            for &func in file_functions(&db, file) {
                if is_required_interface_method(&db, func) {
                    continue;
                }
                let infer = baml_compiler2_hir_ty::infer::infer_body(
                    &db,
                    baml_compiler2_hir::body::BodyOwnerId::Function(func),
                );
                let errs: Vec<_> = infer
                    .diagnostics
                    .iter()
                    .filter(|d| {
                        d.severity == baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error
                    })
                    .collect();
                assert!(
                    errs.is_empty(),
                    "[{label}] function `{}` has type errors: {errs:#?}",
                    function_data(&db, func).name
                );
            }
        }
    }

    // Verify all 3 packages at both OptLevel::Zero and OptLevel::Two.
    for opt in [OptLevel::Zero, OptLevel::Two] {
        for (label, root) in [("core", pkg_c), ("lib", pkg_b), ("app", app)] {
            let module = lower_package(&db, root, opt)
                .as_ref()
                .unwrap_or_else(|e| panic!("lowering `{label}` at {opt:?} failed: {e}"));
            // At O2, `testing.TestCollector.register_test_at` inlines
            // string literals like `"::"` into `$init_test_logic`, so only
            // O0 is guaranteed sigil-free even inside quoted string constants.
            let strict_even_inside_strings = opt == OptLevel::Zero;
            verify_bcu_module(
                &db,
                root,
                &format!("{label}@{opt:?}"),
                module,
                strict_even_inside_strings,
            );

            if label == "app" {
                // Spot-check rich metadata carried into `BcuModule`.
                assert!(!module.files.is_empty());
                assert!(module.init_func.is_some(), "app has globals -> needs $init");
                assert!(
                    module.global_init_order.len() >= 2,
                    "expected BASE_COUNT, DERIVED_COUNT, and test globals"
                );
                assert!(
                    !module.impl_rules.is_empty(),
                    "expected local implements rules"
                );

                // Verify Resource class metadata (`@description`, `@alias`, `@json.rename`, `@trace.redact`, `cleanup`).
                let resource = module
                    .type_defs
                    .locals()
                    .iter()
                    .find(|t| t.name.as_str() == "Resource")
                    .expect("Resource local type");
                let LocalTypeDecl::Class(class) = &resource.decl else {
                    panic!("Resource should be a class");
                };
                assert_eq!(class.generic_param_count, 1);
                assert!(class.cleanup.is_some(), "Resource has cleanup finalizer");
                assert_eq!(class.fields[0].description.as_deref(), Some("Numeric ID"));
                assert_eq!(class.fields[0].alias.as_deref(), Some("resource_id"));
                assert_eq!(class.fields[0].json_rename.as_deref(), Some("resourceId"));
                assert!(class.fields[1].redact, "secret has @trace.redact");

                // Verify Status enum metadata.
                let status = module
                    .type_defs
                    .locals()
                    .iter()
                    .find(|t| t.name.as_str() == "Status")
                    .expect("Status local type");
                let LocalTypeDecl::Enum(enm) = &status.decl else {
                    panic!("Status should be an enum");
                };
                assert_eq!(enm.variants.len(), 3);
                assert_eq!(
                    enm.variants[0].description.as_deref(),
                    Some("Currently active")
                );
                assert_eq!(enm.variants[0].alias.as_deref(), Some("active"));
                assert!(enm.variants[1].skip);

                // Verify JsonNode recursive type alias survived.
                let json_node = module
                    .type_defs
                    .locals()
                    .iter()
                    .find(|t| t.name.as_str() == "JsonNode")
                    .expect("JsonNode recursive alias");
                assert!(matches!(
                    json_node.decl,
                    LocalTypeDecl::RecursiveTypeAlias { .. }
                ));

                // Verify Printable interface has default method `fmt_loud`.
                let printable = module
                    .type_defs
                    .locals()
                    .iter()
                    .find(|t| t.name.as_str() == "Printable")
                    .expect("Printable interface");
                let LocalTypeDecl::Interface(iface) = &printable.decl else {
                    panic!("Printable should be an interface");
                };
                assert_eq!(iface.fields.len(), 1);
                let fmt_loud = iface
                    .methods
                    .iter()
                    .find(|m| m.name.as_str() == "fmt_loud")
                    .expect("fmt_loud method");
                assert!(fmt_loud.default.is_some());

                // Verify transitive dependency (`core` via `lib`) is recorded.
                assert!(
                    module
                        .dependencies
                        .iter()
                        .any(|loc| matches!(loc, Locator::Transitive { .. })),
                    "expected transitive locator to core via lib at {opt:?}: {:?}",
                    module.dependencies
                );

                // Verify O2 cross-package inlining populates `inline_scopes` cleanly.
                if opt == OptLevel::Two {
                    let run_all_fn = module
                        .funcs
                        .locals()
                        .iter()
                        .find(|f| {
                            matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == "run_all")
                        })
                        .expect("run_all local func");
                    assert!(
                        !run_all_fn.body.inline_scopes.is_empty(),
                        "expected O2 inlining to populate inline_scopes on run_all"
                    );
                }
            }
        }
    }
}

#[test]
fn rejected_o2_inline_does_not_leak_foreign_imports_or_files() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

    // `caller` calls `arr.map` with a large closure whose size exceeds
    // `MAX_CALLEE_SIZE`, AND calls a generic stdlib loop form where the closure
    // is rejected, plus a user function whose body is too big to inline.
    // Because no inline commits, the O2 `BcuModule` must NOT gain any foreign
    // files, deps, types, globals, or functions over the local pre-inlining
    // module (and in fact should share the exact same `Arc<BcuModule>`).
    let app = db.add_package("/app", SourceRootKind::Workspace, Some("app"), vec![]);
    db.add_file(
        app,
        "/app/main.baml",
        r#"
function no_inline(arr: int[]) -> int[] {
  arr.map((n: int) -> int {
    let a = n + 1;
    let b = a * 2;
    let c = b + 3;
    let d = c * 4;
    let e = d + 5;
    let f = e * 6;
    let g = f + 7;
    let h = g * 8;
    let i = h + 9;
    let j = i * 10;
    let k = j + 11;
    let l = k * 12;
    let m = l + 13;
    let o = m * 14;
    o + 15
  })
}
"#,
    );

    let local = lower_package_local(&db, app, OptLevel::Two)
        .as_ref()
        .expect("local O2 lowering succeeds");
    let o2 = lower_package(&db, app, OptLevel::Two)
        .as_ref()
        .expect("O2 lowering succeeds");

    assert_eq!(
        o2.files, local.files,
        "rejected inline leaked foreign files"
    );
    assert_eq!(
        o2.dependencies, local.dependencies,
        "rejected inline leaked dependencies"
    );
    assert_eq!(
        o2.type_defs.imports(),
        local.type_defs.imports(),
        "rejected inline leaked type imports"
    );
    assert_eq!(
        o2.globals.imports(),
        local.globals.imports(),
        "rejected inline leaked global imports"
    );
    assert_eq!(
        o2.funcs.imports(),
        local.funcs.imports(),
        "rejected inline leaked func imports"
    );
    assert!(
        std::sync::Arc::ptr_eq(local, o2),
        "unchanged O2 package should reuse local Arc<BcuModule> without cloning"
    );
}
