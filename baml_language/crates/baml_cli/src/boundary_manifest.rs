//! The boundary manifest of `baml pack --native --shared`: what the library
//! exports, and facts about the exported functions that the run-time export
//! table does not carry, computed from the linked MIR (see
//! `bex2_boundary/src/manifest.rs` for the format). The linker side is
//! `native_shared.rs`.
//!
//! What is exported:
//! - the root package's free functions and the methods of its classes;
//! - functions and methods of other packages, the standard library included
//!   (`baml.spawn.CancelToken.new`), under their qualified names, as
//!   `BAML_BOUNDARY_EXPORT_PACKAGES` selects: unset, the fixed list
//!   [`DEFAULT_OTHER_PACKAGES`] (`baml.spawn.CancelToken`); `none`; `all`
//!   (every public function of every linked package: about 620 more
//!   functions, a library 7.7 times larger and a `describe` 15 times
//!   larger), or a comma-separated list of qualified-name prefixes
//!   (`baml.spawn,baml.time`).
//!
//! Left out, with the reason recorded (`not_exported` in `describe`):
//! `rust function` declarations, for which the compiler makes no call entry
//! (trampoline).

use std::collections::{HashMap, HashSet, VecDeque};

use baml_bcu::{
    FuncId, FuncKey, GlobalId, LocalTypeDecl, TypeDefId,
    mir::{
        BasicBlock, BlockId, BlockUse, Constant, FuncUse, FunctionOrigin, GlobalUse, Local,
        LocalUse, MirFunctionKind, MirVisitor, MirVisitorMut, Operand, Place, RealizedTy,
        RuntimeInterfaceBound, RuntimeTy, Rvalue, StatementKind, Terminator, TyTemplate,
    },
};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use serde_json::{Value as Json, json};

const EXPORT_PACKAGES_ENV: &str = "BAML_BOUNDARY_EXPORT_PACKAGES";
const PLAN_OUT_ENV: &str = "BAML_BOUNDARY_PLAN_OUT";

/// Functions of other packages every library exports unless
/// `BAML_BOUNDARY_EXPORT_PACKAGES` says otherwise: what the SDKs' own
/// surface needs whatever the program is. `baml.spawn.CancelToken` (`new`,
/// `any`, `cancel`, `is_cancelled`): a cancel token passed as a call option
/// is made and fired through these.
pub(crate) const DEFAULT_OTHER_PACKAGES: &[&str] = &["baml.spawn.CancelToken"];

enum OtherPackages {
    None,
    All,
    Prefixes(Vec<String>),
}

impl OtherPackages {
    fn from_opt_or_env(explicit: Option<&str>) -> Self {
        let owned;
        let raw = match explicit {
            Some(s) => s,
            None => {
                owned = baml_env::os_var(EXPORT_PACKAGES_ENV)
                    .and_then(|v| v.into_string().ok())
                    .unwrap_or_default();
                owned.as_str()
            }
        };
        match raw.trim() {
            "" => Self::Prefixes(
                DEFAULT_OTHER_PACKAGES
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            ),
            "none" => Self::None,
            "all" => Self::All,
            list => Self::Prefixes(
                list.split(',')
                    .map(|p| p.trim().trim_end_matches('.').to_string())
                    .filter(|p| !p.is_empty())
                    .collect(),
            ),
        }
    }

    fn takes(&self, qualified: &str) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Prefixes(ps) => ps.iter().any(|p| {
                qualified == p
                    || qualified
                        .strip_prefix(p.as_str())
                        .is_some_and(|rest| rest.starts_with('.'))
            }),
        }
    }
}

pub(crate) struct ExportPlan {
    pub funcs: Vec<(FuncId, String)>,
    pub types: Vec<TypeDefId>,
    names: Vec<String>,
    method_of: Vec<Option<String>>,
    impls: Vec<Option<ImplExport>>,
    not_exported: Vec<(String, String)>,
    others_left_out: HashMap<&'static str, usize>,
    root_package: String,
    coverage: Json,
}

/// An export that is a method of an `implements` block on a class: the
/// rule (an index into `linked.impl_rules`), the method's name, and whether
/// the body is the interface's default (one body per interface, compiled
/// against the frame `[Self, interface arguments.., own type parameters..]`;
/// the library binds that frame per implementor).
#[derive(Clone)]
struct ImplExport {
    rule: usize,
    method: String,
    default: bool,
}

type Candidate = (
    u8,
    FuncId,
    String,
    String,
    Option<String>,
    Option<ImplExport>,
);

const WHY_RUST: &str =
    "a `rust function`: the native compiler makes no call entry (trampoline) for it";

fn local_path(ns: &[baml_db::Name], name: &str) -> String {
    if ns.is_empty() {
        name.to_string()
    } else {
        let ns: Vec<&str> = ns.iter().map(baml_db::Name::as_str).collect();
        format!("{}.{name}", ns.join("."))
    }
}

fn type_path(linked: &LinkedMirProgram, tid: TypeDefId) -> String {
    let (pkg, td) = linked.type_def(tid);
    let local = local_path(&td.namespace, td.name.as_str());
    if *pkg == linked.root_package {
        local
    } else {
        format!("{}.{local}", linked.package(*pkg).display_name)
    }
}

/// The class of an `implements` rule whose implementor is a class with its
/// own type parameters in order (`C<T0, T1..>`): the methods of such a
/// block take the class's type parameters, like its own methods.
fn impl_class(rule: &baml_bcu::mir::ImplRule) -> Option<TypeDefId> {
    match &rule.for_ty_pattern {
        TyTemplate::Class(tid, args)
            if args.len() == rule.generic_arity
                && args
                    .iter()
                    .enumerate()
                    .all(|(i, a)| matches!(a, TyTemplate::TypeArgRef(j) if *j as usize == i)) =>
        {
            Some(*tid)
        }
        _ => None,
    }
}

fn impl_param_names(linked: &LinkedMirProgram, rule: &baml_bcu::mir::ImplRule) -> Vec<String> {
    let written = rule.methods.first().and_then(|(_, f)| {
        let sig = linked.func(*f).1.body.signature.as_ref()?;
        (sig.type_param_names.len() >= rule.generic_arity).then(|| {
            sig.type_param_names[..rule.generic_arity]
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
        })
    });
    written.unwrap_or_else(|| (0..rule.generic_arity).map(|i| format!("T{i}")).collect())
}

fn type_text(linked: &LinkedMirProgram, t: &TyTemplate, names: &[String]) -> String {
    let all = |ts: &[TyTemplate], sep: &str| {
        ts.iter()
            .map(|t| type_text(linked, t, names))
            .collect::<Vec<_>>()
            .join(sep)
    };
    let named = |id: TypeDefId, args: &[TyTemplate]| {
        let path = type_path(linked, id);
        if args.is_empty() {
            path
        } else {
            format!("{path}<{}>", all(args, ", "))
        }
    };
    match t {
        TyTemplate::Null => "null".to_string(),
        TyTemplate::Bool => "bool".to_string(),
        TyTemplate::Int => "int".to_string(),
        TyTemplate::Float => "float".to_string(),
        TyTemplate::String => "string".to_string(),
        TyTemplate::Uint8Array => "uint8array".to_string(),
        TyTemplate::Bigint => "bigint".to_string(),
        TyTemplate::Unknown => "unknown".to_string(),
        TyTemplate::Never => "never".to_string(),
        TyTemplate::Type => "type".to_string(),
        TyTemplate::TypeArgRef(i) => names
            .get(*i as usize)
            .cloned()
            .unwrap_or_else(|| format!("T{i}")),
        TyTemplate::Class(id, args) => named(*id, args),
        TyTemplate::Interface(id, args, _) => named(*id, args),
        TyTemplate::Enum(id) | TyTemplate::TypeAlias(id) => type_path(linked, *id),
        TyTemplate::List(i) => format!("{}[]", type_text(linked, i, names)),
        TyTemplate::Map { key, value } => format!(
            "map<{}, {}>",
            type_text(linked, key, names),
            type_text(linked, value, names)
        ),
        TyTemplate::Union(ts) => all(ts, " | "),
        TyTemplate::Tuple(ts) => format!("({})", all(ts, ", ")),
        _ => "_".to_string(),
    }
}

#[allow(clippy::type_complexity)]
fn impl_names(
    linked: &LinkedMirProgram,
    rule_index: usize,
    method: &str,
) -> Result<(String, String, Option<String>), (String, String)> {
    let (_, rule) = &linked.impl_rules[rule_index];
    let names = impl_param_names(linked, rule);
    let iface = type_text(
        linked,
        &TyTemplate::Interface(
            rule.interface,
            rule.interface_args.clone().into(),
            Default::default(),
        ),
        &names,
    );
    let implementor = type_text(linked, &rule.for_ty_pattern, &names);
    let name = format!("<{implementor} as {iface}>.{method}");
    match impl_class(rule) {
        Some(class) => Ok((name.clone(), name, Some(type_path(linked, class)))),
        None => Err((
            name,
            format!(
                "an implementation for `{implementor}`: only a class with its own type \
                 parameters in order (`C<T>`) has a host class to carry the method"
            ),
        )),
    }
}

fn is_private(s: &str) -> bool {
    s.split('.').any(|seg| seg.starts_with('_'))
}

fn names_of(linked: &LinkedMirProgram, fid: FuncId) -> Option<(String, String, Option<String>)> {
    let (pkg, lf) = linked.func(fid);
    let root = *pkg == linked.root_package;
    let pkg_name = linked.package(*pkg).display_name.as_str();
    match &lf.key {
        FuncKey::Free(wire) => {
            let local = local_path(wire.namespace(), wire.name().as_str());
            if root {
                Some((local.clone(), local, None))
            } else {
                let q = format!("{pkg_name}.{local}");
                Some((q.clone(), q, None))
            }
        }
        FuncKey::Method { class, name } => {
            // `Class.method` with the class's qualified name in `describe`
            // (`ns.Class.method` for a class in a namespace), so methods of
            // two classes of one name in two namespaces stay distinct.
            let class_q = type_path(linked, *class);
            let q = format!("{class_q}.{name}");
            Some((q.clone(), q, Some(class_q)))
        }
        _ => None,
    }
}

/// Returns true if `tid` is a `rust class` or a class whose fields transitively
/// hold a `rust class` (such as `baml.http.Response` holding `ResponseBody`, or
/// `baml.csv.Reader` holding `baml.fs.File`).
fn class_holds_rust_handle(
    linked: &LinkedMirProgram,
    tid: TypeDefId,
    seen: &mut HashSet<TypeDefId>,
) -> bool {
    if !seen.insert(tid) {
        return false;
    }
    let LocalTypeDecl::Class(c) = &linked.type_def(tid).1.decl else {
        return false;
    };
    if c.rust.is_some() {
        return true;
    }
    fn template_holds_rust_handle(
        linked: &LinkedMirProgram,
        t: &TyTemplate,
        seen: &mut HashSet<TypeDefId>,
    ) -> bool {
        match t {
            TyTemplate::Class(id, args) => {
                class_holds_rust_handle(linked, *id, seen)
                    || args
                        .iter()
                        .any(|a| template_holds_rust_handle(linked, a, seen))
            }
            TyTemplate::List(i) => template_holds_rust_handle(linked, i, seen),
            TyTemplate::Map { key, value } => {
                template_holds_rust_handle(linked, key, seen)
                    || template_holds_rust_handle(linked, value, seen)
            }
            TyTemplate::Tuple(ts) | TyTemplate::Union(ts) => ts
                .iter()
                .any(|x| template_holds_rust_handle(linked, x, seen)),
            _ => false,
        }
    }
    c.fields
        .iter()
        .any(|f| template_holds_rust_handle(linked, &f.template, seen))
}

/// Collects every non-root, non-`ai` handle-bearing class (a `rust class` or a
/// class transitively holding one) reachable from exported root-package
/// signatures (and transitively from those classes' own exported methods), so
/// a host that receives e.g. a `baml.net.TcpStream` or `baml.fs.File` from a
/// user function can always call its methods without extra pack flags.
fn reachable_handle_classes(linked: &LinkedMirProgram, root_funcs: &[FuncId]) -> HashSet<String> {
    let root = linked.root_package;
    let mut visited_classes: HashSet<TypeDefId> = HashSet::new();
    let mut handle_classes: HashSet<TypeDefId> = HashSet::new();
    let mut queue: VecDeque<TypeDefId> = VecDeque::new();

    fn visit_template(
        linked: &LinkedMirProgram,
        t: &TyTemplate,
        root: PackageIdx,
        visited_classes: &mut HashSet<TypeDefId>,
        handle_classes: &mut HashSet<TypeDefId>,
        queue: &mut VecDeque<TypeDefId>,
    ) {
        match t {
            TyTemplate::Class(id, args) => {
                for a in args {
                    visit_template(linked, a, root, visited_classes, handle_classes, queue);
                }
                if visited_classes.insert(*id) {
                    let (pkg, td) = linked.type_def(*id);
                    if *pkg != root
                        && !matches!(
                            linked.package(*pkg).kind,
                            PackageKind::Language(baml_db::LangPackage::Ai)
                        )
                        && class_holds_rust_handle(linked, *id, &mut HashSet::new())
                        && handle_classes.insert(*id)
                    {
                        queue.push_back(*id);
                    }
                    if let LocalTypeDecl::Class(c) = &td.decl {
                        for f in &c.fields {
                            visit_template(
                                linked,
                                &f.template,
                                root,
                                visited_classes,
                                handle_classes,
                                queue,
                            );
                        }
                    }
                }
            }
            TyTemplate::List(i) => {
                visit_template(linked, i, root, visited_classes, handle_classes, queue);
            }
            TyTemplate::Map { key, value } => {
                visit_template(linked, key, root, visited_classes, handle_classes, queue);
                visit_template(linked, value, root, visited_classes, handle_classes, queue);
            }
            TyTemplate::Tuple(ts) | TyTemplate::Union(ts) => {
                for x in ts {
                    visit_template(linked, x, root, visited_classes, handle_classes, queue);
                }
            }
            TyTemplate::Function {
                params,
                ret,
                throws,
            } => {
                for p in params {
                    visit_template(linked, &p.ty, root, visited_classes, handle_classes, queue);
                }
                visit_template(linked, ret, root, visited_classes, handle_classes, queue);
                visit_template(linked, throws, root, visited_classes, handle_classes, queue);
            }
            TyTemplate::Future(v, e) => {
                visit_template(linked, v, root, visited_classes, handle_classes, queue);
                visit_template(linked, e, root, visited_classes, handle_classes, queue);
            }
            _ => {}
        }
    }

    let visit_func = |fid: FuncId,
                      visited_classes: &mut HashSet<TypeDefId>,
                      handle_classes: &mut HashSet<TypeDefId>,
                      queue: &mut VecDeque<TypeDefId>| {
        if let Some(sig) = &linked.func(fid).1.body.signature {
            for t in sig
                .param_types
                .iter()
                .chain([&sig.return_type, &sig.throws_type])
            {
                visit_template(linked, t, root, visited_classes, handle_classes, queue);
            }
        }
    };

    for &fid in root_funcs {
        visit_func(fid, &mut visited_classes, &mut handle_classes, &mut queue);
    }
    while let Some(cid) = queue.pop_front() {
        let methods: Vec<FuncId> = match &linked.type_def(cid).1.decl {
            LocalTypeDecl::Class(c) => c.methods.iter().map(|(_, f)| *f).collect(),
            _ => Vec::new(),
        };
        for fid in methods {
            visit_func(fid, &mut visited_classes, &mut handle_classes, &mut queue);
        }
        for (_, rule) in &linked.impl_rules {
            if impl_class(rule) == Some(cid) {
                for (_, fid) in &rule.methods {
                    visit_func(*fid, &mut visited_classes, &mut handle_classes, &mut queue);
                }
                if let LocalTypeDecl::Interface(decl) = &linked.type_def(rule.interface).1.decl {
                    for m in &decl.methods {
                        if let Some(fid) = m.default {
                            visit_func(fid, &mut visited_classes, &mut handle_classes, &mut queue);
                        }
                    }
                }
            }
        }
    }
    handle_classes
        .into_iter()
        .map(|cid| type_path(linked, cid))
        .collect()
}

pub(crate) fn plan_exports_with(
    linked: &LinkedMirProgram,
    export_packages: Option<&str>,
) -> ExportPlan {
    plan_exports_internal(linked, export_packages, None, None)
}

pub(crate) fn plan_exports_for_targets(
    linked: &LinkedMirProgram,
    export_packages: Option<&str>,
    selected_root_funcs: Option<&[FuncId]>,
) -> ExportPlan {
    plan_exports_internal(linked, export_packages, selected_root_funcs, None)
}

pub(crate) fn plan_exports_for_bridge(
    linked: &LinkedMirProgram,
    bridge_plan: &baml_sdkpool::BridgeExportPlan,
) -> ExportPlan {
    plan_exports_internal(linked, None, None, Some(bridge_plan))
}

fn cg_name_of_type_def(linked: &LinkedMirProgram, tid: TypeDefId) -> baml_sdkgen_types::Name {
    let (pkg_idx, td) = linked.type_def(tid);
    let package = if *pkg_idx == linked.root_package {
        baml_sdkgen_types::Package::Local
    } else {
        baml_sdkgen_types::Package::Dep(linked.package(*pkg_idx).display_name.clone())
    };
    baml_sdkgen_types::Name::qualified(package, td.namespace.clone(), td.name.clone())
}

fn ty_template_to_impl_ty(linked: &LinkedMirProgram, t: &TyTemplate) -> baml_sdkgen_types::Ty {
    use baml_sdkgen_types as cg;
    match t {
        TyTemplate::Null => cg::Ty::Null,
        TyTemplate::Bool => cg::Ty::Bool,
        TyTemplate::Int => cg::Ty::Int,
        TyTemplate::Bigint => cg::Ty::Bigint,
        TyTemplate::Float => cg::Ty::Float,
        TyTemplate::String => cg::Ty::String,
        TyTemplate::Uint8Array => cg::Ty::Uint8Array,
        TyTemplate::Unknown => cg::Ty::Unknown,
        TyTemplate::Never => cg::Ty::Never,
        TyTemplate::Type => cg::Ty::Type,
        TyTemplate::Resource => cg::Ty::Resource,
        TyTemplate::PromptAst => cg::Ty::PromptAst,
        TyTemplate::Literal(lit, _) => cg::Ty::Literal(lit.clone(), cg::Freshness::Regular),
        TyTemplate::TypeArgRef(idx) => {
            cg::Ty::TypeVar(cg::ParamTy::new(0, baml_db::Name::new(format!("$T{idx}"))))
        }
        TyTemplate::Class(tid, args) => cg::Ty::Class(
            cg_name_of_type_def(linked, *tid),
            args.iter()
                .map(|a| ty_template_to_impl_ty(linked, a))
                .collect(),
        ),
        TyTemplate::Enum(tid) => cg::Ty::Enum(cg_name_of_type_def(linked, *tid)),
        TyTemplate::EnumVariant(tid, variant) => {
            cg::Ty::EnumVariant(cg_name_of_type_def(linked, *tid), variant.clone())
        }
        TyTemplate::TypeAlias(tid) => cg::Ty::TypeAlias(cg_name_of_type_def(linked, *tid)),
        TyTemplate::Interface(tid, args, assoc) => {
            let mut norm_assoc: Vec<(baml_db::Name, cg::Ty)> = assoc
                .iter()
                .map(|(k, v)| (k.clone(), ty_template_to_impl_ty(linked, v)))
                .collect();
            norm_assoc.sort_by(|a, b| a.0.cmp(&b.0));
            cg::Ty::Interface(
                cg_name_of_type_def(linked, *tid),
                args.iter()
                    .map(|a| ty_template_to_impl_ty(linked, a))
                    .collect(),
                norm_assoc.into_boxed_slice(),
            )
        }
        TyTemplate::List(inner) => cg::Ty::List(Box::new(ty_template_to_impl_ty(linked, inner))),
        TyTemplate::Map { key, value } => cg::Ty::Map {
            key: Box::new(ty_template_to_impl_ty(linked, key)),
            value: Box::new(ty_template_to_impl_ty(linked, value)),
        },
        TyTemplate::Tuple(items) => cg::Ty::Tuple(
            items
                .iter()
                .map(|i| ty_template_to_impl_ty(linked, i))
                .collect(),
        ),
        TyTemplate::Union(items) => cg::Ty::Union(
            items
                .iter()
                .map(|i| ty_template_to_impl_ty(linked, i))
                .collect(),
        )
        .canonicalize(),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => cg::Ty::Function {
            params: params
                .iter()
                .map(|p| cg::CallableParam {
                    name: None,
                    ty: ty_template_to_impl_ty(linked, &p.ty),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(ty_template_to_impl_ty(linked, ret)),
            throws: Box::new(ty_template_to_impl_ty(linked, throws)),
        },
        TyTemplate::Future(v, e) => cg::Ty::Future(
            Box::new(ty_template_to_impl_ty(linked, v)),
            Box::new(ty_template_to_impl_ty(linked, e)),
        ),
        TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => cg::Ty::AssociatedTypeProjection {
            base: Box::new(ty_template_to_impl_ty(linked, base)),
            interface: Box::new(cg::InterfaceBound::new(
                cg_name_of_type_def(linked, interface.name),
                interface
                    .generics
                    .iter()
                    .map(|g| ty_template_to_impl_ty(linked, g))
                    .collect(),
                interface
                    .associated_types
                    .iter()
                    .map(|(k, v)| (k.clone(), ty_template_to_impl_ty(linked, v)))
                    .collect(),
            )),
            member: member.clone(),
        },
    }
}

fn impl_edge_key_of_rule(
    linked: &LinkedMirProgram,
    rule: &baml_bcu::mir::ImplRule,
) -> Option<baml_sdkpool::ImplEdgeKey> {
    let cid = impl_class(rule)?;
    Some(baml_sdkpool::ImplEdgeKey {
        class: cg_name_of_type_def(linked, cid),
        interface: cg_name_of_type_def(linked, rule.interface),
        for_ty: ty_template_to_impl_ty(linked, &rule.for_ty_pattern),
        interface_args: rule
            .interface_args
            .iter()
            .map(|arg| ty_template_to_impl_ty(linked, arg))
            .collect(),
    })
}

/// Extra `CompileRoots` function IDs needed for MIR DCE liveness: every impl
/// method (and default method) of any class (even an unexported hidden
/// implementor) implementing an exported interface.
pub(crate) fn vtable_method_roots_for_bridge(
    linked: &LinkedMirProgram,
    bridge_plan: &baml_sdkpool::BridgeExportPlan,
) -> Vec<FuncId> {
    let mut out = Vec::new();
    for (_, rule) in &linked.impl_rules {
        let iface_name = cg_name_of_type_def(linked, rule.interface);
        if !bridge_plan.exported_interfaces.contains(&iface_name) {
            continue;
        }
        for (_, fid) in &rule.methods {
            out.push(*fid);
        }
        if let LocalTypeDecl::Interface(decl) = &linked.type_def(rule.interface).1.decl {
            for m in &decl.methods {
                if let Some(fid) = m.default {
                    out.push(fid);
                }
            }
        }
    }
    out
}

fn plan_exports_internal(
    linked: &LinkedMirProgram,
    export_packages: Option<&str>,
    selected_root_funcs: Option<&[FuncId]>,
    bridge_plan: Option<&baml_sdkpool::BridgeExportPlan>,
) -> ExportPlan {
    let selected_roots: Option<HashSet<FuncId>> =
        selected_root_funcs.map(|fs| fs.iter().copied().collect());
    let select = OtherPackages::from_opt_or_env(export_packages);
    let export_others = bridge_plan.is_some() || !matches!(select, OtherPackages::None);
    let root = linked.root_package;
    let reachable_handles: HashSet<String> = if bridge_plan.is_none() && export_others {
        let root_pkg = linked.package(root);
        let root_fids: Vec<FuncId> = root_pkg
            .func_range
            .clone()
            .map(FuncId::new)
            .filter(|fid| {
                selected_roots
                    .as_ref()
                    .is_none_or(|roots| roots.contains(fid))
            })
            .filter(|fid| matches!(linked.func(*fid).1.body.origin, FunctionOrigin::UserDefined))
            .collect();
        reachable_handle_classes(linked, &root_fids)
    } else {
        HashSet::new()
    };
    let other_selected = |selected_as: &str, method_of: Option<&str>| -> bool {
        select.takes(selected_as) || method_of.is_some_and(|c| reachable_handles.contains(c))
    };
    let mut packages: Vec<PackageIdx> = vec![root];
    if export_others {
        packages.extend(
            (0..linked.packages.len())
                .map(|i| linked.packages[i].idx)
                .filter(|&p| p != root),
        );
    }
    let mut plan = ExportPlan {
        funcs: Vec::new(),
        types: Vec::new(),
        names: Vec::new(),
        method_of: Vec::new(),
        impls: Vec::new(),
        not_exported: Vec::new(),
        others_left_out: HashMap::new(),
        root_package: linked.package(root).display_name.to_string(),
        coverage: coverage(linked),
    };
    let mut unimplemented = UnimplementedReach::new(linked);
    let mut ordered: Vec<Candidate> = Vec::new();
    let impl_of: HashMap<FuncId, usize> = linked
        .impl_rules
        .iter()
        .enumerate()
        .flat_map(|(ri, (_, r))| r.methods.iter().map(move |(_, f)| (*f, ri)))
        .collect();
    for pkg_idx in packages {
        let pkg = linked.package(pkg_idx);
        let is_root = pkg_idx == root;
        if !is_root && matches!(pkg.kind, PackageKind::Language(baml_db::LangPackage::Ai)) {
            continue;
        }
        for raw in pkg.func_range.clone() {
            let fid = FuncId::new(raw);
            if is_root
                && selected_roots
                    .as_ref()
                    .is_some_and(|roots| !roots.contains(&fid))
            {
                continue;
            }
            let (_, lf) = linked.func(fid);
            let callable = match lf.body.origin {
                FunctionOrigin::UserDefined => true,
                FunctionOrigin::Builtin => !is_root,
                _ => false,
            };
            if !callable {
                continue;
            }
            let mut impl_export = None;
            let names = if let Some(&ri) = impl_of.get(&fid) {
                let FuncKey::ImplMethod { name: m, .. } = &lf.key else {
                    continue;
                };
                match impl_names(linked, ri, m.as_str()) {
                    Ok(n) => {
                        impl_export = Some(ImplExport {
                            rule: ri,
                            method: m.to_string(),
                            default: false,
                        });
                        Some(n)
                    }
                    Err((shown, why)) => {
                        if is_root {
                            plan.not_exported.push((shown, why));
                        } else {
                            *plan.others_left_out.entry(WHY_IMPL_PATTERN).or_default() += 1;
                        }
                        continue;
                    }
                }
            } else {
                names_of(linked, fid)
            };
            let Some((name, qualified, method_of)) = names else {
                continue;
            };
            let selected_as = match (&impl_export, &method_of) {
                (Some(ie), Some(class_q)) => format!("{class_q}.{}", ie.method),
                _ => qualified.clone(),
            };
            let left_out = |plan: &mut ExportPlan, why: &'static str| {
                if is_root {
                    plan.not_exported.push((qualified.clone(), why.to_string()));
                } else {
                    *plan.others_left_out.entry(why).or_default() += 1;
                }
            };
            if let Some(bp) = bridge_plan {
                let allowed = match (&impl_export, &lf.key) {
                    (Some(ie), _) => {
                        let rule = &linked.impl_rules[ie.rule].1;
                        impl_edge_key_of_rule(linked, rule)
                            .is_some_and(|key| bp.exported_impl_edges.contains(&key))
                    }
                    (None, FuncKey::Free(wire)) => {
                        if !is_root {
                            false
                        } else {
                            let fn_name = baml_sdkgen_types::Name::qualified(
                                baml_sdkgen_types::Package::Local,
                                wire.namespace().clone(),
                                wire.name().clone(),
                            );
                            bp.exported_free_funcs.contains(&fn_name)
                        }
                    }
                    (None, FuncKey::Method { class, name }) => {
                        let cls_name = cg_name_of_type_def(linked, *class);
                        bp.exported_methods
                            .get(&cls_name)
                            .is_some_and(|set| set.contains(name))
                    }
                    _ => false,
                };
                if !allowed {
                    continue;
                }
            } else if !is_root
                && (is_private(&selected_as) || !other_selected(&selected_as, method_of.as_deref()))
            {
                continue;
            }
            match &lf.body.kind {
                MirFunctionKind::Bytecode(_) => {}
                // Runnable `rust function`s (those with a compiler-synthesized
                // value wrapper in `lambdas[0]`) can be exported directly via
                // `CompiledFuncKey::RustValue(fid)` trampolines.
                MirFunctionKind::Builtin {
                    rust: Some(meta), ..
                } if !lf.body.lambdas.is_empty() && runs_natively(linked, pkg_idx, lf, meta).0 => {}
                MirFunctionKind::Builtin {
                    rust: Some(meta), ..
                } if !runs_natively(linked, pkg_idx, lf, meta).0 => {
                    // Fall through to `unimplemented.reach(fid)` below so the
                    // `not_exported` reason names the unimplemented builtin.
                }
                _ => {
                    left_out(&mut plan, WHY_RUST);
                    continue;
                }
            }
            // A function that surely reaches (through static calls) a
            // `rust function` the native runtime does not implement would
            // panic when called: left out, naming the builtin.
            if let Some(builtin) = unimplemented.reach(fid) {
                if is_root {
                    plan.not_exported.push((
                        qualified.clone(),
                        format!(
                            "not available natively: reaches `{builtin}`, which the native \
                             runtime does not implement"
                        ),
                    ));
                } else {
                    *plan.others_left_out.entry(WHY_UNIMPLEMENTED).or_default() += 1;
                }
                continue;
            }
            // The root package's methods after its free functions, the
            // order the SDKs' generated code expects.
            let group = match (is_root, method_of.is_some()) {
                (true, false) => 0,
                (true, true) => 1,
                _ => 2,
            };
            ordered.push((group, fid, qualified, name, method_of, impl_export));
        }
    }
    // Default methods: the interface's body, once per explicitly implementing
    // class that does not write its own (`linked.impl_rules` holds explicit
    // `implements` blocks only — never BEP-104 `default implements` fallbacks).
    for (ri, (rpkg, rule)) in linked.impl_rules.iter().enumerate() {
        let LocalTypeDecl::Interface(decl) = &linked.type_def(rule.interface).1.decl else {
            continue;
        };
        let is_root = *rpkg == root;
        if !is_root
            && (!export_others
                || matches!(
                    linked.package(*rpkg).kind,
                    PackageKind::Language(baml_db::LangPackage::Ai)
                ))
        {
            continue;
        }
        for m in &decl.methods {
            let Some(fid) = m.default else {
                continue;
            };
            if is_root
                && selected_roots
                    .as_ref()
                    .is_some_and(|roots| !roots.contains(&fid))
            {
                continue;
            }
            if rule.methods.iter().any(|(n, _)| n == &m.name) {
                continue;
            }
            let (name, method_of) = match impl_names(linked, ri, m.name.as_str()) {
                Ok((name, _, method_of)) => (name, method_of),
                Err((shown, why)) => {
                    if is_root {
                        plan.not_exported.push((shown, why));
                    }
                    continue;
                }
            };
            let class_q = method_of.clone().unwrap_or_default();
            let selected_as = format!("{class_q}.{}", m.name);
            if let Some(bp) = bridge_plan {
                let allowed = impl_edge_key_of_rule(linked, rule)
                    .is_some_and(|key| bp.exported_impl_edges.contains(&key));
                if !allowed {
                    continue;
                }
            } else if !is_root
                && (is_private(&selected_as) || !other_selected(&selected_as, method_of.as_deref()))
            {
                continue;
            }
            if !matches!(linked.func(fid).1.body.kind, MirFunctionKind::Bytecode(_)) {
                continue;
            }
            if let Some(builtin) = unimplemented.reach(fid) {
                if is_root {
                    plan.not_exported.push((
                        name.clone(),
                        format!(
                            "not available natively: reaches `{builtin}`, which the native \
                             runtime does not implement"
                        ),
                    ));
                } else {
                    *plan.others_left_out.entry(WHY_UNIMPLEMENTED).or_default() += 1;
                }
                continue;
            }
            let group = if is_root { 1 } else { 2 };
            let impl_export = Some(ImplExport {
                rule: ri,
                method: m.name.to_string(),
                default: true,
            });
            ordered.push((group, fid, name.clone(), name, method_of, impl_export));
        }
    }
    ordered.sort_by_key(|e| e.0);
    for (_, fid, qualified, name, method_of, impl_export) in ordered {
        plan.funcs.push((fid, qualified));
        plan.names.push(name);
        plan.method_of.push(method_of);
        plan.impls.push(impl_export);
    }
    plan.types = match bridge_plan {
        Some(bp) => type_roots_for_bridge(linked, &plan.funcs, bp),
        None => type_roots(linked, &plan.funcs),
    };
    if let Some(path) = baml_env::os_var(PLAN_OUT_ENV) {
        let _ = std::fs::write(path, plan_json(&plan).to_string());
    }
    plan
}

fn plan_json(plan: &ExportPlan) -> Json {
    json!({
        "exported": plan.funcs.iter().map(|(_, q)| q).collect::<Vec<_>>(),
        "not_exported": plan.not_exported.iter().map(|(n, r)| json!({"name": n, "reason": r})).collect::<Vec<_>>(),
        "other_packages_left_out": plan.others_left_out,
        "coverage": plan.coverage,
    })
}

fn find_type(linked: &LinkedMirProgram, pkg: &str, ns: &[&str], name: &str) -> Option<TypeDefId> {
    linked
        .type_defs
        .iter()
        .enumerate()
        .find(|(_, (p, td))| {
            linked.package(*p).display_name.as_str() == pkg
                && td.name.as_str() == name
                && td
                    .namespace
                    .iter()
                    .map(baml_db::Name::as_str)
                    .eq(ns.iter().copied())
        })
        .map(|(i, _)| TypeDefId::new(i as u32))
}

/// The root package's types, then `baml.errors.HostCallable`, every
/// `baml.panics` class and `baml.host.Value` when an exported signature has
/// a function type, `unknown` or `baml.host.Value` in it (a host can then
/// meet them in a host call, a thrown value or a reply).
fn type_roots(linked: &LinkedMirProgram, funcs: &[(FuncId, String)]) -> Vec<TypeDefId> {
    let root = linked.package(linked.root_package);
    let mut types: Vec<TypeDefId> = root.type_def_range.clone().map(TypeDefId::new).collect();
    let host_value = find_type(linked, "baml", &["host"], "Value");
    let needs = funcs.iter().any(|(fid, _)| {
        linked
            .func(*fid)
            .1
            .body
            .signature
            .as_ref()
            .is_some_and(|sig| {
                sig.param_types
                    .iter()
                    .chain([&sig.return_type, &sig.throws_type])
                    .any(|t| reaches_host_types(linked, t, host_value, &mut HashSet::new()))
            })
    });
    if needs {
        let mut extra = Vec::new();
        extra.extend(find_type(linked, "baml", &["errors"], "HostCallable"));
        for (i, (p, td)) in linked.type_defs.iter().enumerate() {
            if linked.package(*p).display_name.as_str() == "baml"
                && td.namespace.len() == 1
                && td.namespace[0].as_str() == "panics"
                && matches!(td.decl, LocalTypeDecl::Class(_))
            {
                extra.push(TypeDefId::new(i as u32));
            }
        }
        extra.extend(host_value);
        for t in extra {
            if !types.contains(&t) {
                types.push(t);
            }
        }
    }
    types
}

/// Canonical type roots for `baml bridge build`: only types included in
/// `bridge_plan` plus runtime-internal stdlib roots (`CancelToken`,
/// `HostCallable`, `baml.panics.*`, `baml.host.Value`).
fn type_roots_for_bridge(
    linked: &LinkedMirProgram,
    funcs: &[(FuncId, String)],
    bp: &baml_sdkpool::BridgeExportPlan,
) -> Vec<TypeDefId> {
    let mut types = Vec::new();
    for (i, _) in linked.type_defs.iter().enumerate() {
        let tid = TypeDefId::new(i as u32);
        let name = cg_name_of_type_def(linked, tid);
        if bp.exported_classes.contains_key(&name)
            || bp.exported_enums.contains(&name)
            || bp.exported_interfaces.contains(&name)
            || bp.exported_aliases.contains(&name)
        {
            types.push(tid);
        }
    }
    let host_value = find_type(linked, "baml", &["host"], "Value");
    let needs_host = funcs.iter().any(|(fid, _)| {
        linked
            .func(*fid)
            .1
            .body
            .signature
            .as_ref()
            .is_some_and(|sig| {
                sig.param_types
                    .iter()
                    .chain([&sig.return_type, &sig.throws_type])
                    .any(|t| reaches_host_types(linked, t, host_value, &mut HashSet::new()))
            })
    });
    let mut extra = Vec::new();
    extra.extend(find_type(linked, "baml", &["spawn"], "CancelToken"));
    if needs_host {
        extra.extend(find_type(linked, "baml", &["errors"], "HostCallable"));
        for (i, (p, td)) in linked.type_defs.iter().enumerate() {
            if linked.package(*p).display_name.as_str() == "baml"
                && td.namespace.len() == 1
                && td.namespace[0].as_str() == "panics"
                && matches!(td.decl, LocalTypeDecl::Class(_))
            {
                extra.push(TypeDefId::new(i as u32));
            }
        }
        extra.extend(host_value);
    }
    for t in extra {
        if !types.contains(&t) {
            types.push(t);
        }
    }
    types
}

fn reaches_host_types(
    linked: &LinkedMirProgram,
    t: &TyTemplate,
    host_value: Option<TypeDefId>,
    seen: &mut HashSet<TypeDefId>,
) -> bool {
    let mut r = |t: &TyTemplate| reaches_host_types(linked, t, host_value, seen);
    match t {
        TyTemplate::Function { .. } | TyTemplate::Unknown => true,
        TyTemplate::Class(id, args) => {
            if Some(*id) == host_value {
                return true;
            }
            if args.iter().any(&mut r) {
                return true;
            }
            if !seen.insert(*id) {
                return false;
            }
            match &linked.type_def(*id).1.decl {
                LocalTypeDecl::Class(c) => c
                    .fields
                    .iter()
                    .any(|f| reaches_host_types(linked, &f.template, host_value, seen)),
                _ => false,
            }
        }
        TyTemplate::Interface(..) => true,
        TyTemplate::List(i) => r(i),
        TyTemplate::Map { key, value } => r(key) || r(value),
        TyTemplate::Tuple(ts) | TyTemplate::Union(ts) => ts.iter().any(r),
        TyTemplate::Future(..) => true,
        _ => false,
    }
}

/// The stdlib's builtin iterators, so a `for` over a list or a map is not
/// counted as a call that can wait (see [`may_wait`]).
struct Iteration {
    iterable: Option<TypeDefId>,
    iterator: Option<TypeDefId>,
    list_iter: Option<FuncId>,
    map_iter: Option<FuncId>,
    array_next: Option<FuncId>,
    map_next: Option<FuncId>,
    /// `Map.keys`, `Map.values` and `Map.entries`: iterators over a map's
    /// entries whose only closures project a pair (`pair.0`, `pair.1`), so
    /// neither the call nor iterating what it returns can wait.
    map_projections: Vec<FuncId>,
}

impl Iteration {
    fn new(linked: &LinkedMirProgram) -> Self {
        let iterable = find_type(linked, "baml", &["iter"], "Iterable");
        let iterator = find_type(linked, "baml", &["iter"], "Iterator");
        let array_it = find_type(linked, "baml", &["iter"], "ArrayIterator");
        let map_it = find_type(linked, "baml", &["iter"], "MapIterator");
        let method = |iface: Option<TypeDefId>, pat: &dyn Fn(&TyTemplate) -> bool, name: &str| {
            let iface = iface?;
            linked.impl_rules.iter().find_map(|(_, rule)| {
                (rule.interface == iface && pat(&rule.for_ty_pattern))
                    .then(|| {
                        rule.methods
                            .iter()
                            .find(|(n, _)| n.as_str() == name)
                            .map(|(_, f)| *f)
                    })
                    .flatten()
            })
        };
        let is_class = |c: Option<TypeDefId>| move |t: &TyTemplate| matches!(t, TyTemplate::Class(id, _) if Some(*id) == c);
        let map_class = find_type(linked, "baml", &[], "Map");
        let map_projections = linked
            .funcs
            .iter()
            .enumerate()
            .filter(|(_, (_, lf))| {
                matches!(&lf.key, FuncKey::Method { class, name }
                    if Some(*class) == map_class
                        && matches!(name.as_str(), "keys" | "values" | "entries"))
            })
            .map(|(i, _)| FuncId::new(i as u32))
            .collect();
        Self {
            map_projections,
            list_iter: method(iterable, &|t| matches!(t, TyTemplate::List(_)), "iter"),
            map_iter: method(iterable, &|t| matches!(t, TyTemplate::Map { .. }), "iter"),
            array_next: method(iterator, &is_class(array_it), "next"),
            map_next: method(iterator, &is_class(map_it), "next"),
            iterable,
            iterator,
        }
    }
}

/// Every function an interface call of `method` on nominal interface
/// `iface` can reach: each implementation's own method, or the interface's
/// default where an implementation does not provide it. `None` when that is
/// not known: a structural interface (it has native implementations), an
/// interface with no implementation in the program, or a method some
/// implementation lacks with no default.
fn interface_targets(
    linked: &LinkedMirProgram,
    iface: TypeDefId,
    method: &str,
) -> Option<Vec<FuncId>> {
    let LocalTypeDecl::Interface(decl) = &linked.type_def(iface).1.decl else {
        return None;
    };
    if decl.has_fallback_default() {
        return None;
    }
    let default = decl
        .methods
        .iter()
        .find(|m| m.name.as_str() == method)
        .and_then(|m| m.default);
    let mut out = Vec::new();
    for (_, rule) in linked
        .impl_rules
        .iter()
        .filter(|(_, r)| r.interface == iface)
    {
        let provided = rule
            .methods
            .iter()
            .find(|(n, _)| n.as_str() == method)
            .map(|(_, f)| *f);
        out.push(provided.or(default)?);
    }
    (!out.is_empty()).then_some(out)
}

/// Which functions can wait (sleep, await, spawn, do I/O, call a function
/// value or a Rust `async` function), transitively over direct calls.
/// Conservative: a call through a function value counts as waiting. An
/// interface call on a nominal interface is followed to every
/// implementation of the method in the program (and the interface's
/// default), so it waits only when one of them can; the two calls of a
/// `for` over a list or a map (`Iterable.iter` on the container,
/// `Iterator.next` on the iterator it returned) go straight to the
/// standard library's own iterators.
pub(crate) fn may_wait(linked: &LinkedMirProgram, count: usize, roots: &[FuncId]) -> Vec<bool> {
    let it = Iteration::new(linked);
    let mut waits = vec![false; count];
    let mut callers: HashMap<u32, Vec<u32>> = HashMap::new();
    for (raw, wait) in waits.iter_mut().enumerate() {
        let (_, lf) = linked.func(FuncId::new(raw as u32));
        let mir = &lf.body;
        let mut edge = |callee: FuncId| {
            callers
                .entry(callee.as_usize() as u32)
                .or_default()
                .push(raw as u32);
        };
        let direct = match &mir.kind {
            MirFunctionKind::Builtin { kind, rust, .. } => {
                matches!(kind, baml_bcu::mir::BuiltinKind::Io)
                    || rust
                        .as_ref()
                        .is_some_and(|r| r.directives.has(baml_db::RustDirective::Async))
            }
            MirFunctionKind::Bytecode(body) => {
                let local_of = |op: &Operand| match op {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => Some(l.0),
                    _ => None,
                };
                // Locals holding an iterator a list's or a map's `iter()`
                // returned: `Some(true)` array, `Some(false)` map.
                let mut iterators: HashMap<usize, bool> = HashMap::new();
                let mut projections: HashSet<usize> = HashSet::new();
                loop {
                    let before = projections.len();
                    for bb in &body.blocks {
                        match &bb.terminator {
                            Some(Terminator::Call {
                                callee: Operand::Constant(Constant::Function(f)),
                                destination: Place::Local(dest),
                                ..
                            }) if it.map_projections.contains(f) => {
                                projections.insert(dest.0);
                            }
                            Some(Terminator::VirtualCall {
                                iface,
                                method,
                                args,
                                self_arg,
                                destination: Place::Local(dest),
                                ..
                            }) if Some(iface.name) == it.iterable
                                && method == "iter"
                                && args
                                    .get(*self_arg)
                                    .and_then(local_of)
                                    .is_some_and(|r| projections.contains(&r)) =>
                            {
                                projections.insert(dest.0);
                            }
                            _ => {}
                        }
                    }
                    if projections.len() == before {
                        break;
                    }
                }
                for bb in &body.blocks {
                    if let Some(Terminator::Call {
                        callee: Operand::Constant(Constant::Function(f)),
                        destination: Place::Local(dest),
                        ..
                    }) = &bb.terminator
                    {
                        if Some(*f) == it.list_iter {
                            iterators.insert(dest.0, true);
                        } else if Some(*f) == it.map_iter {
                            iterators.insert(dest.0, false);
                        }
                    }
                    if let Some(Terminator::VirtualCall {
                        iface,
                        method,
                        args,
                        self_arg,
                        destination: Place::Local(dest),
                        ..
                    }) = &bb.terminator
                        && Some(iface.name) == it.iterable
                        && method == "iter"
                        && let Some(recv) = args.get(*self_arg).and_then(local_of)
                    {
                        match body.locals.get(recv).map(|l| &l.ty) {
                            Some(RuntimeTy::List(_)) if it.list_iter.is_some() => {
                                iterators.insert(dest.0, true);
                            }
                            Some(RuntimeTy::Map { .. }) if it.map_iter.is_some() => {
                                iterators.insert(dest.0, false);
                            }
                            _ => {}
                        }
                    }
                }
                let mut w = false;
                for bb in &body.blocks {
                    match &bb.terminator {
                        Some(Terminator::VirtualCall {
                            iface,
                            method,
                            args,
                            self_arg,
                            ..
                        }) => {
                            let recv = args.get(*self_arg).and_then(local_of);
                            if (Some(iface.name) == it.iterable && method == "iter"
                                || Some(iface.name) == it.iterator && method == "next")
                                && recv.is_some_and(|r| projections.contains(&r))
                            {
                                continue;
                            }
                            let target = if Some(iface.name) == it.iterable && method == "iter" {
                                match recv.and_then(|r| body.locals.get(r)).map(|l| &l.ty) {
                                    Some(RuntimeTy::List(_)) => it.list_iter,
                                    Some(RuntimeTy::Map { .. }) => it.map_iter,
                                    _ => None,
                                }
                            } else if Some(iface.name) == it.iterator && method == "next" {
                                match recv.and_then(|r| iterators.get(&r)) {
                                    Some(true) => it.array_next,
                                    Some(false) => it.map_next,
                                    None => None,
                                }
                            } else {
                                None
                            };
                            match target {
                                Some(f) => edge(f),
                                None => match interface_targets(linked, iface.name, method) {
                                    Some(fs) => fs.into_iter().for_each(&mut edge),
                                    None => w = true,
                                },
                            }
                        }
                        Some(
                            Terminator::Spawn { .. }
                            | Terminator::Await { .. }
                            | Terminator::CallValue { .. },
                        ) => w = true,
                        Some(Terminator::HeapCall { op, .. }) if op.may_suspend() => w = true,
                        Some(Terminator::Call {
                            callee: Operand::Constant(Constant::Function(callee)),
                            ..
                        }) if !it.map_projections.contains(callee) => edge(*callee),
                        Some(Terminator::Call {
                            callee: Operand::Constant(Constant::Function(_)),
                            ..
                        }) => {}
                        Some(Terminator::Call { .. }) => w = true,
                        _ => {}
                    }
                }
                w
            }
        };
        *wait = direct;
    }
    let mut work: Vec<u32> = (0..count as u32).filter(|&i| waits[i as usize]).collect();
    while let Some(f) = work.pop() {
        if let Some(cs) = callers.get(&f) {
            for &c in cs {
                if !waits[c as usize] {
                    waits[c as usize] = true;
                    work.push(c);
                }
            }
        }
    }
    // A class `cleanup` hook runs on the thread that ran a collection, right
    // after it, inside whatever allocation started it: if the program can
    // make an instance of a class whose hook can wait, every function of
    // the program can wait. "Can make": a construction of the class in a
    // root-package function or in one the exports reach by calls.
    let mut callees: HashMap<u32, Vec<u32>> = HashMap::new();
    for (callee, cs) in &callers {
        for &c in cs {
            callees.entry(c).or_default().push(*callee);
        }
    }
    let mut reached: HashSet<u32> = HashSet::new();
    let mut stack: Vec<u32> = roots.iter().map(|f| f.as_usize() as u32).collect();
    for raw in 0..count as u32 {
        if linked.func(FuncId::new(raw)).0 == linked.root_package {
            stack.push(raw);
        }
    }
    while let Some(f) = stack.pop() {
        if reached.insert(f)
            && let Some(cs) = callees.get(&f)
        {
            stack.extend(cs.iter().copied());
        }
    }
    let hook_waits = |class: TypeDefId| match &linked.type_def(class).1.decl {
        LocalTypeDecl::Class(c) => c
            .cleanup
            .is_some_and(|f| waits.get(f.as_usize()).copied().unwrap_or(true)),
        _ => false,
    };
    let cleanup_waits = reached.iter().any(|&raw| {
        let MirFunctionKind::Bytecode(body) = &linked.func(FuncId::new(raw)).1.body.kind else {
            return false;
        };
        body.blocks.iter().any(|bb| {
            bb.statements.iter().any(|st| {
                matches!(&st.kind, baml_bcu::mir::StatementKind::Assign {
                    value: baml_bcu::mir::Rvalue::Aggregate {
                        kind: baml_bcu::mir::AggregateKind::Class { class, .. },
                        ..
                    },
                    ..
                } if hook_waits(*class))
            })
        })
    });
    if cleanup_waits {
        waits.iter_mut().for_each(|w| *w = true);
    }
    waits
}

/// `t` with every associated-type projection whose base is pinned replaced by
/// what it is pinned to, as the export (`.bmeta`) and the SDK symbol pool
/// reduce it: `T.Item` with `T extends Source<Item = string>` is `string`.
/// The pin comes from the projection's own interface constraint or from the
/// bounds of type parameter `T` (`bounds`, by frame slot). A projection whose
/// base is not pinned stays (erased in the template JSON).
fn pin_projections(t: &TyTemplate, bounds: &[Vec<RuntimeInterfaceBound>]) -> TyTemplate {
    fn pinned<'t>(
        t: &'t TyTemplate,
        bounds: &'t [Vec<RuntimeInterfaceBound>],
    ) -> Option<&'t TyTemplate> {
        let TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } = t
        else {
            return None;
        };
        let TyTemplate::TypeArgRef(slot) = &**base else {
            return None;
        };
        let binding = |assoc: &'t [(baml_db::Name, TyTemplate)]| {
            assoc
                .iter()
                .find(|(name, _)| name == member)
                .map(|(_, ty)| ty)
        };
        binding(&interface.associated_types).or_else(|| {
            bounds
                .get(*slot as usize)?
                .iter()
                .filter(|bound| bound.interface == interface.name)
                .find_map(|bound| binding(&bound.assoc))
        })
    }
    fn walk(t: &mut TyTemplate, bounds: &[Vec<RuntimeInterfaceBound>], depth: usize) {
        if depth > 64 {
            return;
        }
        if let Some(to) = pinned(t, bounds) {
            *t = to.clone();
            walk(t, bounds, depth + 1);
            return;
        }
        let mut child = |t: &mut TyTemplate| walk(t, bounds, depth + 1);
        match t {
            TyTemplate::List(inner) => child(inner),
            TyTemplate::Map { key, value, .. } => {
                child(key);
                child(value);
            }
            TyTemplate::Union(ts) | TyTemplate::Tuple(ts) | TyTemplate::Class(_, ts) => {
                ts.iter_mut().for_each(child);
            }
            TyTemplate::Interface(_, args, assoc) => {
                args.iter_mut().for_each(&mut child);
                assoc.iter_mut().for_each(|(_, ty)| child(ty));
            }
            TyTemplate::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter_mut().for_each(|p| child(&mut p.ty));
                child(ret);
                child(throws);
            }
            TyTemplate::Future(v, e) => {
                child(v);
                child(e);
            }
            _ => {}
        }
    }
    let mut out = t.clone();
    walk(&mut out, bounds, 0);
    out
}

/// A signature type as the manifest's template JSON, which
/// `bex2_boundary::program` reads for a generic function: `{"k": kind,
/// ...}`; `tp` is a type parameter (frame slot `i`); classes, enums and
/// interfaces name their package (`p`), namespace (`ns`) and name (`n`).
fn template_json(linked: &LinkedMirProgram, t: &TyTemplate) -> Json {
    let all = |ts: &[TyTemplate]| {
        ts.iter()
            .map(|t| template_json(linked, t))
            .collect::<Vec<_>>()
    };
    let named = |k: &str, id: TypeDefId| {
        let (pkg, td) = linked.type_def(id);
        json!({
            "k": k,
            "p": linked.package(*pkg).display_name.as_str(),
            "ns": td.namespace.iter().map(baml_db::Name::as_str).collect::<Vec<_>>().join("."),
            "n": td.name.as_str(),
        })
    };
    match t {
        TyTemplate::Null => json!({"k": "null"}),
        TyTemplate::Bool => json!({"k": "bool"}),
        TyTemplate::Int => json!({"k": "int"}),
        TyTemplate::Float => json!({"k": "float"}),
        TyTemplate::String => json!({"k": "string"}),
        TyTemplate::Uint8Array => json!({"k": "bytes"}),
        TyTemplate::Bigint => json!({"k": "bigint"}),
        TyTemplate::Unknown => json!({"k": "unknown"}),
        TyTemplate::Never => json!({"k": "never"}),
        TyTemplate::Type => json!({"k": "type"}),
        TyTemplate::TypeArgRef(i) => json!({"k": "tp", "i": i}),
        TyTemplate::Literal(lit, _) => match lit {
            baml_db::Literal::Int(i) => json!({"k": "lit", "int": i}),
            baml_db::Literal::Bigint(b) => json!({"k": "lit", "bigint": b.to_string()}),
            baml_db::Literal::Float(f) => json!({"k": "lit", "float": f}),
            baml_db::Literal::String(s) => json!({"k": "lit", "string": s}),
            baml_db::Literal::Bool(b) => json!({"k": "lit", "bool": b}),
        },
        TyTemplate::Class(id, args) => {
            let mut j = named("class", *id);
            j["args"] = json!(all(args));
            j
        }
        TyTemplate::Enum(id) => named("enum", *id),
        TyTemplate::EnumVariant(id, v) => {
            let mut j = named("variant", *id);
            j["v"] = json!(v.as_str());
            j
        }
        TyTemplate::Interface(id, args, assoc) => {
            let mut j = named("iface", *id);
            if !args.is_empty() {
                j["args"] = json!(all(args));
            }
            if !assoc.is_empty() {
                j["assoc"] = json!(
                    assoc
                        .iter()
                        .map(|(n, t)| json!([n.as_str(), template_json(linked, t)]))
                        .collect::<Vec<_>>()
                );
            }
            j
        }
        TyTemplate::List(i) => json!({"k": "list", "of": template_json(linked, i)}),
        TyTemplate::Map { key, value } => json!({
            "k": "map",
            "key": template_json(linked, key),
            "value": template_json(linked, value),
        }),
        TyTemplate::Tuple(ts) => json!({"k": "tuple", "items": all(ts)}),
        TyTemplate::Union(ts) => json!({"k": "union", "members": all(ts)}),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            let mut obj = serde_json::Map::new();
            obj.insert("k".to_string(), json!("fn"));
            obj.insert(
                "params".to_string(),
                json!(
                    params
                        .iter()
                        .map(|p| template_json(linked, &p.ty))
                        .collect::<Vec<_>>()
                ),
            );
            if params
                .iter()
                .any(|p| p.mode == baml_bcu::mir::FunctionParamMode::Optional)
            {
                obj.insert(
                    "param_layout".to_string(),
                    json!(
                        params
                            .iter()
                            .map(|p| {
                                if p.mode == baml_bcu::mir::FunctionParamMode::Optional {
                                    json!(p.name.as_deref().unwrap_or(""))
                                } else {
                                    serde_json::Value::Null
                                }
                            })
                            .collect::<Vec<_>>()
                    ),
                );
            }
            obj.insert("ret".to_string(), template_json(linked, ret));
            obj.insert("throws".to_string(), template_json(linked, throws));
            serde_json::Value::Object(obj)
        }
        TyTemplate::Future(v, e) => json!({
            "k": "future",
            "of": template_json(linked, v),
            "throws": template_json(linked, e),
        }),
        // A recursive type alias, by name: its body is in the manifest's
        // `aliases` (the export table unrolls it once, `unknown` at the
        // self-references; the library checks values against the alias).
        TyTemplate::TypeAlias(id) => named("alias", *id),
        // A projection whose base is not pinned (`pin_projections` reduced
        // the pinned ones): the library resolves it when an instantiation
        // makes its base match one of the implementors listed here, each
        // with the member's binding. An implementor may have type
        // parameters of its own (`implements Bag` in `Wrap<U>`: pattern
        // `Wrap<U>`, binding `U[]`): they are written `{"k": "ip", "i": n}`,
        // apart from the function's own (`tp`), and bound by matching the
        // pattern against the base. An interface with type arguments lists
        // no implementor: the library refuses an instantiation that needs it.
        TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            let impls: Vec<Json> = if interface.generics.is_empty() {
                linked
                    .impl_rules
                    .iter()
                    .filter(|(_, rule)| {
                        rule.interface == interface.name && rule.interface_args.is_empty()
                    })
                    .filter_map(|(_, rule)| {
                        let (_, binding) = rule
                            .interface_assoc
                            .iter()
                            .find(|(name, _)| name == member)?;
                        Some(json!({
                            "for": impl_params(template_json(linked, &rule.for_ty_pattern)),
                            "ty": impl_params(template_json(linked, binding)),
                        }))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let (_, iface) = linked.type_def(interface.name);
            json!({
                "k": "proj",
                "base": template_json(linked, base),
                "impls": impls,
                "member": format!("{}.{member}", iface.name),
            })
        }
        _ => json!({"k": "erased"}),
    }
}

fn impl_params(mut j: Json) -> Json {
    match &mut j {
        Json::Object(m) => {
            if m.get("k").and_then(Json::as_str) == Some("tp") {
                m.insert("k".to_string(), json!("ip"));
            }
            for v in m.values_mut() {
                *v = impl_params(std::mem::take(v));
            }
        }
        Json::Array(items) => {
            for v in items.iter_mut() {
                *v = impl_params(std::mem::take(v));
            }
        }
        _ => {}
    }
    j
}

fn realized_json(linked: &LinkedMirProgram, t: &RealizedTy) -> Json {
    let all = |ts: &[RealizedTy]| {
        ts.iter()
            .map(|t| realized_json(linked, t))
            .collect::<Vec<_>>()
    };
    let named = |k: &str, id: TypeDefId| {
        let (pkg, td) = linked.type_def(id);
        json!({
            "k": k,
            "p": linked.package(*pkg).display_name.as_str(),
            "ns": td.namespace.iter().map(baml_db::Name::as_str).collect::<Vec<_>>().join("."),
            "n": td.name.as_str(),
        })
    };
    match t {
        RealizedTy::Null => json!({"k": "null"}),
        RealizedTy::Bool => json!({"k": "bool"}),
        RealizedTy::Int => json!({"k": "int"}),
        RealizedTy::Float => json!({"k": "float"}),
        RealizedTy::String => json!({"k": "string"}),
        RealizedTy::Uint8Array => json!({"k": "bytes"}),
        RealizedTy::Bigint => json!({"k": "bigint"}),
        RealizedTy::Unknown => json!({"k": "unknown"}),
        RealizedTy::Never => json!({"k": "never"}),
        RealizedTy::Type => json!({"k": "type"}),
        RealizedTy::Literal(lit, _) => match lit {
            baml_db::Literal::Int(i) => json!({"k": "lit", "int": i}),
            baml_db::Literal::Bigint(b) => json!({"k": "lit", "bigint": b.to_string()}),
            baml_db::Literal::Float(f) => json!({"k": "lit", "float": f}),
            baml_db::Literal::String(s) => json!({"k": "lit", "string": s}),
            baml_db::Literal::Bool(b) => json!({"k": "lit", "bool": b}),
        },
        RealizedTy::Class(id, args) => {
            let mut j = named("class", *id);
            j["args"] = json!(all(args));
            j
        }
        RealizedTy::Enum(id) => named("enum", *id),
        RealizedTy::EnumVariant(id, v) => {
            let mut j = named("variant", *id);
            j["v"] = json!(v.as_str());
            j
        }
        RealizedTy::Interface(id, args, assoc) => {
            let mut j = named("iface", *id);
            if !args.is_empty() {
                j["args"] = json!(all(args));
            }
            if !assoc.is_empty() {
                j["assoc"] = json!(
                    assoc
                        .iter()
                        .map(|(n, t)| json!([n.as_str(), realized_json(linked, t)]))
                        .collect::<Vec<_>>()
                );
            }
            j
        }
        RealizedTy::List(i) => json!({"k": "list", "of": realized_json(linked, i)}),
        RealizedTy::Map { key, value } => json!({
            "k": "map",
            "key": realized_json(linked, key),
            "value": realized_json(linked, value),
        }),
        RealizedTy::Tuple(ts) => json!({"k": "tuple", "items": all(ts)}),
        RealizedTy::Union(ts) => json!({"k": "union", "members": all(ts)}),
        RealizedTy::TypeAlias(id) => named("alias", *id),
        _ => json!({"k": "erased"}),
    }
}

fn runtime_ty_json(linked: &LinkedMirProgram, t: &RuntimeTy) -> Json {
    let all = |ts: &[RuntimeTy]| {
        ts.iter()
            .map(|t| runtime_ty_json(linked, t))
            .collect::<Vec<_>>()
    };
    let named = |k: &str, id: TypeDefId| {
        let (pkg, td) = linked.type_def(id);
        json!({
            "k": k,
            "p": linked.package(*pkg).display_name.as_str(),
            "ns": td.namespace.iter().map(baml_db::Name::as_str).collect::<Vec<_>>().join("."),
            "n": td.name.as_str(),
        })
    };
    match t {
        RuntimeTy::Null => json!({"k": "null"}),
        RuntimeTy::Bool => json!({"k": "bool"}),
        RuntimeTy::Int => json!({"k": "int"}),
        RuntimeTy::Float => json!({"k": "float"}),
        RuntimeTy::String => json!({"k": "string"}),
        RuntimeTy::Uint8Array => json!({"k": "bytes"}),
        RuntimeTy::Bigint => json!({"k": "bigint"}),
        RuntimeTy::Unknown => json!({"k": "unknown"}),
        RuntimeTy::Never => json!({"k": "never"}),
        RuntimeTy::Type => json!({"k": "type"}),
        RuntimeTy::Literal(lit, _) => match lit {
            baml_db::Literal::Int(i) => json!({"k": "lit", "int": i}),
            baml_db::Literal::Bigint(b) => json!({"k": "lit", "bigint": b.to_string()}),
            baml_db::Literal::Float(f) => json!({"k": "lit", "float": f}),
            baml_db::Literal::String(s) => json!({"k": "lit", "string": s}),
            baml_db::Literal::Bool(b) => json!({"k": "lit", "bool": b}),
        },
        RuntimeTy::Class(id, args) => {
            let mut j = named("class", *id);
            j["args"] = json!(all(args));
            j
        }
        RuntimeTy::Enum(id) => named("enum", *id),
        RuntimeTy::EnumVariant(id, v) => {
            let mut j = named("variant", *id);
            j["v"] = json!(v.as_str());
            j
        }
        RuntimeTy::Interface(id, args, assoc) => {
            let mut j = named("iface", *id);
            if !args.is_empty() {
                j["args"] = json!(all(args));
            }
            if !assoc.is_empty() {
                j["assoc"] = json!(
                    assoc
                        .iter()
                        .map(|(n, t)| json!([n.as_str(), runtime_ty_json(linked, t)]))
                        .collect::<Vec<_>>()
                );
            }
            j
        }
        RuntimeTy::List(i) => json!({"k": "list", "of": runtime_ty_json(linked, i)}),
        RuntimeTy::Map { key, value } => json!({
            "k": "map",
            "key": runtime_ty_json(linked, key),
            "value": runtime_ty_json(linked, value),
        }),
        RuntimeTy::Tuple(ts) => json!({"k": "tuple", "items": all(ts)}),
        RuntimeTy::Union(ts) => json!({"k": "union", "members": all(ts)}),
        RuntimeTy::TypeAlias(id) => named("alias", *id),
        _ => json!({"k": "erased"}),
    }
}

fn sdk_ty_mentions_self(ty: &baml_sdkgen_types::Ty, self_param: &str) -> bool {
    use baml_sdkgen_types::Ty as STy;
    match ty {
        STy::TypeVar(p) => p.name() == self_param,
        STy::Class(_, args) => args.iter().any(|a| sdk_ty_mentions_self(a, self_param)),
        STy::Interface(_, args, assoc) => {
            args.iter().any(|a| sdk_ty_mentions_self(a, self_param))
                || assoc
                    .iter()
                    .any(|(_, a)| sdk_ty_mentions_self(a, self_param))
        }
        STy::List(i) => sdk_ty_mentions_self(i, self_param),
        STy::Map { key, value } => {
            sdk_ty_mentions_self(key, self_param) || sdk_ty_mentions_self(value, self_param)
        }
        STy::Tuple(ts) | STy::Union(ts) => ts.iter().any(|t| sdk_ty_mentions_self(t, self_param)),
        STy::Function {
            params,
            ret,
            throws,
        } => {
            params
                .iter()
                .any(|p| sdk_ty_mentions_self(&p.ty, self_param))
                || sdk_ty_mentions_self(ret, self_param)
                || sdk_ty_mentions_self(throws, self_param)
        }
        STy::Future(v, e) => {
            sdk_ty_mentions_self(v, self_param) || sdk_ty_mentions_self(e, self_param)
        }
        STy::AssociatedTypeProjection { base, .. } => sdk_ty_mentions_self(base, self_param),
        _ => false,
    }
}

fn sdk_ty_to_template_json(
    pool: &baml_sdkgen_types::SymbolPool,
    ty: &baml_sdkgen_types::Ty,
    tp_names: &[String],
    self_param: &str,
    self_iface_json: &Json,
) -> Json {
    use baml_sdkgen_types::Ty as STy;
    let named = |k: &str, n: &baml_sdkgen_types::Name| {
        json!({
            "k": k,
            "p": n.package().as_str(),
            "ns": n.namespace().iter().map(baml_db::Name::as_str).collect::<Vec<_>>().join("."),
            "n": n.name().as_str(),
        })
    };
    let rec = |t: &STy| sdk_ty_to_template_json(pool, t, tp_names, self_param, self_iface_json);
    match ty {
        STy::Null => json!({"k": "null"}),
        STy::Bool => json!({"k": "bool"}),
        STy::Int => json!({"k": "int"}),
        STy::Float => json!({"k": "float"}),
        STy::String => json!({"k": "string"}),
        STy::Uint8Array => json!({"k": "bytes"}),
        STy::Bigint => json!({"k": "bigint"}),
        STy::Unknown => json!({"k": "unknown"}),
        STy::Never => json!({"k": "never"}),
        STy::Type => json!({"k": "type"}),
        STy::Literal(lit, _) => match lit {
            baml_db::Literal::Int(i) => json!({"k": "lit", "int": i}),
            baml_db::Literal::Bigint(b) => json!({"k": "lit", "bigint": b.to_string()}),
            baml_db::Literal::Float(f) => json!({"k": "lit", "float": f}),
            baml_db::Literal::String(s) => json!({"k": "lit", "string": s}),
            baml_db::Literal::Bool(b) => json!({"k": "lit", "bool": b}),
        },
        STy::TypeVar(p) => {
            if p.name() == self_param {
                self_iface_json.clone()
            } else if let Some(idx) = tp_names.iter().position(|n| n == p.name()) {
                json!({"k": "tp", "i": idx})
            } else {
                json!({"k": "unknown"})
            }
        }
        STy::Class(n, args) => {
            let mut j = named("class", n);
            if !args.is_empty() {
                j["args"] = json!(args.iter().map(rec).collect::<Vec<_>>());
            }
            j
        }
        STy::Enum(n) => named("enum", n),
        STy::EnumVariant(n, v) => {
            let mut j = named("variant", n);
            j["v"] = json!(v.as_str());
            j
        }
        STy::Interface(n, args, assoc) => {
            let mut j = named("iface", n);
            if !args.is_empty() {
                j["args"] = json!(args.iter().map(rec).collect::<Vec<_>>());
            }
            if !assoc.is_empty() {
                j["assoc"] = json!(
                    assoc
                        .iter()
                        .map(|(k, v)| json!([k.as_str(), rec(v)]))
                        .collect::<Vec<_>>()
                );
            }
            j
        }
        STy::List(i) => json!({"k": "list", "of": rec(i)}),
        STy::Map { key, value } => json!({"k": "map", "key": rec(key), "value": rec(value)}),
        STy::Tuple(ts) => json!({"k": "tuple", "items": ts.iter().map(rec).collect::<Vec<_>>()}),
        STy::Union(ts) => json!({"k": "union", "members": ts.iter().map(rec).collect::<Vec<_>>()}),
        STy::Function {
            params,
            ret,
            throws,
        } => {
            let mut obj = serde_json::Map::new();
            obj.insert("k".to_string(), json!("fn"));
            obj.insert(
                "params".to_string(),
                json!(params.iter().map(|p| rec(&p.ty)).collect::<Vec<_>>()),
            );
            if params
                .iter()
                .any(|p| p.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional)
            {
                obj.insert(
                    "param_layout".to_string(),
                    json!(
                        params
                            .iter()
                            .map(|p| {
                                if p.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional {
                                    json!(p.name.as_deref().unwrap_or(""))
                                } else {
                                    serde_json::Value::Null
                                }
                            })
                            .collect::<Vec<_>>()
                    ),
                );
            }
            obj.insert("ret".to_string(), rec(ret));
            obj.insert("throws".to_string(), rec(throws));
            serde_json::Value::Object(obj)
        }
        STy::Future(v, e) => json!({"k": "future", "of": rec(v), "throws": rec(e)}),
        STy::TypeAlias(n) => {
            if let Some(baml_sdkgen_types::Symbol::TypeAlias(a)) = pool.get(n) {
                if a.recursive {
                    named("alias", n)
                } else {
                    rec(&a.resolves_to)
                }
            } else {
                named("alias", n)
            }
        }
        STy::AssociatedTypeProjection { .. } => json!({"k": "unknown"}),
        _ => json!({"k": "erased"}),
    }
}

fn mentions_alias(t: &TyTemplate) -> bool {
    match t {
        TyTemplate::TypeAlias(_) => true,
        TyTemplate::Class(_, a) => a.iter().any(mentions_alias),
        TyTemplate::Interface(_, a, assoc) => {
            a.iter().any(mentions_alias) || assoc.iter().any(|(_, t)| mentions_alias(t))
        }
        TyTemplate::List(i) => mentions_alias(i),
        TyTemplate::Map { key, value } => mentions_alias(key) || mentions_alias(value),
        TyTemplate::Tuple(ts) | TyTemplate::Union(ts) => ts.iter().any(mentions_alias),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            params.iter().any(|p| mentions_alias(&p.ty))
                || mentions_alias(ret)
                || mentions_alias(throws)
        }
        TyTemplate::Future(v, e) => mentions_alias(v) || mentions_alias(e),
        _ => false,
    }
}

fn mentions_type_arg(t: &TyTemplate) -> bool {
    match t {
        TyTemplate::TypeArgRef(_) => true,
        TyTemplate::Class(_, a) => a.iter().any(mentions_type_arg),
        TyTemplate::Interface(_, a, assoc) => {
            a.iter().any(mentions_type_arg) || assoc.iter().any(|(_, t)| mentions_type_arg(t))
        }
        TyTemplate::List(i) => mentions_type_arg(i),
        TyTemplate::Map { key, value } => mentions_type_arg(key) || mentions_type_arg(value),
        TyTemplate::Tuple(ts) | TyTemplate::Union(ts) => ts.iter().any(mentions_type_arg),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            params.iter().any(|p| mentions_type_arg(&p.ty))
                || mentions_type_arg(ret)
                || mentions_type_arg(throws)
        }
        TyTemplate::Future(v, e) => mentions_type_arg(v) || mentions_type_arg(e),
        _ => false,
    }
}

/// The `impl` facts of an implementation method's manifest entry:
/// `{"interface": tpl, "args": [tpl..], "method": name, "default": bool}`.
/// A default method's body is the interface's, compiled against the frame
/// `[Self, interface arguments.., own type parameters..]`; its entry also
/// carries `"frame"`, that frame as templates over the export's own type
/// parameters (the class's, then the method's own), which the library
/// substitutes into the signature and passes as the type arguments; and
/// `type_params` and the bounds become the export's (the implementation's).
fn impl_facts(linked: &LinkedMirProgram, j: &mut Json, fid: FuncId, ie: &ImplExport) {
    let (_, rule) = &linked.impl_rules[ie.rule];
    j["impl"] = json!({
        "interface": template_json(
            linked,
            &TyTemplate::Interface(rule.interface, Default::default(), Default::default()),
        ),
        "args": rule
            .interface_args
            .iter()
            .map(|t| template_json(linked, t))
            .collect::<Vec<_>>(),
        "method": ie.method,
        "default": ie.default,
    });
    if !ie.default {
        return;
    }
    let Some(sig) = &linked.func(fid).1.body.signature else {
        return;
    };
    let arity = rule.generic_arity;
    let bound = 1 + rule.interface_args.len();
    let own = sig.type_param_names.len().saturating_sub(bound);
    let mut frame_templates = vec![rule.for_ty_pattern.clone()];
    frame_templates.extend(rule.interface_args.iter().cloned());
    frame_templates.extend((0..own).map(|k| TyTemplate::TypeArgRef((arity + k) as u32)));
    let frame: Vec<Json> = frame_templates
        .iter()
        .map(|t| template_json(linked, t))
        .collect();
    j["impl"]["frame"] = json!(frame);
    let mut names = impl_param_names(linked, rule);
    names.extend(
        sig.type_param_names[bound.min(sig.type_param_names.len())..]
            .iter()
            .map(ToString::to_string),
    );
    j["type_params"] = json!(names);
    let mut bounds: Vec<Vec<Json>> = rule
        .generic_param_bounds
        .iter()
        .map(|slot| {
            slot.iter()
                .map(|b| {
                    json!({
                        "iface": template_json(
                            linked,
                            &TyTemplate::Interface(b.interface, Default::default(), Default::default()),
                        ),
                        "args": b.args.iter().map(|t| template_json(linked, t)).collect::<Vec<_>>(),
                        "assoc": b
                            .assoc
                            .iter()
                            .map(|(n, t)| json!([n.as_str(), template_json(linked, t)]))
                            .collect::<Vec<_>>(),
                    })
                })
                .collect()
        })
        .collect();
    bounds.resize(arity, Vec::new());
    for k in 0..own {
        let slot_bounds = sig
            .generic_param_bounds
            .get(bound + k)
            .map(|slot| {
                slot.iter()
                    .map(|b| {
                        json!({
                            "iface": template_json(
                                linked,
                                &TyTemplate::Interface(
                                    b.interface,
                                    Default::default(),
                                    Default::default(),
                                ),
                            ),
                            "args": b
                                .args
                                .iter()
                                .map(|t| {
                                    template_json(linked, &subst_type_arg_refs(t, &frame_templates))
                                })
                                .collect::<Vec<_>>(),
                            "assoc": b
                                .assoc
                                .iter()
                                .map(|(n, t)| {
                                    json!([
                                        n.as_str(),
                                        template_json(
                                            linked,
                                            &subst_type_arg_refs(t, &frame_templates),
                                        )
                                    ])
                                })
                                .collect::<Vec<_>>(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        bounds.push(slot_bounds);
    }
    if let Some(g) = j.get_mut("generic") {
        g["bounds"] = json!(bounds);
    }
}

fn subst_type_arg_refs(t: &TyTemplate, frame: &[TyTemplate]) -> TyTemplate {
    fn walk(t: &mut TyTemplate, frame: &[TyTemplate], depth: usize) {
        if depth > 64 {
            return;
        }
        if let TyTemplate::TypeArgRef(slot) = t {
            if let Some(replacement) = frame.get(*slot as usize) {
                *t = replacement.clone();
            }
            return;
        }
        let mut child = |c: &mut TyTemplate| walk(c, frame, depth + 1);
        match t {
            TyTemplate::List(inner) => child(inner),
            TyTemplate::Map { key, value, .. } => {
                child(key);
                child(value);
            }
            TyTemplate::Union(ts) | TyTemplate::Tuple(ts) | TyTemplate::Class(_, ts) => {
                ts.iter_mut().for_each(child);
            }
            TyTemplate::Interface(_, args, assoc) => {
                args.iter_mut().for_each(&mut child);
                assoc.iter_mut().for_each(|(_, ty)| child(ty));
            }
            TyTemplate::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter_mut().for_each(|p| child(&mut p.ty));
                child(ret);
                child(throws);
            }
            TyTemplate::Future(v, e) => {
                child(v);
                child(e);
            }
            TyTemplate::AssociatedTypeProjection {
                base, interface, ..
            } => {
                child(base);
                interface.generics.iter_mut().for_each(&mut child);
                interface
                    .associated_types
                    .iter_mut()
                    .for_each(|(_, ty)| child(ty));
            }
            _ => {}
        }
    }
    let mut out = t.clone();
    walk(&mut out, frame, 0);
    out
}

pub(crate) fn manifest_json(linked: &LinkedMirProgram, plan: &ExportPlan) -> String {
    manifest_json_with_pool(linked, plan, None)
}

pub(crate) fn manifest_json_with_pool(
    linked: &LinkedMirProgram,
    plan: &ExportPlan,
    pool: Option<&baml_sdkgen_types::SymbolPool>,
) -> String {
    manifest_json_internal(linked, plan, pool, None)
}

pub(crate) fn manifest_json_for_bridge(
    linked: &LinkedMirProgram,
    plan: &ExportPlan,
    pool: Option<&baml_sdkgen_types::SymbolPool>,
    bridge_plan: &baml_sdkpool::BridgeExportPlan,
) -> String {
    manifest_json_internal(linked, plan, pool, Some(bridge_plan))
}

fn manifest_json_internal(
    linked: &LinkedMirProgram,
    plan: &ExportPlan,
    pool: Option<&baml_sdkgen_types::SymbolPool>,
    bridge_plan: Option<&baml_sdkpool::BridgeExportPlan>,
) -> String {
    let total = linked.funcs.len();
    let roots: Vec<FuncId> = plan.funcs.iter().map(|(f, _)| *f).collect();
    let waits = may_wait(linked, total, &roots);
    let functions: Vec<Json> = plan
        .funcs
        .iter()
        .enumerate()
        .map(|(i, (fid, qualified))| {
            let mut j = json!({
                "qualified_name": qualified,
                "name": plan.names[i],
                "may_wait": waits.get(fid.as_usize()).copied().unwrap_or(true),
                "method_of": plan.method_of[i],
            });
            if let Some(sig) = &linked.func(*fid).1.body.signature {
                if !sig.type_param_names.is_empty() {
                    j["type_params"] = json!(sig.type_param_names);
                }
                // Signature templates for generic functions, and for any
                // signature naming a recursive alias (the export table
                // unrolls it; the template keeps the alias).
                let generic = !sig.type_param_names.is_empty()
                    || sig
                        .param_types
                        .iter()
                        .chain([&sig.return_type, &sig.throws_type])
                        .any(|t| mentions_type_arg(t) || mentions_alias(t));
                if generic {
                    let tpl = |t: &TyTemplate| {
                        template_json(linked, &pin_projections(t, &sig.generic_param_bounds))
                    };
                    let bounds: Vec<Vec<Json>> = sig
                        .generic_param_bounds
                        .iter()
                        .map(|slot| {
                            slot.iter()
                                .map(|b| {
                                    json!({
                                        "iface": template_json(
                                            linked,
                                            &TyTemplate::Interface(b.interface, Default::default(), Default::default()),
                                        ),
                                        "args": b.args.iter().map(tpl).collect::<Vec<_>>(),
                                        "assoc": b
                                            .assoc
                                            .iter()
                                            .map(|(n, t)| json!([n.as_str(), tpl(t)]))
                                            .collect::<Vec<_>>(),
                                    })
                                })
                                .collect()
                        })
                        .collect();
                    j["generic"] = json!({
                        "params": sig.param_types.iter().map(tpl).collect::<Vec<_>>(),
                        "returns": tpl(&sig.return_type),
                        "throws": tpl(&sig.throws_type),
                        "bounds": bounds,
                    });
                }
            }
            if let Some(ie) = &plan.impls[i] {
                impl_facts(linked, &mut j, *fid, ie);
            }
            let default_digests = param_default_digests(linked, *fid);
            if default_digests.iter().any(Option::is_some) {
                j["default_digests"] = json!(
                    default_digests
                        .into_iter()
                        .map(|d| d.map(|v| format!("{v:016x}")))
                        .collect::<Vec<_>>()
                );
            }
            j
        })
        .collect();
    // A generic class's field types over its parameters (its class object
    // keeps them erased), for every class whose fields mention one.
    let generic_classes: Vec<Json> = linked
        .type_defs
        .iter()
        .filter_map(|(pkg, td)| {
            let LocalTypeDecl::Class(c) = &td.decl else {
                return None;
            };
            c.fields
                .iter()
                .any(|f| mentions_type_arg(&f.template) || mentions_alias(&f.template))
                .then(|| {
                json!({
                    "p": linked.package(*pkg).display_name.as_str(),
                    "ns": td.namespace.iter().map(baml_db::Name::as_str).collect::<Vec<_>>().join("."),
                    "n": td.name.as_str(),
                    "fields": c.fields.iter().map(|f| template_json(linked, &f.template)).collect::<Vec<_>>(),
                })
            })
        })
        .collect();
    let aliases: Vec<Json> = linked
        .type_defs
        .iter()
        .enumerate()
        .filter_map(|(tid_idx, (pkg, td))| {
            let LocalTypeDecl::RecursiveTypeAlias { definition } = &td.decl else {
                return None;
            };
            if let Some(bp) = bridge_plan {
                let name = cg_name_of_type_def(linked, TypeDefId::new(tid_idx as u32));
                if !bp.exported_aliases.contains(&name) {
                    return None;
                }
            }
            Some(json!({
                "p": linked.package(*pkg).display_name.as_str(),
                "ns": td.namespace.iter().map(baml_db::Name::as_str).collect::<Vec<_>>().join("."),
                "n": td.name.as_str(),
                "body": realized_json(linked, definition),
            }))
        })
        .collect();
    let class_exports: Vec<Json> = match bridge_plan {
        Some(bp) => linked
            .type_defs
            .iter()
            .enumerate()
            .filter_map(|(tid_idx, (pkg, td))| {
                let LocalTypeDecl::Class(cls) = &td.decl else {
                    return None;
                };
                let tid = TypeDefId::new(tid_idx as u32);
                let pkg_name = linked.package(*pkg).display_name.as_str();
                let ns_str = td
                    .namespace
                    .iter()
                    .map(baml_db::Name::as_str)
                    .collect::<Vec<_>>()
                    .join(".");
                let name = cg_name_of_type_def(linked, tid);
                if let Some(layout) = bp.exported_classes.get(&name) {
                    return Some(json!({
                        "p": pkg_name,
                        "ns": ns_str,
                        "n": td.name.as_str(),
                        "slots": layout.field_slots,
                        "constructible": layout.constructible,
                        "opaque": layout.opaque,
                    }));
                }
                // Runtime wire-intrinsic classes added by `type_roots_for_bridge`
                // (`baml.errors.HostCallable`, `baml.panics.*`, `baml.host.Value`)
                // must retain their wire shapes even when not directly named in a
                // user signature so host callbacks and panics can cross the wire.
                if pkg_name == "baml" && plan.types.contains(&tid) {
                    if ns_str == "panics"
                        || (ns_str == "errors" && td.name.as_str() == "HostCallable")
                    {
                        let slots: Vec<usize> = (0..cls.fields.len()).collect();
                        return Some(json!({
                            "p": pkg_name,
                            "ns": ns_str,
                            "n": td.name.as_str(),
                            "slots": slots,
                            "constructible": true,
                            "opaque": false,
                        }));
                    }
                    if ns_str == "host" && td.name.as_str() == "Value" {
                        return Some(json!({
                            "p": pkg_name,
                            "ns": ns_str,
                            "n": td.name.as_str(),
                            "slots": Vec::<usize>::new(),
                            "constructible": false,
                            "opaque": true,
                        }));
                    }
                }
                None
            })
            .collect(),
        None => Vec::new(),
    };
    // Interface metadata: declared fields and virtual instance methods (the
    // run-time `InterfaceObject` only stores `field_count` and method names).
    let pool_ifaces: HashMap<(String, String, String), &baml_sdkgen_types::Interface> = pool
        .map(|p| {
            p.iter()
                .filter_map(|(name, sym)| {
                    let baml_sdkgen_types::Symbol::Interface(iface) = sym else {
                        return None;
                    };
                    let key = (
                        name.package().to_string(),
                        name.namespace()
                            .iter()
                            .map(baml_db::Name::as_str)
                            .collect::<Vec<_>>()
                            .join("."),
                        name.name().to_string(),
                    );
                    Some((key, iface))
                })
                .collect()
        })
        .unwrap_or_default();
    let interfaces: Vec<Json> = linked
        .type_defs
        .iter()
        .enumerate()
        .filter_map(|(tid_idx, (pkg, td))| {
            let LocalTypeDecl::Interface(iface) = &td.decl else {
                return None;
            };
            if let Some(bp) = bridge_plan {
                let name = cg_name_of_type_def(linked, TypeDefId::new(tid_idx as u32));
                if !bp.exported_interfaces.contains(&name) {
                    return None;
                }
            }
            let tid = TypeDefId::new(tid_idx as u32);
            let p_name = linked.package(*pkg).display_name.as_str();
            let ns_name = td
                .namespace
                .iter()
                .map(baml_db::Name::as_str)
                .collect::<Vec<_>>()
                .join(".");
            let n_name = td.name.as_str();
            let iface_tp_names: Vec<String> =
                iface.args.iter().map(|(n, _)| n.to_string()).collect();
            let mut self_iface_json = json!({
                "k": "iface",
                "p": p_name,
                "ns": ns_name,
                "n": n_name,
            });
            if !iface_tp_names.is_empty() {
                self_iface_json["args"] = json!(
                    (0..iface_tp_names.len())
                        .map(|i| json!({"k": "tp", "i": i}))
                        .collect::<Vec<_>>()
                );
            }
            let pool_iface = pool_ifaces
                .get(&(p_name.to_string(), ns_name.clone(), n_name.to_string()))
                .copied();
            let fields: Vec<Json> = if let (Some(p), Some(pi)) = (pool, pool_iface) {
                pi.fields
                    .iter()
                    .map(|f| {
                        json!({
                            "name": f.name.as_str(),
                            "type": sdk_ty_to_template_json(
                                p,
                                &f.ty,
                                &iface_tp_names,
                                pi.self_param.as_str(),
                                &self_iface_json,
                            ),
                        })
                    })
                    .collect()
            } else {
                iface
                    .fields
                    .iter()
                    .map(|f| {
                        json!({
                            "name": f.name.as_str(),
                            "type": runtime_ty_json(linked, &f.ty),
                        })
                    })
                    .collect()
            };
            let mut methods: Vec<Json> = Vec::new();
            if let (Some(p), Some(pi)) = (pool, pool_iface) {
                for (method_idx, local_m) in iface.methods.iter().enumerate() {
                    let Some(pm) = pi.methods.iter().find(|m| m.function.name == local_m.name)
                    else {
                        continue;
                    };
                    if !pm.is_instance {
                        continue;
                    }
                    // Skip methods whose non-receiver parameters mention `Self`
                    // (not object-safe for dynamic virtual dispatch).
                    if pm
                        .function
                        .arguments
                        .iter()
                        .any(|a| sdk_ty_mentions_self(&a.ty, pi.self_param.as_str()))
                    {
                        continue;
                    }
                    let mut all_tps = iface_tp_names.clone();
                    for mp in &pm.function.generic_params {
                        all_tps.push(mp.to_string());
                    }
                    let method_may_wait = match interface_targets(linked, tid, &local_m.name) {
                        Some(targets) => targets
                            .into_iter()
                            .any(|f| waits.get(f.as_usize()).copied().unwrap_or(true)),
                        None => true,
                    };
                    let mut params_json = vec![json!({
                        "name": "self",
                        "type": self_iface_json,
                        "has_default": false,
                    })];
                    for arg in &pm.function.arguments {
                        params_json.push(json!({
                            "name": arg.name.as_str(),
                            "type": sdk_ty_to_template_json(
                                p,
                                &arg.ty,
                                &all_tps,
                                pi.self_param.as_str(),
                                &self_iface_json,
                            ),
                            "has_default": arg.default.is_some(),
                        }));
                    }
                    let ret_json = sdk_ty_to_template_json(
                        p,
                        &pm.function.return_type,
                        &all_tps,
                        pi.self_param.as_str(),
                        &self_iface_json,
                    );
                    let throws_json = match &pm.function.throws {
                        Some(t) => sdk_ty_to_template_json(
                            p,
                            t,
                            &all_tps,
                            pi.self_param.as_str(),
                            &self_iface_json,
                        ),
                        None => json!({"k": "unknown"}),
                    };
                    methods.push(json!({
                        "idx": method_idx,
                        "name": local_m.name.as_str(),
                        "may_wait": method_may_wait,
                        "type_params": all_tps,
                        "iface_arity": iface_tp_names.len(),
                        "params": params_json,
                        "returns": ret_json,
                        "throws": throws_json,
                    }));
                }
            } else {
                // Fallback when no SymbolPool is supplied (e.g. direct MIR tests):
                // derive method signatures from default bodies or concrete impl rules.
                for (method_idx, local_m) in iface.methods.iter().enumerate() {
                    let sig_fid = local_m.default.or_else(|| {
                        linked.impl_rules.iter().find_map(|(_, rule)| {
                            if rule.interface == tid
                                && rule.generic_arity == 0
                                && rule.interface_args.is_empty()
                            {
                                rule.methods
                                    .iter()
                                    .find(|(n, _)| n == &local_m.name)
                                    .map(|(_, f)| *f)
                            } else {
                                None
                            }
                        })
                    });
                    let Some(fid) = sig_fid else { continue };
                    let Some(sig) = &linked.func(fid).1.body.signature else {
                        continue;
                    };
                    if !iface_tp_names.is_empty() || !sig.type_param_names.is_empty() {
                        continue;
                    }
                    let method_may_wait = match interface_targets(linked, tid, &local_m.name) {
                        Some(targets) => targets
                            .into_iter()
                            .any(|f| waits.get(f.as_usize()).copied().unwrap_or(true)),
                        None => true,
                    };
                    let mut params_json = vec![json!({
                        "name": "self",
                        "type": self_iface_json,
                        "has_default": false,
                    })];
                    for (pi, pt) in sig.param_types.iter().enumerate().skip(1) {
                        let pname = sig
                            .param_names
                            .get(pi)
                            .map_or_else(|| format!("a{}", pi - 1), ToString::to_string);
                        params_json.push(json!({
                            "name": pname,
                            "type": template_json(linked, pt),
                            "has_default": false,
                        }));
                    }
                    methods.push(json!({
                        "idx": method_idx,
                        "name": local_m.name.as_str(),
                        "may_wait": method_may_wait,
                        "type_params": Vec::<String>::new(),
                        "iface_arity": 0usize,
                        "params": params_json,
                        "returns": template_json(linked, &sig.return_type),
                        "throws": template_json(linked, &sig.throws_type),
                    }));
                }
            }
            if fields.is_empty() && methods.is_empty() {
                return None;
            }
            Some(json!({
                "p": p_name,
                "ns": ns_name,
                "n": n_name,
                "type_params": iface_tp_names,
                "fields": fields,
                "methods": methods,
            }))
        })
        .collect();
    json!({
        "version": 2,
        "root_package": plan.root_package,
        "functions": functions,
        "generic_classes": generic_classes,
        "class_exports": class_exports,
        "interfaces": interfaces,
        "aliases": aliases,
        "not_exported": plan.not_exported.iter().map(|(n, r)| json!({"name": n, "reason": r})).collect::<Vec<_>>(),
        "coverage": {
            "rust_functions": plan.coverage["rust_functions"],
            "native": plan.coverage["native"],
            "unimplemented": plan.coverage["unimplemented"],
        },
    })
    .to_string()
}

const WHY_IMPL_PATTERN: &str =
    "a method of an implementation for a type that is not a class with its own type parameters";
const WHY_UNIMPLEMENTED: &str = "reaches a builtin the native runtime does not implement";

/// The first `rust function` the native runtime does not implement that a
/// function surely reaches through static calls (direct or transitive), if
/// any. A call through an interface or a function value is not followed:
/// the target is not known, so such a function stays exported.
struct UnimplementedReach<'l> {
    linked: &'l LinkedMirProgram,
    memo: HashMap<u32, Option<String>>,
    open: HashMap<u32, usize>,
    /// Functions this query finished without finding anything but whose
    /// answer leaned on an open function (a call cycle), with the lowest
    /// depth they leaned on. Settled to "nothing" when the whole query
    /// finds nothing; dropped otherwise.
    unsettled: HashMap<u32, usize>,
}

impl<'l> UnimplementedReach<'l> {
    fn new(linked: &'l LinkedMirProgram) -> Self {
        Self {
            linked,
            memo: HashMap::new(),
            open: HashMap::new(),
            unsettled: HashMap::new(),
        }
    }

    fn reach(&mut self, fid: FuncId) -> Option<String> {
        let (found, _) = self.walk(fid);
        let unsettled = std::mem::take(&mut self.unsettled);
        if found.is_none() {
            for raw in unsettled.into_keys() {
                self.memo.insert(raw, None);
            }
        }
        found
    }

    /// The answer, and the lowest depth of an open function it leaned on
    /// (`usize::MAX` for none).
    fn walk(&mut self, fid: FuncId) -> (Option<String>, usize) {
        let raw = fid.as_usize() as u32;
        if let Some(r) = self.memo.get(&raw) {
            return (r.clone(), usize::MAX);
        }
        if let Some(&depth) = self.open.get(&raw) {
            return (None, depth);
        }
        if let Some(&low) = self.unsettled.get(&raw) {
            return (None, low);
        }
        let linked = self.linked;
        let (pkg, lf) = linked.func(fid);
        let (found, low) = match &lf.body.kind {
            MirFunctionKind::Builtin {
                rust: Some(meta), ..
            } => (
                (!runs_natively(linked, *pkg, lf, meta).0).then(|| {
                    names_of(linked, fid).map_or_else(|| format!("#{raw}"), |(_, q, _)| q)
                }),
                usize::MAX,
            ),
            MirFunctionKind::Bytecode(body) => {
                let callees: Vec<FuncId> = body
                    .blocks
                    .iter()
                    .filter_map(|bb| match &bb.terminator {
                        Some(Terminator::Call {
                            callee: Operand::Constant(Constant::Function(f)),
                            ..
                        }) => Some(*f),
                        _ => None,
                    })
                    .collect();
                let depth = self.open.len();
                self.open.insert(raw, depth);
                let mut low = usize::MAX;
                let mut found = None;
                for f in callees {
                    let (r, l) = self.walk(f);
                    low = low.min(l);
                    if r.is_some() {
                        found = r;
                        break;
                    }
                }
                self.open.remove(&raw);
                // Leaning only on itself (or deeper) is no leaning.
                (found, if low >= depth { usize::MAX } else { low })
            }
            _ => (None, usize::MAX),
        };
        let settled = found.is_some() || low == usize::MAX;
        if settled {
            self.memo.insert(raw, found.clone());
        } else {
            self.unsettled.insert(raw, low);
        }
        (found, if settled { usize::MAX } else { low })
    }
}

/// How a `rust function` runs in a native program: the rule of
/// `classify_bep092_dispatch` in `baml_cranelift/src/reach.rs` (kept in
/// step by hand). `true`: it runs (a symbol of the runtime or of a
/// `lib<crate>.a`); `false`: calling it panics as an unimplemented builtin.
fn runs_natively(
    linked: &LinkedMirProgram,
    pkg: PackageIdx,
    lf: &baml_bcu::LocalFunc,
    meta: &baml_bcu::RustFnMeta,
) -> (bool, &'static str) {
    let crate_name = meta.crate_name.as_deref().or_else(|| {
        if let FuncKey::Method { class, .. } = &lf.key
            && let LocalTypeDecl::Class(cls) = &linked.type_def(*class).1.decl
        {
            cls.rust.as_ref().and_then(|r| r.crate_name.as_deref())
        } else {
            None
        }
    });
    match linked.package(pkg).kind {
        PackageKind::Ordinary => (true, "external crate"),
        PackageKind::Language(lang) => match crate_name.or_else(|| lang.default_rust_crate()) {
            Some("baml_runtime") => (false, "rust \"baml_runtime\" (not in the native runtime)"),
            Some(_) => (true, "external crate"),
            None => {
                let runtime_builtin = match lang {
                    baml_db::LangPackage::Reflect => match &lf.key {
                        FuncKey::Method { class, name } => {
                            let td = &linked.type_def(*class).1;
                            (td.namespace.is_empty()
                                && !matches!(
                                    (td.name.as_str(), name.as_str()),
                                    ("Class", "_new" | "_extends" | "builder")
                                        | ("Enum", "new")
                                        | ("Interface", "implementation")
                                        | ("Package", "_with_types")
                                )
                                && matches!(
                                    td.name.as_str(),
                                    "Type"
                                        | "Class"
                                        | "GenericClass"
                                        | "Enum"
                                        | "EnumVariant"
                                        | "Union"
                                        | "Literal"
                                        | "Array"
                                        | "Map"
                                        | "Interface"
                                        | "GenericInterface"
                                        | "Primitive"
                                        | "Function"
                                        | "Tuple"
                                        | "TypeAlias"
                                        | "Package"
                                ))
                                || (td.namespace.len() == 1
                                    && ((td.namespace[0].as_str() == "class"
                                        && td.name.as_str() == "Field")
                                        || (td.namespace[0].as_str() == "enum"
                                            && td.name.as_str() == "Value")))
                        }
                        FuncKey::Free(ln) => {
                            ln.namespace().is_empty()
                                && matches!(ln.name().as_str(), "signature" | "_render_cause")
                        }
                        _ => false,
                    },
                    baml_db::LangPackage::Trace | baml_db::LangPackage::Ast => true,
                    baml_db::LangPackage::Ai => match &lf.key {
                        FuncKey::Free(ln) => {
                            ln.namespace().len() == 1
                                && ln.namespace()[0].as_str() == "internal"
                                && matches!(
                                    ln.name().as_str(),
                                    "_sanitize_text" | "_sanitize_request_header"
                                )
                        }
                        _ => false,
                    },
                    _ => false,
                };
                if runtime_builtin {
                    (true, "runtime builtin")
                } else {
                    (false, "bare `rust function` of a language package")
                }
            }
        },
    }
}

fn coverage(linked: &LinkedMirProgram) -> Json {
    let mut total = 0usize;
    let mut native = 0usize;
    let mut by_reason: HashMap<&'static str, usize> = HashMap::new();
    let mut by_package: HashMap<String, (usize, usize)> = HashMap::new();
    let mut unimplemented: Vec<String> = Vec::new();
    let mut intrinsics = 0usize;
    for (raw, (pkg, lf)) in linked.funcs.iter().enumerate() {
        if !matches!(linked.package(*pkg).kind, PackageKind::Language(_)) {
            continue;
        }
        let MirFunctionKind::Builtin { rust, .. } = &lf.body.kind else {
            continue;
        };
        let Some(meta) = rust else {
            intrinsics += 1;
            continue;
        };
        total += 1;
        let (runs, why) = runs_natively(linked, *pkg, lf, meta);
        *by_reason.entry(why).or_default() += 1;
        let name = names_of(linked, FuncId::new(raw as u32))
            .map_or_else(|| format!("#{raw}"), |(_, q, _)| q);
        let top = name.split('.').take(2).collect::<Vec<_>>().join(".");
        let e = by_package.entry(top).or_default();
        if runs {
            native += 1;
            e.0 += 1;
        } else {
            e.1 += 1;
            unimplemented.push(name);
        }
    }
    unimplemented.sort();
    let mut packages: Vec<(String, (usize, usize))> = by_package.into_iter().collect();
    packages.sort();
    json!({
        "rust_functions": total,
        "native": native,
        "unimplemented": total - native,
        "by_reason": by_reason,
        "by_namespace": packages.iter().map(|(p, (n, u))| json!({"namespace": p, "native": n, "unimplemented": u})).collect::<Vec<_>>(),
        "builtin_intrinsics": intrinsics,
        "unimplemented_names": unimplemented,
    })
}

/// Computes a deterministic 64-bit FNV-1a digest for each defaulted parameter
/// of `fid` from its unoptimized MIR default-parameter prologue.
///
/// The MIR prologue lowers each defaulted parameter `p` into:
/// - `test = IsOmitted(param_local)` + `Branch(test, default_block, passed_block)`
/// - `passed_block`: `value_place = Take(param_local); goto next_block`
/// - `default_block .. next_block`: the lowered default expression
///
/// Stripping source spans and canonicalizing block IDs, temporary locals, and
/// symbol IDs makes the digest invariant to formatting/comments and compilation
/// ordering, while sensitive to any semantic change (constants, string spaces,
/// expressions, parameter references, or lambdas).
fn param_default_digests(linked: &LinkedMirProgram, fid: FuncId) -> Vec<Option<u64>> {
    let (_, lf) = linked.func(fid);
    let Some(sig) = &lf.body.signature else {
        return Vec::new();
    };
    if !sig.param_has_default.iter().any(|&d| d) {
        return Vec::new();
    }
    let mut digests = vec![None; sig.param_has_default.len()];
    let MirFunctionKind::Bytecode(body) = &lf.body.kind else {
        return digests;
    };

    let arity = lf.body.arity;
    let mut param_value_locals: HashMap<Local, usize> = HashMap::new();
    let mut cur = body.entry;
    let mut visited_prologues: HashSet<BlockId> = HashSet::new();

    while visited_prologues.insert(cur) {
        let Some(bb) = body.blocks.get(cur.0) else {
            break;
        };
        let Some(Terminator::Branch {
            condition: Operand::Copy(Place::Local(cond)) | Operand::Move(Place::Local(cond)),
            then_block,
            else_block,
            ..
        }) = &bb.terminator
        else {
            break;
        };
        let Some(param_local) = bb.statements.iter().rev().find_map(|st| match &st.kind {
            StatementKind::Assign {
                destination: Place::Local(dest),
                value: Rvalue::IsOmitted(Place::Local(param_local)),
            } if dest == cond => Some(*param_local),
            _ => None,
        }) else {
            break;
        };
        let Some(param_idx) = param_local.0.checked_sub(1) else {
            break;
        };
        if param_idx >= digests.len() {
            break;
        }
        let Some(passed_bb) = body.blocks.get(else_block.0) else {
            break;
        };
        let Some(Terminator::Goto { target: next_block }) = passed_bb.terminator else {
            break;
        };
        // Record the local holding this parameter's resolved value so later
        // parameter defaults that reference earlier parameters normalize to a
        // stable per-parameter identity.
        for st in &passed_bb.statements {
            if let StatementKind::Assign {
                destination,
                value: Rvalue::Take(Place::Local(taken)),
            } = &st.kind
                && *taken == param_local
                && let Some(base_local) = place_base_local(destination)
            {
                param_value_locals.insert(base_local, param_idx);
            }
        }

        let digest = hash_default_subgraph(
            linked,
            &lf.body,
            body,
            *then_block,
            next_block,
            arity,
            &param_value_locals,
        );
        digests[param_idx] = Some(digest);
        cur = next_block;
    }

    digests
}

fn place_base_local(place: &Place) -> Option<Local> {
    let mut cur = place;
    loop {
        match cur {
            Place::Local(l) | Place::Deref(baml_bcu::mir::CellId::Local(l)) => return Some(*l),
            Place::Field { base, .. } | Place::Index { base, .. } => cur = base,
            Place::Capture(_) | Place::Deref(_) => return None,
        }
    }
}

struct BlockSuccessorCollector {
    out: Vec<BlockId>,
}

impl MirVisitor<'_> for BlockSuccessorCollector {
    fn visit_block_ref(
        &mut self,
        block: &BlockId,
        _use: BlockUse,
    ) -> std::ops::ControlFlow<std::convert::Infallible> {
        self.out.push(*block);
        std::ops::ControlFlow::Continue(())
    }
}

struct DefaultSubgraphNormalizer<'a> {
    linked: &'a LinkedMirProgram,
    arity: usize,
    param_value_locals: &'a HashMap<Local, usize>,
    block_map: &'a HashMap<BlockId, usize>,
    local_map: HashMap<Local, Local>,
    func_map: HashMap<FuncId, u32>,
    type_map: HashMap<TypeDefId, u32>,
    global_map: HashMap<GlobalId, u32>,
    symbols: Vec<String>,
    lambdas: Vec<usize>,
}

impl MirVisitorMut for DefaultSubgraphNormalizer<'_> {
    fn visit_span(&mut self, span: &mut Option<baml_bcu::BcuSpan>) {
        *span = None;
    }

    fn visit_block_ref(&mut self, block: &mut BlockId, _use: BlockUse) {
        if let Some(&rank) = self.block_map.get(block) {
            *block = BlockId(rank);
        } else {
            *block = BlockId(usize::MAX);
        }
    }

    fn visit_local(&mut self, local: &mut Local, _use: LocalUse) {
        if local.0 <= self.arity {
            return;
        }
        if let Some(&param_idx) = self.param_value_locals.get(local) {
            *local = Local(self.arity + 1 + param_idx);
            return;
        }
        let next_rank = self.local_map.len();
        let canonical = *self
            .local_map
            .entry(*local)
            .or_insert_with(|| Local(self.arity * 2 + 1 + next_rank));
        *local = canonical;
    }

    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        let rank = if let Some(&existing) = self.func_map.get(id) {
            existing
        } else {
            let r = self.func_map.len() as u32;
            let sym = names_of(self.linked, *id).map_or_else(
                || format!("fn#{}", id.as_usize()),
                |(_, q, _)| format!("fn:{q}"),
            );
            self.symbols.push(sym);
            self.func_map.insert(*id, r);
            r
        };
        *id = FuncId::new(rank);
    }

    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        let rank = if let Some(&existing) = self.type_map.get(id) {
            existing
        } else {
            let r = self.type_map.len() as u32;
            self.symbols
                .push(format!("ty:{}", type_path(self.linked, *id)));
            self.type_map.insert(*id, r);
            r
        };
        *id = TypeDefId::new(rank);
    }

    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        let rank = if let Some(&existing) = self.global_map.get(id) {
            existing
        } else {
            let r = self.global_map.len() as u32;
            let (pkg, lg) = self.linked.global(*id);
            let pkg_name = self.linked.package(*pkg).display_name.as_str();
            let sym = format!(
                "global:{pkg_name}.{}",
                local_path(&lg.namespace, lg.name.as_str())
            );
            self.symbols.push(sym);
            self.global_map.insert(*id, r);
            r
        };
        *id = GlobalId::new(rank);
    }

    fn visit_lambda_ref(&mut self, index: &mut usize) {
        if !self.lambdas.contains(index) {
            self.lambdas.push(*index);
        }
    }
}

fn fnv1a_update(hash: &mut u64, bytes: &[u8]) {
    const PRIME: u64 = 0x0100_0000_01b3;
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(PRIME);
    }
}

fn hash_default_subgraph(
    linked: &LinkedMirProgram,
    func: &baml_bcu::mir::MirFunction,
    body: &baml_bcu::mir::MirFunctionBody,
    start: BlockId,
    stop: BlockId,
    arity: usize,
    param_value_locals: &HashMap<Local, usize>,
) -> u64 {
    let mut order: Vec<BlockId> = Vec::new();
    let mut block_map: HashMap<BlockId, usize> = HashMap::new();
    let mut queue: VecDeque<BlockId> = VecDeque::new();
    if start != stop {
        block_map.insert(start, 0);
        order.push(start);
        queue.push_back(start);
    }
    while let Some(bid) = queue.pop_front() {
        let Some(bb) = body.blocks.get(bid.0) else {
            continue;
        };
        let mut collector = BlockSuccessorCollector { out: Vec::new() };
        let _ = collector.visit_block(bb);
        for succ in collector.out {
            if succ != stop && !block_map.contains_key(&succ) {
                let rank = order.len();
                block_map.insert(succ, rank);
                order.push(succ);
                queue.push_back(succ);
            }
        }
    }

    let mut norm = DefaultSubgraphNormalizer {
        linked,
        arity,
        param_value_locals,
        block_map: &block_map,
        local_map: HashMap::new(),
        func_map: HashMap::new(),
        type_map: HashMap::new(),
        global_map: HashMap::new(),
        symbols: Vec::new(),
        lambdas: Vec::new(),
    };

    let mut blocks: Vec<BasicBlock> = Vec::with_capacity(order.len());
    for (rank, bid) in order.iter().enumerate() {
        if let Some(bb) = body.blocks.get(bid.0) {
            let mut cloned = bb.clone();
            cloned.id = BlockId(rank);
            norm.visit_block(&mut cloned);
            blocks.push(cloned);
        }
    }

    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a_update(&mut hash, b"baml_default_v1:");
    for bb in &blocks {
        let repr = format!("{bb:?}");
        fnv1a_update(&mut hash, repr.as_bytes());
        fnv1a_update(&mut hash, b"\n");
    }
    for sym in &norm.symbols {
        fnv1a_update(&mut hash, sym.as_bytes());
        fnv1a_update(&mut hash, b"\0");
    }
    let mut lambda_idx = 0;
    while lambda_idx < norm.lambdas.len() {
        let li = norm.lambdas[lambda_idx];
        lambda_idx += 1;
        if let Some(lambda_fn) = func.lambdas.get(li)
            && let MirFunctionKind::Bytecode(lbody) = &lambda_fn.kind
        {
            let empty_param_vals = HashMap::new();
            let lhash = hash_default_subgraph(
                linked,
                lambda_fn,
                lbody,
                lbody.entry,
                BlockId(usize::MAX),
                lambda_fn.arity,
                &empty_param_vals,
            );
            fnv1a_update(&mut hash, b"lambda:");
            fnv1a_update(&mut hash, &lhash.to_le_bytes());
        }
    }
    hash
}
