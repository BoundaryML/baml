use std::{
    ops::ControlFlow,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
};

use baml_base::{
    Dependency, FileId, Name, SourceFile, SourcePath, SourceRoot, SourceRootKind, SourceRootTable,
};
use baml_bcu::{
    BcuFileId, BcuModule, BcuSpan, FuncId, FuncKey, GlobalId, LocalTypeDecl, TableEntry, TypeDefId,
    mir as bcu_mir,
};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::{file_functions, function_data, is_required_interface_method},
    package::package_items,
};
use baml_compiler2_hir_ty::package_interface::interface_digest;
use baml_type::wire::{DepSlot, Dependencies, Locator};
use rustc_hash::FxHashMap;
use salsa::Setter;

use super::{
    BcuLookup, BcuResolver, ResolvedFunc,
    lower::{PANIC_AND_ERROR_CLASSES, build_package_local_with_mode},
    lower_package,
};
use crate::OptLevel;

#[salsa::db]
#[derive(Clone)]
pub(crate) struct BridgeTestDb {
    storage: salsa::Storage<BridgeTestDb>,
    next_file_id: Arc<AtomicU32>,
    roots: Option<SourceRootTable>,
    lang_roots: Option<baml_compiler2_hir::inputs::LangRootsInput>,
    prelude: Vec<Dependency>,
}

impl BridgeTestDb {
    pub(crate) fn new_with_stdlib() -> (Self, Vec<(String, SourceRoot)>) {
        let mut db = Self {
            storage: salsa::Storage::default(),
            next_file_id: Arc::new(AtomicU32::new(0)),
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
                        SourcePath::new(b.relative_path).unwrap(),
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

    pub(crate) fn add_package(
        &mut self,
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
        let root = SourceRoot::new(self, kind, self_name.map(Name::new), Vec::new(), None, deps);
        let table = self.roots.expect("roots initialized");
        let mut roots = table.roots(self).clone();
        roots.push(root);
        table.set_roots(self).to(roots);
        root
    }

    pub(crate) fn add_file(&mut self, root: SourceRoot, path: &str, content: &str) -> SourceFile {
        let fid = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
        let file = SourceFile::new(
            self,
            content.to_owned(),
            SourcePath::new(path).unwrap(),
            fid,
            root,
        );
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

    fn export_inline_mir_bytes(&self, root: SourceRoot) -> Option<(Vec<SourceRoot>, Vec<u8>)> {
        crate::export_inline_mir_for_bmeta(self, root)
    }
}

#[salsa::db]
impl crate::Db for BridgeTestDb {
    fn parallel_mir_db_handle(&self) -> Option<Box<dyn crate::Db + Send>> {
        Some(Box::new(self.clone()))
    }
}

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

fn check_fn_spans(func: &bcu_mir::MirFunction, check: &dyn Fn(Option<BcuSpan>, &str)) {
    check(func.span, "fn");
    for scope in &func.inline_scopes {
        check(scope.call_span, "inline_scope");
    }
    if let bcu_mir::MirFunctionKind::Bytecode(body) = &func.kind {
        for block in &body.blocks {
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

fn verify_bcu_module(db: &BridgeTestDb, root: SourceRoot, pkg_label: &str, module: &BcuModule) {
    module
        .validate(false)
        .unwrap_or_else(|e| panic!("[{pkg_label}] BcuModule::validate(false) failed: {e}"));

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

    // 3. BcuResolver resolves every DepSlot, file, TypeDefId, GlobalId, and FuncId.
    let resolver = BcuResolver::new(db, root, module)
        .unwrap_or_else(|e| panic!("[{pkg_label}] BcuResolver::new failed: {e}"));

    assert_eq!(resolver.resolve_slot(DepSlot::SELF), Some(root));
    for (idx, dependency) in module.dependencies.iter().enumerate() {
        let slot = DepSlot::of_dependency_index(idx);
        let dep_root = resolver
            .resolve_slot(slot)
            .unwrap_or_else(|| panic!("[{pkg_label}] unresolved DepSlot({})", slot.0));
        if let Locator::Package { digest, .. } = dependency {
            assert_eq!(
                *digest,
                interface_digest(db, dep_root),
                "[{pkg_label}] dependency digest mismatch for slot {}",
                slot.0
            );
        }
    }

    for (idx, file) in module.files.iter().enumerate() {
        let fid = BcuFileId::new(u32::try_from(idx).unwrap());
        assert!(
            resolver.resolve_file(fid).is_some(),
            "[{pkg_label}] unresolved file f{idx} = {file:?}"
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
            | FuncKey::DefaultImplMethod { .. }
            | FuncKey::ImplMethod { .. } => {
                assert!(
                    matches!(
                        resolved,
                        ResolvedFunc::Function(_) | ResolvedFunc::AutoClone { .. }
                    ),
                    "[{pkg_label}] FuncId({idx}) expected Function or AutoClone, got {resolved:?}"
                );
            }
            FuncKey::GlobalInit(_) => {
                assert!(matches!(resolved, ResolvedFunc::GlobalInit(_)));
            }
            FuncKey::PackageInit => {
                assert_eq!(resolved, ResolvedFunc::PackageInit(root));
            }
            FuncKey::TagThunk { .. } => {
                assert!(matches!(resolved, ResolvedFunc::TagThunk { .. }));
            }
            FuncKey::FunctionTagThunk { .. } => {
                assert!(matches!(resolved, ResolvedFunc::FunctionTagThunk { .. }));
            }
        }
    }

    // 4. ImplRule methods agree with LocalFunc keys.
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

    // 5. Every BcuSpan across globals and functions resolves cleanly back to a `baml_base::Span`.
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

    // 6. `$init` calls every global initializer via `Constant::GlobalInitializer`.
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
        // The initializers are local functions in dependency order.
        let expected: Vec<FuncId> = module
            .funcs
            .iter_locals()
            .filter(|(_, func)| matches!(func.key, FuncKey::GlobalInit(_)))
            .map(|(id, _)| id)
            .collect();
        assert_eq!(
            init_calls, expected,
            "[{pkg_label}] $init must call each global initializer once, in dependency order"
        );
    }
}

#[test]
fn every_stdlib_panic_and_error_class_is_in_the_table() {
    let (db, stdlib_roots) = BridgeTestDb::new_with_stdlib();
    let (_, baml) = stdlib_roots
        .iter()
        .find(|(name, _)| name == baml_base::LangPackage::Baml.manifest_name())
        .expect("the stdlib has a `baml` package");
    let items = package_items(&db, *baml);

    let mut declared = Vec::new();
    for namespace in ["panics", "errors"] {
        let classes: Vec<String> = items.namespaces[&vec![Name::new(namespace)]]
            .types
            .iter()
            .filter(|(_, definition)| matches!(definition, Definition::Class(_)))
            .map(|(name, _)| format!("baml.{namespace}.{name}"))
            .collect();
        assert!(
            !classes.is_empty(),
            "no classes found in `baml.{namespace}`"
        );
        declared.extend(classes);
    }
    let listed: Vec<String> = PANIC_AND_ERROR_CLASSES
        .iter()
        .map(|(item, _)| item.to_string())
        .collect();

    let missing: Vec<&String> = declared.iter().filter(|c| !listed.contains(c)).collect();
    let stale: Vec<&String> = listed.iter().filter(|c| !declared.contains(c)).collect();
    let repeated: Vec<&String> = listed
        .iter()
        .enumerate()
        .filter(|&(index, class)| listed[..index].contains(class))
        .map(|(_, class)| class)
        .collect();
    assert!(
        missing.is_empty() && stale.is_empty() && repeated.is_empty(),
        "`PANIC_AND_ERROR_CLASSES` in `baml_compiler2_mir/src/bcu/lower.rs` does not match the stdlib\n\
         stdlib classes missing from the table: {missing:?}\n\
         table entries with no stdlib class: {stale:?}\n\
         classes listed more than once: {repeated:?}"
    );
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
        verify_bcu_module(&db, *root, &format!("stdlib:{name}@O0"), module);
    }
}

#[test]
fn round_trip_rich_multi_file_multi_package_fixture_o0_and_o1() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

    let pkg_c = db.add_package(SourceRootKind::Dependency, Some("core"), vec![]);
    db.add_file(
        pkg_c,
        "core.baml",
        r#"
class Tag {
  @sap.Description(text = "A core tag")
  label: string
}

function make_tag(s: string) -> Tag {
  Tag { label: s }
}
"#,
    );

    let pkg_b = db.add_package(
        SourceRootKind::Dependency,
        Some("lib"),
        vec![("core", pkg_c)],
    );
    db.add_file(
        pkg_b,
        "lib.baml",
        r#"
interface Describable {
  function describe(self) -> string throws never
  function banner(self) -> string throws never {
    self.describe()
  }
}

class Tagged {
  tag: core.Tag
}

const LIB_PREFIX: string = "LIB";

function wrap_tag(s: string) -> Tagged {
  Tagged { tag: core.make_tag(s) }
}
"#,
    );

    let app = db.add_package(SourceRootKind::Workspace, Some("app"), vec![("lib", pkg_b)]);
    db.add_file(
        app,
        "types.baml",
        r#"
/// A documented resource class.
class Resource<T> {
  @sap.Description(text = "Numeric ID")
  @sap.Alias(name = "resource_id")
  @baml.json.Rename(key = "resourceId")
  id: int
  @trace.Redact
  secret: string
  payload: T
  note: string?

  function get_id(self) -> int throws never {
    self.id
  }

  implements baml.Drop {
    function drop(last self) -> null throws never {
      null
    }
  }
}

enum Status {
  @sap.Description(text = "Currently active")
  @sap.Alias(name = "active")
  Active
  @sap.Skip
  Paused
  Done
}

type JsonNode = int | string | JsonNode[]

interface Printable {
  label: string
  function fmt(self) -> string throws never
  function fmt_loud(self) -> string throws never {
    self.fmt() + "!"
  }
}

class Entry {
  label: string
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
        "logic.baml",
        r#"
const BASE_COUNT: int = 10;
const DERIVED_COUNT: int = BASE_COUNT + 5;

function apply_closure(x: int) -> int {
  own factor = 2;
  own f = (v: int) -> int { v * factor + DERIVED_COUNT };
  f(x)
}

function run_all() -> string {
  own r = Resource<string> { id: 1, secret: "shh", payload: "ok", note: null };
  own e = Entry { label: r.payload };
  own t = lib.wrap_tag(e.banner());
  own tags = [own t];
  own arr = [1, 2, 3];
  own doubled = arr.map((n: int) -> int { n * 2 });
  own _n = doubled.length() + apply_closure(r.get_id());
  own _s = Status.Active;
  own _j: JsonNode = [1, "two", [3]];
  e.fmt_loud() + " " + tags[0].tag.label
}

test "smoke_test" {
  own out = run_all();
  assert.is_true(out.length() > 0)
}
"#,
    );

    for (label, root) in [("core", pkg_c), ("lib", pkg_b), ("app", app)] {
        assert_no_type_errors(&db, &format!("[{label}] "), root.files(&db));
    }

    // Verify all 3 packages at both OptLevel::Zero and OptLevel::One.
    for opt in [OptLevel::Zero, OptLevel::One] {
        for (label, root) in [("core", pkg_c), ("lib", pkg_b), ("app", app)] {
            let module = lower_package(&db, root, opt)
                .as_ref()
                .unwrap_or_else(|e| panic!("lowering `{label}` at {opt:?} failed: {e}"));
            verify_bcu_module(&db, root, &format!("{label}@{opt:?}"), module);

            if label == "app" {
                assert!(!module.files.is_empty());
                assert!(module.init_func.is_some(), "app has globals -> needs $init");
                assert!(
                    module
                        .funcs
                        .locals()
                        .iter()
                        .filter(|func| matches!(func.key, FuncKey::GlobalInit(_)))
                        .count()
                        >= 2,
                    "expected BASE_COUNT, DERIVED_COUNT, and test globals"
                );
                assert!(
                    !module.impl_rules.is_empty(),
                    "expected local implements rules"
                );

                // Verify Resource class metadata (`@alias`, `@json.rename`, `@trace.redact`, `drop`).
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
                assert!(class.drop_hook.is_some(), "Resource has drop finalizer");
                assert_eq!(class.fields[0].alias.as_deref(), Some("resource_id"));
                assert_eq!(class.fields[0].json_rename.as_deref(), Some("resourceId"));
                assert!(class.fields[1].redact, "secret has @trace.redact");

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
                assert_eq!(enm.variants[0].alias.as_deref(), Some("active"));
                assert!(enm.variants[1].skip);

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

                assert!(
                    !transitive(&module.dependencies).is_empty(),
                    "expected transitive locator to core via lib at {opt:?}: {:?}",
                    module.dependencies
                );
            }
        }
    }
}

#[test]
fn parallel_lowering_matches_serial_byte_for_byte() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

    // Transitive dependency `core`: multiple foreign types and small helpers
    // so workers encounter foreign types in different orders and unions need re-canonicalization.
    let pkg_c = db.add_package(SourceRootKind::Dependency, Some("core"), vec![]);
    db.add_file(
        pkg_c,
        "core.baml",
        r#"
class Alpha {
  a: int
}

class Beta {
  b: string
}

class Gamma {
  g: bool
}

const CORE_BIAS: int = 7;

function make_alpha(x: int) -> Alpha {
  Alpha { a: x + CORE_BIAS }
}

function make_beta(s: string) -> Beta {
  Beta { b: s }
}

function make_gamma(flag: bool) -> Gamma {
  Gamma { g: flag }
}
"#,
    );

    // Direct dependency `lib`: depends on `core`, defines an interface, a class,
    // a global, and wrappers over `core`.
    let pkg_b = db.add_package(
        SourceRootKind::Dependency,
        Some("lib"),
        vec![("core", pkg_c)],
    );
    db.add_file(
        pkg_b,
        "lib.baml",
        r#"
interface Labelled {
  function label(self) -> string throws never
  function tagged(self) -> string throws never {
    "[" + self.label() + "]"
  }
}

class BoxA {
  x: int
}

class BoxB {
  y: string
}

class Wrapper {
  alpha: core.Alpha
  beta: core.Beta
}

const LIB_OFFSET: int = 3;

function wrap_pair(x: int, s: string) -> Wrapper {
  Wrapper { alpha: core.make_alpha(x + LIB_OFFSET), beta: core.make_beta(s) }
}

function pick_union(flag: bool) -> core.Alpha | core.Beta {
  if (flag) { core.make_alpha(1) } else { core.make_beta("x") }
}

function pick_box(flag: bool) -> BoxA | BoxB {
  if (flag) { BoxA { x: 1 } } else { BoxB { y: "b" } }
}

function pick_triple(k: int) -> core.Gamma | core.Alpha | core.Beta {
  if (k == 0) {
    core.make_gamma(true)
  } else if (k == 1) {
    core.make_alpha(2)
  } else {
    core.make_beta("y")
  }
}
"#,
    );

    // Workspace package `app` with >= 40 functions across multiple files, globals,
    // foreign impls, foreign unions in varied orders, and closures.
    let app = db.add_package(SourceRootKind::Workspace, Some("app"), vec![("lib", pkg_b)]);
    db.add_file(
        app,
        "base.baml",
        r#"
class LocalItem {
  name: string
  count: int

  function score(self) -> int throws never {
    self.count * 2
  }
}

implements lib.Labelled for LocalItem {
  function label(self) -> string throws never {
    self.name
  }
}

const APP_BASE: int = 100;
const APP_TOTAL: int = APP_BASE + lib.LIB_OFFSET;

function small_add(x: int, y: int) -> int {
  x + y
}
"#,
    );

    for file_idx in 0..3 {
        let mut src = String::new();
        for local_idx in 0..12 {
            let n = file_idx * 12 + local_idx;
            let body = match n % 6 {
                0 => format!(
                    r#"
function fn_{n}(x: int) -> int {{
  own w = lib.wrap_pair(x + {n}, "s{n}");
  small_add(w.alpha.a, APP_TOTAL)
}}
"#
                ),
                1 => format!(
                    r#"
function fn_{n}(flag: bool) -> int {{
  own _u = lib.pick_union(flag);
  own b = lib.pick_box(flag);
  match (b) {{
    borrow a: lib.BoxA => a.x + {n}
    _ => {n}
  }}
}}
"#
                ),
                2 => format!(
                    r#"
function fn_{n}(arr: int[]) -> int {{
  own bias = {n};
  own mapped = arr.map((v: int) -> int {{ small_add(v, bias) }});
  mapped.length()
}}
"#
                ),
                3 => format!(
                    r#"
function fn_{n}(k: int) -> string {{
  own item = LocalItem {{ name: "n{n}", count: k + {n} }};
  own _t = lib.pick_triple(k);
  item.tagged()
}}
"#
                ),
                4 => format!(
                    r#"
function fn_{n}(x: int) -> int {{
  own item = LocalItem {{ name: "m{n}", count: x }};
  own f = (d: int) -> int |own item| {{ item.score() + d + {n} }};
  f(lib.LIB_OFFSET)
}}
"#
                ),
                _ => format!(
                    r#"
function fn_{n}(a: int, b: int) -> int {{
  own u: lib.BoxB | lib.BoxA | int = if (a > b) {{
    lib.BoxB {{ y: "hi" }}
  }} else if (a < b) {{
    lib.BoxA {{ x: b }}
  }} else {{
    a + b + {n}
  }};
  own _t = lib.pick_triple(a);
  match (u) {{
    borrow i: int => i
    _ => {n}
  }}
}}
"#
                ),
            };
            src.push_str(&body);
        }
        db.add_file(app, &format!("shard_{file_idx}.baml"), &src);
    }

    assert_no_type_errors(&db, "", app.files(&db));

    // Verify O0 & O1 lowering: serial == parallel (byte-identical payload digest).
    for opt in [OptLevel::Zero, OptLevel::One] {
        let serial_local = build_package_local_with_mode(&db, app, opt, false)
            .unwrap_or_else(|e| panic!("serial local lowering at {opt:?} failed: {e}"));
        assert!(
            serial_local.funcs.local_len() >= 36,
            "fixture must exceed parallel threshold (got {} funcs)",
            serial_local.funcs.local_len()
        );
        verify_bcu_module(
            &db,
            app,
            &format!("determinism:serial_local@{opt:?}"),
            &serial_local,
        );
        let serial_digest = serial_local.payload_digest();

        for run in 0..3 {
            let parallel_local = build_package_local_with_mode(&db, app, opt, true)
                .unwrap_or_else(|e| panic!("parallel local lowering run {run} at {opt:?}: {e}"));
            assert_eq!(
                parallel_local, serial_local,
                "parallel vs serial local BcuModule diverged at {opt:?} (run {run})"
            );
            assert_eq!(
                parallel_local.payload_digest(),
                serial_digest,
                "parallel vs serial local payload_digest diverged at {opt:?} (run {run})"
            );
        }

        let salsa = lower_package(&db, app, opt)
            .as_ref()
            .unwrap_or_else(|e| panic!("salsa lowering at {opt:?} failed: {e}"));
        assert_eq!(salsa.as_ref(), &serial_local);
        assert_eq!(salsa.payload_digest(), serial_digest);
    }
}

#[test]
fn parallel_stdlib_lowering_matches_serial_byte_for_byte() {
    let (db, stdlib_roots) = BridgeTestDb::new_with_stdlib();
    for (name, root) in &stdlib_roots {
        for opt in [OptLevel::Zero, OptLevel::One] {
            let serial_local = build_package_local_with_mode(&db, *root, opt, false)
                .unwrap_or_else(|e| panic!("serial stdlib `{name}`@{opt:?} failed: {e}"));
            let parallel_local = build_package_local_with_mode(&db, *root, opt, true)
                .unwrap_or_else(|e| panic!("parallel stdlib `{name}`@{opt:?} failed: {e}"));
            assert_eq!(
                parallel_local, serial_local,
                "stdlib `{name}` local BcuModule diverged at {opt:?}"
            );
            assert_eq!(
                parallel_local.payload_digest(),
                serial_local.payload_digest(),
                "stdlib `{name}` local digest diverged at {opt:?}"
            );
        }
    }
}

#[test]
fn parallel_lowering_invalidates_on_body_edits() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

    let core = db.add_package(SourceRootKind::Dependency, Some("core"), vec![]);
    db.add_file(
        core,
        "core.baml",
        r#"
class CoreItem {
  v: int
}
"#,
    );

    let dep = db.add_package(
        SourceRootKind::Dependency,
        Some("dep"),
        vec![("core", core)],
    );
    db.add_file(
        dep,
        "dep.baml",
        r#"
function apply_core(v: int, f: (core.CoreItem) -> int) -> int {
  f(core.CoreItem { v: v })
}
"#,
    );

    let app = db.add_package(SourceRootKind::Workspace, Some("app"), vec![("dep", dep)]);
    let helper_file = db.add_file(
        app,
        "helper.baml",
        r#"
function local_helper(x: int) -> int {
  x + 10
}
"#,
    );
    let mut app_src_v1 = String::from(
        "function target(x: int) -> int {\n  local_helper(dep.apply_core(x, (c) -> int { c.v })) + 111\n}\n",
    );
    for i in 0..20 {
        use std::fmt::Write as _;
        let _ = writeln!(
            app_src_v1,
            "function pad_{i}(x: int) -> int {{\n  local_helper(x) + {i}\n}}"
        );
    }
    let app_file = db.add_file(app, "main.baml", &app_src_v1);

    let o0_before = lower_package(&db, app, OptLevel::Zero)
        .as_ref()
        .expect("initial O0 lowers cleanly")
        .clone();
    let o1_before = lower_package(&db, app, OptLevel::One)
        .as_ref()
        .expect("initial O1 lowers cleanly")
        .clone();
    assert!(
        o0_before.funcs.local_len() >= 20,
        "fixture must exceed parallel threshold"
    );
    assert!(code_mentions(&o0_before, 111));
    assert!(code_mentions(&o1_before, 111));

    // 1. Body-only edit in `app/main.baml` (signatures and `interface_digest(app)` unchanged):
    //    both O0 and O1 `lower_package` must invalidate and reflect `222`.
    let app_src_v2 = app_src_v1.replace("111", "222");
    app_file.set_text(&mut db).to(app_src_v2);

    let o0_after_app_edit = lower_package(&db, app, OptLevel::Zero)
        .as_ref()
        .expect("O0 after app body edit lowers cleanly")
        .clone();
    let o1_after_app_edit = lower_package(&db, app, OptLevel::One)
        .as_ref()
        .expect("O1 after app body edit lowers cleanly")
        .clone();
    assert_ne!(
        o0_after_app_edit.payload_digest(),
        o0_before.payload_digest()
    );
    assert_ne!(
        o1_after_app_edit.payload_digest(),
        o1_before.payload_digest()
    );
    assert!(code_mentions(&o0_after_app_edit, 222));
    assert!(!code_mentions(&o0_after_app_edit, 111));
    assert!(code_mentions(&o1_after_app_edit, 222));
    assert!(!code_mentions(&o1_after_app_edit, 111));

    // 2. Body-only edit in `app/helper.baml` (signature unchanged):
    //    O1 `lower_package` must invalidate and reflect `777`.
    helper_file.set_text(&mut db).to(r#"
function local_helper(x: int) -> int {
  x + 777
}
"#
    .to_owned());

    let o1_after_helper_edit = lower_package(&db, app, OptLevel::One)
        .as_ref()
        .expect("O1 after local helper body edit lowers cleanly")
        .clone();
    assert_ne!(
        o1_after_helper_edit.payload_digest(),
        o1_after_app_edit.payload_digest()
    );
    assert!(code_mentions(&o1_after_helper_edit, 777));

    core.set_self_name(&mut db)
        .to(Some(Name::new("core_renamed")));
    let o0_after_rename = lower_package(&db, app, OptLevel::Zero)
        .as_ref()
        .expect("O0 after core rename lowers cleanly")
        .clone();
    let target_fn = o0_after_rename
        .funcs
        .locals()
        .iter()
        .find(|f| matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == "target"))
        .expect("target local func");
    let display_param = &target_fn.body.lambdas[0]
        .signature
        .as_ref()
        .expect("lambda signature")
        .display_param_types[0];
    assert!(
        display_param.contains("core_renamed"),
        "expected updated core self_name in lambda display_param_types, got `{display_param}`"
    );
}

#[test]
fn rust_method_inherits_enclosing_class_crate() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();
    let pkg = db.add_package(SourceRootKind::Stdlib, Some("std_fs_test"), vec![]);
    db.add_file(
        pkg,
        "fs.baml",
        r#"
rust "std_fs" class File {
    rust function _open(path: string) -> File throws never
    rust function _read(self) -> string throws never
    rust "std_fs_extra" function _stat(path: string) -> int throws never
}
"#,
    );

    let bcu = lower_package(&db, pkg, OptLevel::Zero)
        .as_ref()
        .expect("O0 lowering succeeds")
        .clone();

    let method_crate = |method_name: &str| -> Option<String> {
        let lf = bcu
            .funcs
            .locals()
            .iter()
            .find(
                |f| matches!(&f.key, FuncKey::Method { name, .. } if name.as_str() == method_name),
            )
            .unwrap_or_else(|| panic!("missing method `{method_name}`"));
        match &lf.body.kind {
            baml_bcu::mir::MirFunctionKind::Builtin {
                rust: Some(meta), ..
            } => meta.crate_name.as_ref().map(|n| n.as_str().to_string()),
            other => panic!("expected rust builtin for `{method_name}`, got {other:?}"),
        }
    };

    assert_eq!(method_crate("_open").as_deref(), Some("std_fs"));
    assert_eq!(method_crate("_read").as_deref(), Some("std_fs"));
    assert_eq!(method_crate("_stat").as_deref(), Some("std_fs_extra"));
}

fn assert_no_type_errors(db: &BridgeTestDb, label: &str, files: &[SourceFile]) {
    let funcs = files.iter().flat_map(|&file| file_functions(db, file));
    for &func in funcs {
        if is_required_interface_method(db, func) {
            continue;
        }
        let infer = baml_compiler2_hir_ty::infer::infer_body(
            db,
            baml_compiler2_hir::body::BodyOwnerId::Function(func),
        );
        let errs: Vec<_> = infer
            .diagnostics
            .iter()
            .filter(|d| d.severity == baml_compiler2_hir_ty::diagnostics::DiagnosticSeverity::Error)
            .collect();
        assert!(
            errs.is_empty(),
            "{label}function `{}` has type errors: {errs:#?}",
            function_data(db, func).name
        );
    }
}

fn assert_lowers_cleanly(name: &str, src: &str) {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();
    let pkg = db.add_package(SourceRootKind::Workspace, Some(name), vec![]);
    let file = db.add_file(pkg, "main.baml", src);
    assert_no_type_errors(&db, "", &[file]);
    let bcu = lower_package(&db, pkg, OptLevel::Zero);
    assert!(
        bcu.is_ok(),
        "expected O0 lowering to succeed, got {:?}",
        bcu.as_ref().err()
    );
}

#[test]
fn nb132_for_empty_condition_lowers_cleanly() {
    assert_lowers_cleanly(
        "nb132",
        r#"
function main() -> int {
    own n = 0;
    for (own i = 0; ; i += 1) {
        n += 1;
        if (i == 2) {
            break;
        }
    }
    n
}
"#,
    );
}

#[test]
fn nb133_interface_default_nested_field_assign_lowers_cleanly() {
    assert_lowers_cleanly(
        "nb133",
        r#"
class Var { mut x: int }
interface HasOut {
    mut output: Var
    function bump(mut self) -> void throws never { self.output.x = 5; }
}
class C {
    mut output: Var
    implements HasOut {}
}
function main() -> int {
    own c = C { output: Var { x: 1 } };
    c.bump();
    c.output.x
}
"#,
    );
}

#[test]
fn nb134_never_call_narrows_like_return() {
    assert_lowers_cleanly(
        "nb134",
        r#"
function pick(mut xs: int[][]) -> int {
    own x = xs.pop();
    if (x == null) {
        baml.sys.panic("non-empty");
    }
    x.length()
}
function main() -> int {
    own xs = [[1, 2, 3]];
    pick(mut xs)
}
"#,
    );
}

#[test]
fn expanding_inline_functions_across_same_relative_file_path_does_not_collide() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();

    // Two distinct foreign packages (`lib1`, `lib2`) whose `inline` functions
    // are expanded into `app`, and `app` itself, all share `artifact_source_path == "main.baml"`.
    let lib1 = db.add_package(SourceRootKind::Stdlib, Some("lib1"), vec![]);
    let lib1_file = db.add_file(
        lib1,
        "main.baml",
        "inline function helper1(x: int) -> int throws never { x + 41 }\n",
    );
    let lib2 = db.add_package(SourceRootKind::Stdlib, Some("lib2"), vec![]);
    let lib2_file = db.add_file(
        lib2,
        "main.baml",
        "inline function helper2(x: int) -> int throws never { x + 1 }\n",
    );
    let app = db.add_package(
        SourceRootKind::Workspace,
        Some("app"),
        vec![("lib1", lib1), ("lib2", lib2)],
    );
    let app_file = db.add_file(
        app,
        "main.baml",
        "function run(n: int) -> int throws never { lib1.helper1(n) + lib2.helper2(n) }\n",
    );
    assert_no_type_errors(&db, "", &[lib1_file, lib2_file, app_file]);

    let o1 = lower_package(&db, app, OptLevel::One)
        .as_ref()
        .expect("O1 lowering with shared `main.baml` must succeed");
    o1.validate(false).expect("O1 BcuModule validates");

    let run_fn = o1
        .funcs
        .locals()
        .iter()
        .find(|f| matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == "run"))
        .expect("run");
    assert!(!run_fn.body.inline_scopes.is_empty());

    let resolver = BcuResolver::new(&db, app, o1).expect("BcuResolver::new");
    let resolved_files: Vec<Option<SourceFile>> = (0..o1.files.len())
        .map(|i| resolver.resolve_file(BcuFileId::new(u32::try_from(i).unwrap())))
        .collect();
    assert_eq!(resolved_files[0], Some(app_file));
    assert!(resolved_files[1..].contains(&Some(lib1_file)));
    assert!(resolved_files[1..].contains(&Some(lib2_file)));
}

/// Whether the code of `module` holds the `int` constant `value`.
fn code_mentions(module: &BcuModule, value: i64) -> bool {
    struct FindInt(i64);
    impl<'m> bcu_mir::MirVisitor<'m, ()> for FindInt {
        fn visit_constant(&mut self, constant: &'m bcu_mir::Constant) -> ControlFlow<()> {
            if matches!(constant, bcu_mir::Constant::Int(found) if *found == self.0) {
                return ControlFlow::Break(());
            }
            self.super_constant(constant)
        }
    }
    module
        .funcs
        .locals()
        .iter()
        .any(|func| bcu_mir::MirVisitor::visit_local_func(&mut FindInt(value), func).is_break())
}

#[test]
fn two_packages_with_one_interface_are_told_apart_by_their_routes() {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();
    let token = "class Token { value: int }\n";
    let left = db.add_package(SourceRootKind::Dependency, Some("leaf"), vec![]);
    db.add_file(left, "leaf.baml", token);
    let right = db.add_package(SourceRootKind::Dependency, Some("leaf"), vec![]);
    db.add_file(right, "leaf.baml", token);
    assert_eq!(interface_digest(&db, left), interface_digest(&db, right));
    let mid = db.add_package(
        SourceRootKind::Dependency,
        Some("mid"),
        vec![("left", left), ("right", right)],
    );
    db.add_file(
        mid,
        "mid.baml",
        "function make() -> left.Token { left.Token { value: 1 } }\n",
    );
    let app = db.add_package(SourceRootKind::Workspace, Some("app"), vec![("mid", mid)]);
    let app_file = db.add_file(
        app,
        "app.baml",
        "function run() -> int { own token = mid.make(); token.value }\n",
    );
    assert_no_type_errors(&db, "", &[app_file]);

    let module = lower_package(&db, app, OptLevel::One)
        .as_ref()
        .expect("the route tells `Token`'s package from its twin");
    let resolver = BcuResolver::new(&db, app, module).expect("the table binds");
    let edges = || {
        module
            .dependencies
            .slots()
            .flat_map(|slot| module.dependencies.edges_of(slot))
    };
    let token_package = edges()
        .find(|edge| edge.name.as_str() == "left")
        .expect("the table names `Token`'s package by `mid`'s edge `left`")
        .to;
    assert_eq!(resolver.resolve_slot(token_package), Some(left));
    assert!(
        edges().all(|edge| edge.name.as_str() != "right"),
        "nothing `app` uses reaches it through `right`"
    );
}

#[test]
fn diamond_transitive_locator_unifies_propagates_and_is_route_invariant() {
    use baml_compiler2_hir_ty::package_interface::{export_interface, import_interface};

    let build_diamond = |b_has_d: bool, b_first: bool| {
        let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();
        let d = db.add_package(SourceRootKind::Dependency, Some("d"), vec![]);
        let d_file = db.add_file(d, "d.baml", "class Token { value: int }\n");

        let b = db.add_package(
            SourceRootKind::Dependency,
            Some("b"),
            if b_has_d { vec![("d_b", d)] } else { vec![] },
        );
        let b_src = if b_has_d {
            "function from_b() -> d_b.Token { d_b.Token { value: 1 } }\n"
        } else {
            "function noop() -> int { 0 }\n"
        };
        let b_file = db.add_file(b, "b.baml", b_src);

        let c = db.add_package(SourceRootKind::Dependency, Some("c"), vec![("d_c", d)]);
        let c_file = db.add_file(
            c,
            "c.baml",
            "function from_c() -> d_c.Token { d_c.Token { value: 2 } }\n",
        );

        let app = db.add_package(
            SourceRootKind::Workspace,
            Some("app"),
            vec![("b", b), ("c", c)],
        );
        let app_src = match (b_has_d, b_first) {
            (true, true) => {
                "let shared = if (true) { b.from_b() } else { c.from_c() }\n\
                 function pick(f: bool) -> int { (if (f) { b.from_b() } else { c.from_c() }).value }\n"
            }
            (true, false) => {
                "let shared = if (true) { c.from_c() } else { b.from_b() }\n\
                 function pick(f: bool) -> int { (if (f) { c.from_c() } else { b.from_b() }).value }\n"
            }
            (false, _) => {
                "let shared = c.from_c()\n\
                 function pick(f: bool) -> int { c.from_c().value }\n"
            }
        };
        let app_file = db.add_file(app, "app.baml", app_src);
        assert_no_type_errors(&db, "", &[d_file, b_file, c_file, app_file]);
        (db, d, d_file, b, b_file, c_file, app)
    };

    let (mut db, d, d_file, _, b_file, c_file, app) = build_diamond(true, true);
    let (db_rev, _, _, _, _, _, app_rev) = build_diamond(true, false);
    let d_digest_v1 = interface_digest(&db, d);
    let app_meta_v1 = export_interface(&db, app);
    let app_bcu_v1 = lower_package(&db, app, OptLevel::Zero)
        .as_ref()
        .expect("app O0")
        .clone();
    assert_eq!(
        app_meta_v1.payload_digest(),
        export_interface(&db_rev, app_rev).payload_digest()
    );
    let transitive_digests = |deps: &Dependencies| -> Vec<_> {
        transitive(deps)
            .into_iter()
            .filter_map(|slot| deps.get(slot)?.digest())
            .collect()
    };
    let routes_to_d = |deps: &Dependencies| -> Vec<String> {
        let d = transitive(deps);
        deps.slots()
            .flat_map(|from| deps.edges_of(from).iter().map(move |edge| (from, edge)))
            .filter(|(_, edge)| d.contains(&edge.to))
            .map(|(from, edge)| {
                let via = deps
                    .direct_edge(from)
                    .expect("reached through a direct dependency");
                format!("{via}.{}", edge.name)
            })
            .collect()
    };
    for deps in [&app_meta_v1.dependencies, &app_bcu_v1.dependencies] {
        let mut routes = routes_to_d(deps);
        routes.sort();
        assert_eq!(routes, ["b.d_b", "c.d_c"]);
    }
    assert_eq!(
        transitive_digests(&app_meta_v1.dependencies),
        vec![d_digest_v1]
    );
    assert_eq!(
        transitive_digests(&app_bcu_v1.dependencies),
        vec![d_digest_v1]
    );

    // 2. `app` was compiled reading `b.d_b` and `c.d_c` as one package. Once
    //    `b` drops its edge to `d`, `app`'s artifacts no longer bind: a route
    //    they record leads nowhere. `b`'s interface digest is rebased by hand
    //    so that the refusal is the route's and not the digest's.
    let (db_dropped, _, _, b_dropped, _, _, app_dropped) = build_diamond(false, false);
    let mut app_meta_rebased = app_meta_v1;
    let b_slot = app_meta_rebased
        .dependencies
        .own
        .iter()
        .find(|edge| edge.name.as_str() == "b")
        .expect("`app` reaches `b` by its own edge")
        .to;
    match &mut app_meta_rebased.dependencies.entries[b_slot.dependency_index().expect("a slot")] {
        Locator::Package { digest, .. } => *digest = interface_digest(&db_dropped, b_dropped),
        Locator::Prelude(_) => panic!("`b` is no language package"),
    }
    let unknown_edge = |error: &baml_type::wire::BindError| {
        matches!(
            error,
            baml_type::wire::BindError::UnknownEdge { edge, .. } if edge.as_str() == "d_b"
        )
    };
    match import_interface(&db_dropped, app_dropped, &app_meta_rebased) {
        Err(baml_compiler2_hir_ty::package_interface::ImportError::Bind(error)) => {
            assert!(unknown_edge(&error), "{error}");
        }
        other => panic!("expected the route through `b` to be refused, got {other:?}"),
    }
    match BcuResolver::new(&db_dropped, app_dropped, &app_bcu_v1) {
        Err(error) => assert!(
            unknown_edge(&error)
                || matches!(error, baml_type::wire::BindError::DigestMismatch { .. }),
            "{error}"
        ),
        Ok(_) => panic!("expected `app`'s unit not to bind once `b` dropped its edge"),
    }

    d_file
        .set_text(&mut db)
        .to("class Token { value: int, tag: string }\n".to_owned());
    b_file
        .set_text(&mut db)
        .to("function from_b() -> d_b.Token { d_b.Token { value: 1, tag: \"b\" } }\n".to_owned());
    c_file
        .set_text(&mut db)
        .to("function from_c() -> d_c.Token { d_c.Token { value: 2, tag: \"c\" } }\n".to_owned());
    let d_digest_v2 = interface_digest(&db, d);
    let app_bcu_v2 = lower_package(&db, app, OptLevel::Zero)
        .as_ref()
        .expect("app O0 v2")
        .clone();
    assert_ne!(d_digest_v1, d_digest_v2);
    assert_ne!(app_bcu_v1.payload_digest(), app_bcu_v2.payload_digest());
    assert_eq!(
        transitive_digests(&app_bcu_v2.dependencies),
        vec![d_digest_v2]
    );
}

fn transitive(table: &Dependencies) -> Vec<DepSlot> {
    table
        .slots()
        .filter(|slot| {
            matches!(table.get(*slot), Some(Locator::Package { .. }))
                && table.direct_edge(*slot).is_none()
        })
        .collect()
}

fn transit_chain(c_src: &str, a_src: &str, app_src: &str) -> (BridgeTestDb, SourceRoot) {
    let (mut db, _stdlib) = BridgeTestDb::new_with_stdlib();
    let kind = SourceRootKind::Dependency;
    let e = db.add_package(kind, Some("e"), vec![]);
    let e_file = db.add_file(e, "e.baml", "class V { n: int }\n");
    let c = db.add_package(kind, Some("c"), vec![("e", e)]);
    let c_file = db.add_file(c, "c.baml", c_src);
    let a = db.add_package(kind, Some("a"), vec![("c", c)]);
    let a_file = db.add_file(a, "a.baml", a_src);
    let app = db.add_package(SourceRootKind::Workspace, Some("app"), vec![("a", a)]);
    let app_file = db.add_file(app, "app.baml", app_src);
    assert_no_type_errors(&db, "", &[e_file, c_file, a_file, app_file]);
    (db, app)
}

fn assert_every_entry_reached(label: &str, table: &Dependencies) {
    let unreached: Vec<DepSlot> = table
        .slots()
        .filter(|slot| matches!(table.get(*slot), Some(Locator::Package { .. })))
        .filter(|slot| {
            !table
                .slots()
                .any(|from| table.edges_of(from).iter().any(|edge| edge.to == *slot))
        })
        .collect();
    assert!(
        unreached.is_empty(),
        "{label}: unreached entries {unreached:?} in {table:?}"
    );
}

#[test]
fn transit_field_of_a_dependency_type_reaches_its_package() {
    let (db, app) = transit_chain(
        "class T { v: e.V }\nfunction get() -> T { T { v: e.V { n: 1 } } }\n",
        "function f() -> c.T { c.get() }\n",
        "function run() -> int { a.f().v.n }\n",
    );
    for opt in [OptLevel::Zero, OptLevel::One] {
        let unit = lower_package(&db, app, opt).as_ref().expect("app unit");
        assert_every_entry_reached("app unit", &unit.dependencies);
        BcuResolver::new(&db, app, unit).expect("app's unit binds");
    }
}

#[test]
fn transit_alias_through_a_dependency_reaches_its_package() {
    let (db, app) = transit_chain(
        "type A = e.V\nfunction get() -> A { e.V { n: 1 } }\n",
        "function f() -> c.A { c.get() }\n",
        "function run() -> int { a.f().n }\n",
    );
    let unit = lower_package(&db, app, OptLevel::Zero)
        .as_ref()
        .expect("app unit");
    assert_every_entry_reached("app unit", &unit.dependencies);
    BcuResolver::new(&db, app, unit).expect("app's unit binds");
}

#[test]
fn transit_inferred_global_type_reaches_its_package() {
    use baml_compiler2_hir_ty::package_interface::{export_interface, import_interface};
    let (db, app) = transit_chain(
        "class T { v: e.V }\nfunction get() -> T { T { v: e.V { n: 1 } } }\n",
        "function f() -> c.T { c.get() }\n",
        "let g = a.f().v\n",
    );
    let meta = export_interface(&db, app);
    assert_every_entry_reached("app interface", &meta.dependencies);
    import_interface(&db, app, &meta).expect("app's interface reimports");
}

#[test]
fn mutex_with_pure_lends_and_inline_once_drop_cleanup() {
    let (mut db, _std) = BridgeTestDb::new_with_stdlib();
    let app = db.add_package(SourceRootKind::Workspace, Some("app"), vec![]);
    let src = r#"
class Log {
    mut entries: int[],
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.entries.push(99);
        }
    }
}

class Cart {
    mut items: string[],
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.items.clear();
        }
    }
}

function bump(mut x: int) -> void {
    x += 1;
}

function add_item(mut cart: Cart) -> void {
    cart.items.push("named");
}

function first_item(cart: Cart) -> string lends { cart.items } {
    lend cart.items[0]
}

function first_item_mut(mut cart: Cart) -> string lends mut { mut cart.items } {
    lend cart.items[0]
}

function exercise(own m_int: baml.sync.Mutex<int>, own m_cart: baml.sync.Mutex<Cart>) -> string {
    m_int.with((mut count) -> { count += 1; });
    m_int.with((count) -> { count += 2; });
    m_int.with(bump);

    m_cart.with((mut cart) -> { cart.items.push("inline"); });
    m_cart.with(add_item);

    own log = Log { entries: [1] };
    m_cart.with((mut cart) -> |own log| {
        own taken = log;
        taken.entries.push(2);
        cart = Cart { items: ["replaced"] };
    });

    own c = Cart { items: ["a", "b"] };
    borrow s = first_item(c);
    own out = s;
    borrow mut sm = first_item_mut(mut c);
    sm = "z";
    out
}
"#;
    let file = db.add_file(app, "main.baml", src);
    for &f in file_functions(&db, file) {
        let res =
            crate::check_body_borrows(&db, baml_compiler2_hir::body::BodyOwnerId::Function(f));
        assert!(
            res.diagnostics.is_empty(),
            "borrowck failed for `{}`: {:?}",
            function_data(&db, f).name,
            res.diagnostics
        );
    }

    for opt in [OptLevel::Zero, OptLevel::One] {
        let unit = lower_package(&db, app, opt).as_ref().expect(
            "app lowers cleanly with Mutex.with, pure lends, and drop-thunked once closure",
        );

        // 1. Pure `lends` returns `string` directly (NO 2-tuple!), and `lends mut` returns `Unknown` (SlotRef) directly (NO 2-tuple!).
        let find_fn = |name: &str| {
            unit.funcs
                .locals()
                .iter()
                .find(|f| matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == name))
                .map(|f| &f.body)
                .unwrap_or_else(|| panic!("missing function `{name}`"))
        };
        let bcu_mir::MirFunctionKind::Bytecode(first_body) = &find_fn("first_item").kind else {
            panic!("first_item should be bytecode");
        };
        assert_eq!(
            first_body.locals[0].ty,
            bcu_mir::RuntimeTy::String,
            "pure `lends` must return `Ret` directly, not a 2-tuple"
        );

        let bcu_mir::MirFunctionKind::Bytecode(first_mut_body) = &find_fn("first_item_mut").kind
        else {
            panic!("first_item_mut should be bytecode");
        };
        assert_eq!(
            first_mut_body.locals[0].ty,
            bcu_mir::RuntimeTy::Unknown,
            "pure `lends mut` must return `SlotRef` (`Unknown`) directly, not a 2-tuple"
        );

        // 2. Verify `exercise` emits `ClosureTakeDropThunk` for the inline `|own log|` `Mutex.with` closure.
        let bcu_mir::MirFunctionKind::Bytecode(ex_body) = &find_fn("exercise").kind else {
            panic!("exercise should be bytecode");
        };
        let has_take_drop_thunk = ex_body.blocks.iter().any(|bb| {
            bb.statements.iter().any(|stmt| {
                matches!(
                    &stmt.kind,
                    bcu_mir::StatementKind::Assign {
                        value: bcu_mir::Rvalue::Heap {
                            op: bcu_mir::InlineHeapOp::InPlaceMut(
                                bcu_mir::InPlaceMutHeapOp::ClosureTakeDropThunk
                            ),
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            has_take_drop_thunk,
            "inline non-escaping `once` closure with `baml.Drop` capture must emit call-site `ClosureTakeDropThunk` cleanup"
        );
    }
}

#[test]
fn clean_c1_borrowed_flags_drop_finish_reflect_is_owned_and_nll_drops() {
    let (mut db, _) = BridgeTestDb::new_with_stdlib();
    let app = db.add_package(SourceRootKind::Workspace, None, vec![]);
    let src = r#"
class Ticket {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void {
        }
    }
}

class Holder {
    ticket: Ticket,
    count: int,
}

class Pair2 {
    a: Ticket,
    b: Ticket,
}

function inspect_pair(p: Pair2) -> bool {
    reflect.is_owned(p)
}

function inspect_mut(mut t: Ticket) -> bool {
    reflect.is_owned(t)
}

function make_holder(t: Ticket) -> Holder lends { t } {
    borrow h = Holder { ticket: t, count: 1 };
    lend h;
}

function pick_or_make(t: Ticket, flag: bool) -> Ticket lends { t } {
    if (flag) {
        lend t;
    } else {
        lend Ticket { id: 99 };
    }
}

function pick_mut(mut a: Ticket, mut b: Ticket, flag: bool) -> Ticket lends mut { mut a, mut b } {
    if (flag) {
        lend a;
    } else {
        lend b;
    }
}

function make_mut_fresh(mut a: Ticket, flag: bool) -> Ticket lends mut { mut a } {
    if (flag) {
        lend a;
    } else {
        lend Ticket { id: 77 };
    }
}

function exercise_clean_c1(flag: bool) -> bool {
    own t1 = Ticket { id: 1 };
    own t2 = Ticket { id: 2 };
    own r_own = reflect.is_owned(t1);

    borrow b1 = t1;
    own r_bor = reflect.is_owned(b1);

    borrow mut m1 = t1;
    own r_alias = reflect.is_owned(m1);

    // View literal with mixed borrowed + own fields, plus inline call-arg view.
    borrow p = Pair2 { a: t1, b: own t2 };
    own r_view = reflect.is_owned(p);
    own r_view_a = reflect.is_owned(p.a);
    own r_view_b = reflect.is_owned(p.b);
    own r_inline = inspect_pair(Pair2 { a: t1, b: Ticket { id: 3 } });

    // NLL release of `p` before mutating `t1`!
    own r_mut = inspect_mut(mut t1);

    // Dynamic `lends` and `lends mut` bindings.
    borrow dyn_t = pick_or_make(t1, flag);
    own r_dyn = reflect.is_owned(dyn_t);

    own t3 = Ticket { id: 30 };
    borrow mut dyn_m = make_mut_fresh(mut t3, flag);
    own r_dyn_m = reflect.is_owned(dyn_m);
    dyn_m = Ticket { id: 31 };

    // Short-circuit unnamed `lends` call!
    if (flag && make_holder(t1).count > 0) {
        own _ = 1;
    }

    r_own && !r_bor && !r_alias && r_view && !r_view_a && r_view_b && !r_inline && !r_mut && r_dyn && r_dyn_m
}
"#;
    let file = db.add_file(app, "main.baml", src);
    for &f in file_functions(&db, file) {
        let res =
            crate::check_body_borrows(&db, baml_compiler2_hir::body::BodyOwnerId::Function(f));
        assert!(
            res.diagnostics.is_empty(),
            "borrowck failed for `{}`: {:?}",
            function_data(&db, f).name,
            res.diagnostics
        );
    }

    for opt in [OptLevel::Zero, OptLevel::One] {
        let unit = lower_package(&db, app, opt)
            .as_ref()
            .expect("Clean C1 Wave 2 exercise lowers and verifies cleanly");
        let find_body = |name: &str| {
            let f = unit
                .funcs
                .locals()
                .iter()
                .find(|f| matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == name))
                .unwrap_or_else(|| panic!("missing function `{name}`"));
            let bcu_mir::MirFunctionKind::Bytecode(body) = &f.body.kind else {
                panic!("{name} should be bytecode");
            };
            body
        };
        let has_heap_op = |body: &bcu_mir::MirFunctionBody, target: bcu_mir::InlineHeapOp| {
            body.blocks.iter().any(|bb| {
                bb.statements.iter().any(|stmt| {
                    matches!(
                        &stmt.kind,
                        bcu_mir::StatementKind::Assign {
                            value: bcu_mir::Rvalue::Heap { op, .. },
                            ..
                        } if *op == target
                    )
                })
            })
        };

        let ex_body = find_body("exercise_clean_c1");
        assert!(
            has_heap_op(
                ex_body,
                bcu_mir::InlineHeapOp::Pure(bcu_mir::PureHeapOp::MarkBorrowed)
            ),
            "exercise_clean_c1 must emit PureHeapOp::MarkBorrowed"
        );
        assert!(
            has_heap_op(
                ex_body,
                bcu_mir::InlineHeapOp::Pure(bcu_mir::PureHeapOp::IsOwned)
            ),
            "exercise_clean_c1 must emit PureHeapOp::IsOwned"
        );
        assert!(
            has_heap_op(
                ex_body,
                bcu_mir::InlineHeapOp::InPlaceMut(bcu_mir::InPlaceMutHeapOp::DropFinish)
            ),
            "exercise_clean_c1 must emit InPlaceMutHeapOp::DropFinish for Ticket drops"
        );

        let pick_mut_body = find_body("pick_mut");
        assert!(
            has_heap_op(
                pick_mut_body,
                bcu_mir::InlineHeapOp::Pure(bcu_mir::PureHeapOp::MarkBorrowed)
            ),
            "pick_mut must mark lent BorrowPlace SlotRef with MarkBorrowed"
        );

        let pick_or_make_body = find_body("pick_or_make");
        assert!(
            has_heap_op(
                pick_or_make_body,
                bcu_mir::InlineHeapOp::Pure(bcu_mir::PureHeapOp::MarkBorrowed)
            ),
            "pick_or_make must mark lent BorrowPlace with MarkBorrowed"
        );
    }
}

#[test]
fn phase_a3_overwrite_drops_map_set_defer_maybe_assigned_and_pending_drains() {
    let (mut db, _) = BridgeTestDb::new_with_stdlib();
    let app = db.add_package(SourceRootKind::Workspace, None, vec![]);
    let src = r#"
class Ticket {
    id: int,
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class Holder {
    mut item: Ticket,
}

function make_ticket(id: int) -> Ticket throws never {
    Ticket { id: id }
}

function get_key() -> string throws never {
    "k"
}

function maybe_throw(flag: bool) -> null {
    if (flag) {
        throw "boom";
    }
    null
}

function run_once(cb: once () -> void throws never, do_call: bool) -> void throws never {
    if (do_call) {
        cb();
    }
}

function test_overwrites_and_map_set(mut h: Holder, mut arr: Ticket[], mut m: map<string, Ticket>) -> void {
    // Field overwrite (assign + call dest)
    h.item = Ticket { id: 1 };
    h.item = make_ticket(2);

    // Array index overwrite (assign + call dest)
    arr[0] = Ticket { id: 3 };
    arr[0] = make_ticket(4);

    // Impure map index assign + MutPlaceAlias map assign -> MUST lower via MapSet!
    m[get_key()] = Ticket { id: 5 };
    m[get_key()] = make_ticket(6);
    borrow mut slot = m["k"];
    slot = Ticket { id: 7 };
}

function test_defer_overwrite_nested_try_and_maybe_assigned(cond: bool, fail: bool) -> null {
    own x = Ticket { id: 1 };
    defer {
        x = Ticket { id: 2 };
    };
    defer {
        x = make_ticket(3);
        maybe_throw(fail);
    };
    maybe_throw(fail) catch (e) {
        _ => {
            maybe_throw(fail) catch (e2) {
                _ => null,
            }
        },
    };

    if (cond) {
        own maybe_t = Ticket { id: 9 };
        maybe_throw(fail);
        let _ = maybe_t.id;
    }
    maybe_throw(fail)
}

function test_non_escaping_once_post_call_drop(do_call: bool) -> void throws never {
    own t = Ticket { id: 10 };
    own f: once () -> void throws never = () -> |own t| { let _ = t.id; };
    run_once(f, do_call);
}
"#;
    let file = db.add_file(app, "main.baml", src);
    for &f in file_functions(&db, file) {
        let res =
            crate::check_body_borrows(&db, baml_compiler2_hir::body::BodyOwnerId::Function(f));
        assert!(
            res.diagnostics.is_empty(),
            "borrowck failed for `{}`: {:?}",
            function_data(&db, f).name,
            res.diagnostics
        );
    }

    for opt in [OptLevel::Zero, OptLevel::One] {
        let unit = lower_package(&db, app, opt)
            .as_ref()
            .expect("Phase A3 MIR lowering and verification must succeed");
        let find_body = |name: &str| {
            let f = unit
                .funcs
                .locals()
                .iter()
                .find(|f| matches!(&f.key, FuncKey::Free(wn) if wn.name().as_str() == name))
                .unwrap_or_else(|| panic!("missing function `{name}`"));
            let bcu_mir::MirFunctionKind::Bytecode(body) = &f.body.kind else {
                panic!("{name} should be bytecode");
            };
            body
        };

        let ow_body = find_body("test_overwrites_and_map_set");
        let has_raw_map_store = ow_body.blocks.iter().any(|bb| {
            bb.statements.iter().any(|stmt| {
                matches!(
                    stmt.kind,
                    bcu_mir::StatementKind::Assign {
                        destination: bcu_mir::Place::Index {
                            kind: bcu_mir::IndexKind::Map,
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            !has_raw_map_store,
            "test_overwrites_and_map_set must NEVER emit raw Place::Index(Map) store (opt={opt:?})"
        );
        let has_pending_drops_check = ow_body.blocks.iter().any(|bb| {
            bb.statements.iter().any(|stmt| {
                matches!(
                    stmt.kind,
                    bcu_mir::StatementKind::Assign {
                        value: bcu_mir::Rvalue::Heap {
                            op: bcu_mir::InlineHeapOp::InPlaceMut(
                                bcu_mir::InPlaceMutHeapOp::HasPendingDrops
                            ),
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            has_pending_drops_check,
            "test_overwrites_and_map_set must emit HasPendingDrops drain checks (opt={opt:?})"
        );

        let once_body = find_body("test_non_escaping_once_post_call_drop");
        let has_closure_drop_thunk = once_body.blocks.iter().any(|bb| {
            bb.statements.iter().any(|stmt| {
                matches!(
                    stmt.kind,
                    bcu_mir::StatementKind::Assign {
                        value: bcu_mir::Rvalue::Heap {
                            op: bcu_mir::InlineHeapOp::InPlaceMut(
                                bcu_mir::InPlaceMutHeapOp::ClosureTakeDropThunk
                            ),
                            ..
                        },
                        ..
                    }
                )
            })
        });
        assert!(
            has_closure_drop_thunk,
            "test_non_escaping_once_post_call_drop must emit post-call guarded closure drop thunk (opt={opt:?})"
        );
    }
}
