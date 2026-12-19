mod analysis;
mod emit;
mod items;
mod linked_emit;
mod package;
mod pull_semantics;
mod refs;
mod stack_carry;
#[cfg(any(debug_assertions, test))]
mod verifier;

use std::collections::{HashMap, HashSet};

pub use analysis::OptLevel;
use baml_base::Span;
use baml_compiler2_hir::package::world_files;
use baml_compiler2_mir::{
    BcuLookup, BuiltinKind, InlineCallee, MirFunctionBody, MirFunctionKind, Operand, Rvalue,
    StatementKind,
    memory::{self, CellId},
};
use bex_vm_types::{
    Bytecode, Function, FunctionKind, FunctionMeta, FunctionOrigin, Object, ObjectPool,
};
pub(crate) use emit::compile_mir_function;
pub use linked_emit::emit_linked_program;
pub use package::emit_package;
pub use refs::{
    extern_function_coords, function_identity, function_path, impl_body_path, item_path,
};

pub(crate) type ClassFieldSnapshot<'db> = HashMap<
    baml_compiler2_hir_ty::extern_loc::ClassRef<'db>,
    Vec<(String, baml_type::RuntimeTy<baml_type::DeclName>)>,
>;

pub(crate) struct MirCodegenContext<'db, 'ctx, 'obj, 'w> {
    pub lookup: &'ctx dyn BcuLookup<'db>,
    pub refs: &'obj mut refs::PackageRefs<'w, 'db>,
    pub class_fields: &'ctx ClassFieldSnapshot<'db>,
    pub objects: &'obj mut ObjectPool,
    pub objects_base: usize,
    pub lambda_object_indices: &'ctx [usize],
    pub lambda_names: &'ctx [String],
    pub spawn_capture_indices: &'ctx HashSet<usize>,
    pub type_param_names: &'ctx [String],
}

#[salsa::db]
pub trait Db: baml_compiler2_mir::Db {
    fn parallel_db_handle(&self) -> Option<Box<dyn Db + Send>> {
        None
    }
}

#[derive(Debug)]
pub enum LoweringError {
    Internal(String),
    ReuseUnsupported(String),
    RustNeedsNative(Option<String>),
}

impl std::fmt::Display for LoweringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(msg) => write!(f, "internal lowering error: {msg}"),
            Self::ReuseUnsupported(msg) => {
                write!(f, "per-file bytecode reuse unsupported: {msg}")
            }
            Self::RustNeedsNative(package) => {
                match package {
                    Some(name) => write!(f, "`{name}`")?,
                    None => write!(f, "this package")?,
                }
                write!(
                    f,
                    " has Rust functions, which only run in compiled programs. Add `--native` \
                     to the command"
                )
            }
        }
    }
}

impl std::error::Error for LoweringError {}

pub use bex_vm_types::Program as ProgramAlias;

pub fn project_source_content_hash(db: &dyn crate::Db, root: baml_base::SourceRoot) -> [u8; 32] {
    let files = world_files(db, root)
        .iter()
        .map(|&file| (file, file.source_root(db)))
        .filter(|(_, package)| package.kind(db) != baml_base::SourceRootKind::Stdlib)
        .map(|(file, package)| {
            let package = baml_compiler2_hir::package::edge_spelling(db, root, package);
            (
                content_hash_path(&package, file.path(db)),
                file.text(db).as_bytes(),
            )
        });
    bex_vm_types::identity::program_content_hash(files)
}

fn content_hash_path(package: &baml_type::wire::EdgePath, path: &baml_base::SourcePath) -> Vec<u8> {
    let length = |of: usize| u64::try_from(of).unwrap_or(u64::MAX).to_be_bytes();
    let mut out = length(package.0.len()).to_vec();
    for edge in &package.0 {
        out.extend(length(edge.len()));
        out.extend(edge.as_bytes());
    }
    out.extend(path.as_str().as_bytes());
    out
}

#[cfg(test)]
mod content_hash_tests {
    use baml_base::{Name, SourcePath};
    use baml_type::wire::EdgePath;

    use super::content_hash_path;

    #[test]
    fn a_separator_in_a_name_does_not_merge_two_files() {
        let at = |edges: &[&str], path: &str| {
            let edges = edges.iter().map(Name::new).collect();
            content_hash_path(&EdgePath(edges), &SourcePath::new(path).unwrap())
        };
        assert_ne!(at(&["a:bb"], "c.baml"), at(&["a"], "bb:c.baml"));
        assert_ne!(at(&["a.b"], "c.baml"), at(&["a", "b"], "c.baml"));
        assert_ne!(at(&["root"], "c.baml"), at(&[], "c.baml"));
    }
}

fn apply_signature_metadata<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    f: &mut Function,
    sig: &baml_compiler2_mir::RuntimeSignature,
    anchor: &mut refs::PackageRefs<'_, 'db>,
) {
    f.param_names.clone_from(&sig.param_names);
    f.param_types = sig
        .param_types
        .iter()
        .map(|ty| anchor.anchor_mir_template(lookup, ty))
        .collect();
    f.param_has_default.clone_from(&sig.param_has_default);
    f.return_type = anchor.anchor_mir_template(lookup, &sig.return_type);
    f.throws_type = anchor.anchor_mir_template(lookup, &sig.throws_type);
    f.docstring.clone_from(&sig.docstring);
    f.display_type_params.clone_from(&sig.display_type_params);
    f.type_param_names.clone_from(&sig.type_param_names);
    f.generic_param_bounds = sig
        .generic_param_bounds
        .iter()
        .map(|bounds| {
            bounds
                .iter()
                .map(|bound| bex_vm_types::types::InterfaceBound {
                    interface: anchor.head_id(lookup, bound.interface),
                    args: bound
                        .args
                        .iter()
                        .map(|ty| anchor.anchor_mir_template(lookup, ty))
                        .collect(),
                    assoc: bound
                        .assoc
                        .iter()
                        .map(|(name, ty)| (name.clone(), anchor.anchor_mir_template(lookup, ty)))
                        .collect(),
                })
                .collect()
        })
        .collect();
    f.display_param_types.clone_from(&sig.display_param_types);
    f.display_return_type.clone_from(&sig.display_return_type);
}

#[allow(clippy::cast_possible_truncation)]
fn build_line_starts(text: &str) -> Vec<u32> {
    let mut starts = vec![0u32];
    for (i, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push((i + 1) as u32);
        }
    }
    starts
}

#[derive(Clone, Default)]
struct LambdaCaptureInfo {
    spawn_capture_indices: HashSet<usize>,
}

fn collect_lambda_capture_infos(
    body: &MirFunctionBody,
    lambda_count: usize,
    parent_spawn_capture_indices: &HashSet<usize>,
) -> Vec<LambdaCaptureInfo> {
    let mut infos = vec![LambdaCaptureInfo::default(); lambda_count];
    let shared_cells = memory::spawn_shared_cells(body);

    for block in &body.blocks {
        for statement in &block.statements {
            let StatementKind::Assign { value, .. } = &statement.kind else {
                continue;
            };
            let Rvalue::MakeClosure {
                lambda_idx,
                captures,
                ..
            } = value
            else {
                continue;
            };
            let Some(info) = infos.get_mut(*lambda_idx) else {
                continue;
            };

            for (capture_idx, capture) in captures.iter().enumerate() {
                let (Operand::Copy(place) | Operand::Move(place)) = capture else {
                    continue;
                };
                let cell = CellId::try_from(place.clone())
                    .unwrap_or_else(|_| unreachable!("a capture operand is a cell pointer"));
                let shared = shared_cells.contains(&cell)
                    || matches!(cell, CellId::Capture(idx) if parent_spawn_capture_indices.contains(&idx));
                if shared {
                    info.spawn_capture_indices.insert(capture_idx);
                }
            }
        }
    }

    infos
}

pub fn package_lowering_error(
    db: &dyn baml_compiler2_mir::Db,
    root: baml_base::SourceRoot,
    error: &baml_compiler2_mir::MirInternalError,
) -> LoweringError {
    let at = error
        .span
        .and_then(|span| {
            let file = root
                .files(db)
                .iter()
                .copied()
                .find(|f| f.file_id(db) == span.file_id)?;
            let path = baml_compiler2_hir::file_package::artifact_source_path(db, file);
            let line_starts = build_line_starts(file.text(db));
            let line = line_starts.partition_point(|&start| start <= u32::from(span.range.start()));
            Some(format!("{path}:{line}"))
        })
        .unwrap_or_else(|| baml_compiler2_hir::package::package_label(db, root));
    LoweringError::Internal(format!("lowering package ({at}): {error}"))
}

#[derive(Default)]
struct GenericFunctionInterner {
    entries: HashMap<(usize, Box<[bex_vm_types::RealizedTy]>), usize>,
}

impl GenericFunctionInterner {
    fn get_or_insert(&mut self, gf: &bex_vm_types::GenericFunction, idx: usize) -> Option<usize> {
        match self
            .entries
            .entry((gf.function.raw(), gf.type_args.clone()))
        {
            std::collections::hash_map::Entry::Occupied(entry) => Some(*entry.get()),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(idx);
                None
            }
        }
    }
}

pub(crate) fn builtin_emit_function(
    kind: BuiltinKind,
    identity: bex_vm_types::types::FunctionIdentity,
    native_path: &str,
    arity: usize,
) -> Option<Function> {
    let kind = match kind {
        BuiltinKind::Intrinsic | BuiltinKind::Spawn => return None,
        BuiltinKind::Io => {
            let sys_op = bex_vm_types::sys_op_for_path(native_path)
                .unwrap_or_else(|| panic!("unknown sys_op path: {native_path}"));
            FunctionKind::SysOp(sys_op)
        }
        BuiltinKind::Vm => FunctionKind::NativeUnresolved,
    };
    let native_key = matches!(kind, FunctionKind::NativeUnresolved).then(|| native_path.into());
    Some(Function {
        identity,
        source_file: String::new(),
        docstring: None,
        arity,
        real_local_count: 0,
        bytecode: Bytecode::default(),
        kind,
        telemetry_function_id: None,
        telemetry_registration: bex_vm_types::FunctionRegistration::default(),
        telemetry_policy_id: bex_vm_types::TelemetryPolicyId::none(),
        hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
        local_names: Vec::new(),
        debug_locals: Vec::new(),
        span: Span::fake(),
        return_type: bex_vm_types::TyTemplate::Null,
        param_names: Vec::new(),
        param_types: Vec::new(),
        param_has_default: Vec::new(),
        display_type_params: Vec::new(),
        type_param_names: Vec::new(),
        generic_param_bounds: Vec::new(),
        display_param_types: Vec::new(),
        display_return_type: "null".to_string(),
        throws_type: bex_vm_types::TyTemplate::Never,
        origin: FunctionOrigin::Builtin,
        native_key,
        body_meta: None,
        trace_passthrough: false,
        owner: bex_vm_types::HeapPtr::null(),
    })
}

pub(crate) fn is_heap_op_wrapper(mir: &baml_compiler2_mir::MirFunction) -> bool {
    let baml_compiler2_mir::MirFunctionKind::Bytecode(body) = &mir.kind else {
        return false;
    };
    let mut has_heap_op = false;
    for block in &body.blocks {
        for stmt in &block.statements {
            if matches!(
                stmt.kind,
                baml_compiler2_mir::StatementKind::Assign {
                    value: baml_compiler2_mir::Rvalue::Heap { .. },
                    ..
                }
            ) {
                has_heap_op = true;
            }
        }
        if matches!(
            &block.terminator,
            Some(
                baml_compiler2_mir::Terminator::HeapCall { .. }
                    | baml_compiler2_mir::Terminator::Call { .. }
                    | baml_compiler2_mir::Terminator::CallValue { .. }
                    | baml_compiler2_mir::Terminator::VirtualCall { .. }
            )
        ) {
            return false;
        }
    }
    has_heap_op
}

fn attach_function_metadata<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    mir: &baml_compiler2_mir::MirFunction,
    is_stdlib: bool,
    anchor: &mut refs::PackageRefs<'_, 'db>,
    compiled_fn: &mut Function,
) {
    if let Some(sig) = &mir.signature {
        apply_signature_metadata(lookup, compiled_fn, sig, anchor);
    }
    compiled_fn.trace_passthrough = mir.trace_passthrough || (is_stdlib && is_heap_op_wrapper(mir));
    compiled_fn.origin = match mir.origin {
        baml_compiler2_mir::FunctionOrigin::UserDefined => FunctionOrigin::UserDefined,
        baml_compiler2_mir::FunctionOrigin::Companion => FunctionOrigin::Companion,
        baml_compiler2_mir::FunctionOrigin::Internal => FunctionOrigin::Internal,
        baml_compiler2_mir::FunctionOrigin::Builtin => FunctionOrigin::Builtin,
        baml_compiler2_mir::FunctionOrigin::AutoDerive => FunctionOrigin::AutoDerive,
    };
    compiled_fn.body_meta = mir.body_meta.map(|meta| match meta {
        baml_compiler2_mir::FunctionMeta::Llm => FunctionMeta::Llm,
        baml_compiler2_mir::FunctionMeta::ModelInvoke => FunctionMeta::ModelInvoke,
    });
}

#[allow(clippy::too_many_arguments)]
fn compile_lambdas<'db>(
    lookup: &dyn BcuLookup<'db>,
    parent_callee: &InlineCallee,
    lambdas: &[baml_compiler2_mir::MirFunction],
    parent_body: Option<&MirFunctionBody>,
    parent_spawn_capture_indices: &HashSet<usize>,
    line_starts: &[u32],
    source_file: &str,
    refs: &mut refs::PackageRefs<'_, 'db>,
    class_fields: &ClassFieldSnapshot<'db>,
    objects: &mut ObjectPool,
    objects_base: usize,
    opt: OptLevel,
) -> Vec<(usize, String)> {
    let capture_infos = parent_body.map_or_else(
        || vec![LambdaCaptureInfo::default(); lambdas.len()],
        |body| collect_lambda_capture_infos(body, lambdas.len(), parent_spawn_capture_indices),
    );
    let mut result = Vec::with_capacity(lambdas.len());
    for (lambda_idx, lambda) in lambdas.iter().enumerate() {
        let capture_info = capture_infos.get(lambda_idx).cloned().unwrap_or_default();
        let (kind, ordinal) = lambda
            .synthetic
            .expect("lambda MirFunction carries synthetic identity metadata");
        let lambda_callee = InlineCallee::synthetic(parent_callee.clone(), kind, ordinal);
        let identity = refs::function_identity(lookup, &lambda_callee);
        let lambda_name = identity.render(None);
        let obj_idx = match &lambda.kind {
            MirFunctionKind::Bytecode(body) => {
                let nested_info = compile_lambdas(
                    lookup,
                    &lambda_callee,
                    &lambda.lambdas,
                    Some(body),
                    &capture_info.spawn_capture_indices,
                    line_starts,
                    source_file,
                    &mut *refs,
                    class_fields,
                    objects,
                    objects_base,
                    opt,
                );
                let nested_obj_indices: Vec<usize> =
                    nested_info.iter().map(|(idx, _)| *idx).collect();
                let nested_names: Vec<String> =
                    nested_info.iter().map(|(_, name)| name.clone()).collect();
                let lambda_type_params: &[String] = lambda
                    .signature
                    .as_ref()
                    .map_or(&[], |sig| sig.type_param_names.as_slice());
                let ctx = MirCodegenContext {
                    lookup,
                    refs: &mut *refs,
                    class_fields,
                    objects,
                    objects_base,
                    lambda_object_indices: &nested_obj_indices,
                    lambda_names: &nested_names,
                    spawn_capture_indices: &capture_info.spawn_capture_indices,
                    type_param_names: lambda_type_params,
                };
                let mut f = compile_mir_function(
                    body,
                    &lambda.inline_scopes,
                    lambda.arity,
                    identity,
                    lambda.span,
                    line_starts,
                    ctx,
                    opt,
                );
                f.source_file = source_file.to_string();
                if let Some(sig) = &lambda.signature {
                    apply_signature_metadata(lookup, &mut f, sig, &mut *refs);
                }
                let idx = objects_base + objects.len();
                objects.push(Object::Function(Box::new(f)));
                idx
            }
            MirFunctionKind::Builtin { .. } => {
                continue;
            }
        };
        result.push((obj_idx, lambda_name));
    }
    result
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{HashMap, HashSet},
        sync::atomic::{AtomicU32, Ordering},
    };

    use baml_base::{FileId, SourceFile, SourcePath, SourceRoot, SourceRootKind, SourceRootTable};
    use baml_compiler2_ast::parse_string_attr_value;
    use baml_compiler2_hir::file_package::file_package;
    use baml_compiler2_mir::RuntimeLowering;
    use salsa::Setter;

    use super::*;

    #[salsa::db]
    pub(crate) struct TestDb {
        storage: salsa::Storage<TestDb>,
        next_file_id: AtomicU32,
        roots: Option<SourceRootTable>,
        workspace: Option<SourceRoot>,
    }

    impl Default for TestDb {
        fn default() -> Self {
            let mut db = Self {
                storage: salsa::Storage::default(),
                next_file_id: AtomicU32::new(0),
                roots: None,
                workspace: None,
            };
            let workspace = SourceRoot::new(
                &db,
                SourceRootKind::Workspace,
                None,
                Vec::new(),
                None,
                Vec::new(),
            );
            db.roots = Some(SourceRootTable::new(&db, vec![workspace]));
            db.workspace = Some(workspace);
            db
        }
    }

    impl Clone for TestDb {
        fn clone(&self) -> Self {
            Self {
                storage: self.storage.clone(),
                next_file_id: AtomicU32::new(self.next_file_id.load(Ordering::SeqCst)),
                roots: self.roots,
                workspace: self.workspace,
            }
        }
    }

    impl TestDb {
        pub(crate) fn workspace(&self) -> SourceRoot {
            self.workspace
                .expect("workspace root present from construction")
        }

        pub(crate) fn add_file(&mut self, path: &str, content: &str) -> SourceFile {
            let path = SourcePath::new(path).expect("a path within the package");
            let file_id = FileId::new(self.next_file_id.fetch_add(1, Ordering::SeqCst));
            let root = self
                .workspace
                .expect("workspace root present from construction");
            let file = SourceFile::new(self, content.to_string(), path, file_id, root);
            let mut files = root.files(self).clone();
            files.push(file);
            root.set_files(self).to(files);
            file
        }
    }

    #[salsa::db]
    impl salsa::Database for TestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for TestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("root table present from construction")
        }
    }

    #[salsa::db]
    impl baml_compiler2_mir::Db for TestDb {}

    #[salsa::db]
    impl Db for TestDb {}

    #[test]
    fn parse_regular_string() {
        assert_eq!(
            parse_string_attr_value(r#""hello world""#),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn parse_regular_string_with_escapes() {
        assert_eq!(
            parse_string_attr_value(r#""line\nbreak""#),
            Some("line\nbreak".to_string())
        );
        assert_eq!(
            parse_string_attr_value(r#""tab\tstop""#),
            Some("tab\tstop".to_string())
        );
        assert_eq!(
            parse_string_attr_value(r#""a\\b""#),
            Some(r"a\b".to_string())
        );
        assert_eq!(
            parse_string_attr_value(r#""a\"b""#),
            Some(r#"a"b"#.to_string())
        );
    }

    #[test]
    fn parse_single_quoted_string() {
        assert_eq!(
            parse_string_attr_value("'hello world'"),
            Some("hello world".to_string())
        );
    }

    #[test]
    fn parse_empty_regular_string() {
        assert_eq!(parse_string_attr_value(r#""""#), Some(String::new()));
    }

    #[test]
    fn removed_hash_string_returns_none() {
        assert_eq!(parse_string_attr_value("#\"raw text\"#"), None);
        assert_eq!(parse_string_attr_value("##\"raw text\"##"), None);
        assert_eq!(parse_string_attr_value("#\"\"#"), None);
    }

    #[test]
    fn parse_non_string_returns_none() {
        assert_eq!(parse_string_attr_value("vm"), None);
        assert_eq!(parse_string_attr_value("42"), None);
        assert_eq!(parse_string_attr_value("true"), None);
    }

    #[test]
    fn parse_malformed_returns_none() {
        assert_eq!(parse_string_attr_value("\"unclosed"), None);
    }

    #[test]
    fn function_metadata_reports_defaulted_params() {
        let mut db = TestDb::default();
        let file = db.add_file(
            "test.baml",
            "function f(required: int, with_default: int = 1, also_required: int) -> int { 1 }",
        );

        let func_loc = baml_compiler2_hir::item_data::file_functions(&db, file)
            .iter()
            .copied()
            .find(|&loc| {
                baml_compiler2_hir::item_data::function_data(&db, loc)
                    .name
                    .as_str()
                    == "f"
            })
            .expect("test file declares `f`");
        let root = file_package(&db, file).root;
        let module = baml_compiler2_mir::lower_package(&db, root, OptLevel::Zero)
            .as_ref()
            .expect("package lowers cleanly");
        let func_id =
            baml_compiler2_mir::func_id_for_function(&db, root, func_loc).expect("`f` has a slot");
        let metadata = module
            .funcs
            .get_local(func_id)
            .expect("`f` is a local function")
            .body
            .signature
            .as_ref()
            .expect("declared function carries a signature");

        assert_eq!(metadata.param_has_default, vec![false, true, false]);
    }

    fn interface_def_for(source: &str, name: &str) -> bex_vm_types::types::InterfaceDef {
        let mut db = TestDb::default();
        let file = db.add_file("test.baml", source);

        let iface_loc = baml_compiler2_hir::item_data::file_interfaces(&db, file)
            .iter()
            .copied()
            .find(|&loc| {
                baml_compiler2_hir::item_data::interface_data(&db, loc)
                    .name
                    .as_str()
                    == name
            })
            .expect("test file declares the interface");
        let aliases = baml_compiler2_mir::ResolvedAliases {
            aliases: HashMap::new(),
            generic_aliases: HashMap::new(),
            recursive: HashSet::new(),
        };
        let cache = RuntimeLowering {
            aliases: &aliases,
            db: &db,
        };
        let root = file_package(&db, file).root;
        let mut refs = refs::PackageRefs::new(&db, root, refs::Own::Tail);
        items::build_interface_def(
            &db,
            iface_loc,
            &baml_type::DeclName::in_root(root, Vec::new(), baml_base::Name::new(name)),
            refs::unit_tag(0),
            &cache,
            &mut refs,
        )
    }

    #[test]
    fn interface_def_keeps_self_projections() {
        let def = interface_def_for(
            concat!(
                "interface Src {\n",
                "  type Item\n",
                "  function next(self) -> Self.Item throws never\n",
                "}\n",
            ),
            "Src",
        );
        let next = def
            .methods
            .iter()
            .find(|m| m.name.as_str() == "next")
            .expect("`next` is declared");
        assert!(
            matches!(
                next.returns,
                bex_vm_types::RuntimeTy::AssociatedTypeProjection { .. }
            ),
            "expected a projection return, got {:?}",
            next.returns
        );
    }

    #[test]
    fn interface_def_keeps_every_parameter_position() {
        let def = interface_def_for(
            concat!(
                "interface Sink<T> {\n",
                "  type Item\n",
                "  function put(self, first: Self.Item, second: T, third: int) -> int throws never\n",
                "}\n",
            ),
            "Sink",
        );
        let put = def
            .methods
            .iter()
            .find(|m| m.name.as_str() == "put")
            .expect("`put` is declared");
        assert_eq!(
            put.args.len(),
            3,
            "the `self` receiver drops, the other three stay: {:?}",
            put.args
        );
        assert!(matches!(put.args[2], bex_vm_types::RuntimeTy::Int));
    }

    #[test]
    fn interface_def_keeps_self_projecting_requires() {
        let def = interface_def_for(
            concat!(
                "interface Base {\n",
                "  type Item\n",
                "  function b(self) -> int throws never\n",
                "}\n",
                "interface Derived requires Base<Item = Self.Item> {\n",
                "  type Item\n",
                "  function d(self) -> int throws never\n",
                "}\n",
            ),
            "Derived",
        );
        assert_eq!(
            def.requires.len(),
            1,
            "the `requires` clause must survive lowering: {:?}",
            def.requires
        );
    }
}
