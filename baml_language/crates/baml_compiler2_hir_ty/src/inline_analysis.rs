//! BEP-105 static analysis for `inline function`s:
//! - Declaration validity (forbidding `inline` on interface methods, `implements`
//!   methods, `rust function`, `builtin function`, LLM functions, and trace hooks).
//! - Intra-package `inline` call graph construction, cycle detection (forbidding
//!   direct or mutual recursion among `inline` functions), and topological order
//!   for pre-flattening `inline -> inline` chains.
//! - Automatic `uses_call_site: bool` propagation across local and cross-package
//!   `inline` functions (scanning bodies, default parameters, and nested lambdas).
//! - Bare value capture check for call-site-sensitive `inline` functions, with
//!   synthesized closure suggestions.

use baml_base::{SourceFile, SourceRoot};
use baml_compiler2_ast::{BuiltinKind, Expr, ExprBody, ExprId};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody, body, body_source_map, function_body},
    item_data::{
        MethodOwner, file_classes, file_enums, file_functions, file_lets, function_data,
        function_llm_meta, function_source_map, function_trace_hook, method_owner,
    },
    loc::{DeclRef, FunctionLoc},
};
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::TextRange;

use crate::{
    diagnostics::TirTypeError,
    extern_loc::{FunctionRef, extern_function_row},
    infer::{MemberResolution, MethodCallee, Receiver, infer_body},
};

/// Returns `Some(reason)` if `function` is marked `inline` on a disallowed target.
pub fn inline_target_violation<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<String> {
    if !function_data(db, function).is_inline {
        return None;
    }
    match method_owner(db, function) {
        Some(MethodOwner::Interface(_)) => {
            return Some(
                "`inline` is not allowed on `interface` methods (interface calls dispatch dynamically)"
                    .to_string(),
            );
        }
        Some(MethodOwner::Impl(_)) => {
            return Some("`inline` is not allowed on `implements` block methods".to_string());
        }
        Some(MethodOwner::Class(_)) | None => {}
    }
    match function_body(db, function).as_ref() {
        FunctionBody::Builtin(BuiltinKind::Vm | BuiltinKind::Io) => {
            return Some("`inline` is not allowed on `rust function` declarations".to_string());
        }
        FunctionBody::Builtin(_) => {
            return Some("`inline` is not allowed on `builtin function` declarations".to_string());
        }
        FunctionBody::Expr(_) | FunctionBody::Missing => {}
    }
    if function_llm_meta(db, function).is_some() {
        return Some("`inline` is not allowed on LLM (`client` + `prompt`) functions".to_string());
    }
    if function_trace_hook(db, function).is_some() {
        return Some("`inline` is not allowed on trace-hooked functions".to_string());
    }
    if function_data(db, function).trust_me_bro.is_some()
        && function.file(db).source_root(db).kind(db) != baml_base::SourceRootKind::Stdlib
    {
        return Some(
            "`inline` is only allowed on `//baml:trust_me_bro` functions in the standard library"
                .to_string(),
        );
    }
    None
}

/// Whether `func` is a valid `inline function`.
pub fn function_is_inline<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> bool {
    match func {
        DeclRef::Source(loc) => {
            function_data(db, loc).is_inline && inline_target_violation(db, loc).is_none()
        }
        DeclRef::External(ext) => extern_function_row(db, ext).inline.is_some(),
    }
}

/// Whether `func` is a call-site-sensitive `inline function` (`uses_call_site == true`).
pub fn function_uses_call_site<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> bool {
    match func {
        DeclRef::Source(loc) => {
            if !function_data(db, loc).is_inline || inline_target_violation(db, loc).is_some() {
                return false;
            }
            let root = loc.file(db).source_root(db);
            package_inline_analysis(db, root)
                .uses_call_site
                .contains(&loc)
        }
        DeclRef::External(ext) => extern_function_row(db, ext)
            .inline
            .is_some_and(|i| i.uses_call_site),
    }
}

/// Returns `true` iff `func` is a valid `inline` function that captures the
/// caller's `reflect.Package` (via `site_package()` in `reflect.Package.current()`
/// or transitively through another `inline` call).
pub fn function_uses_package_token<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> bool {
    match func {
        DeclRef::Source(loc) => {
            if !function_data(db, loc).is_inline || inline_target_violation(db, loc).is_some() {
                return false;
            }
            let pkg_root = loc.file(db).source_root(db);
            package_inline_analysis(db, pkg_root)
                .uses_package
                .contains(&loc)
        }
        DeclRef::External(ext) => extern_function_row(db, ext)
            .inline
            .is_some_and(|i| i.uses_package),
    }
}

/// Exported `inline function` source locations for `root` in the exact
/// deterministic row order used by `.bmeta` (`rows.functions`, then
/// `rows.types` class `methods`).
pub fn exported_inline_functions_in_row_order(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> Vec<FunctionLoc<'_>> {
    let iface = crate::package_interface::package_interface(db, root);
    let pkg_items = baml_compiler2_hir::package::package_items(db, root);
    let mut exported = Vec::new();
    for (ns, funcs) in &iface.functions {
        for (name, exp_fn) in funcs {
            if exp_fn.inline.is_some()
                && let Some(baml_compiler2_hir::contributions::Definition::Function(loc)) =
                    pkg_items.lookup_value(ns, name)
            {
                exported.push(loc);
            }
        }
    }
    for (ns, types) in &iface.types {
        for (name, exp_ty) in types {
            if let baml_bcu::ExportedType::Class { methods, .. } = exp_ty
                && let Some(baml_compiler2_hir::contributions::Definition::Class(class_loc)) =
                    pkg_items.lookup_type(ns, name)
            {
                let cdata = baml_compiler2_hir::item_data::class_data(db, class_loc);
                for exp_m in methods {
                    if exp_m.inline.is_some()
                        && let Some(&m_loc) = cdata
                            .methods
                            .iter()
                            .find(|&&m| function_data(db, m).name == exp_m.name)
                    {
                        exported.push(m_loc);
                    }
                }
            }
        }
    }
    exported
}

/// Look up the owning `SourceRoot` and `ExportedInline` metadata row for a
/// foreign (source or `.bmeta`-mounted) `inline function`.
pub fn lookup_exported_inline<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func_ref: FunctionRef<'db>,
) -> Option<(SourceRoot, baml_bcu::ExportedInline)> {
    match func_ref {
        DeclRef::Source(func_loc) => {
            let dep_root = func_loc.file(db).source_root(db);
            let dep_meta = crate::package_interface::export_interface_ref(db, dep_root);
            let fdata = function_data(db, func_loc);
            let pkg_info = baml_compiler2_hir::file_package::file_package(db, func_loc.file(db));
            let exp_inline = match method_owner(db, func_loc) {
                None => dep_meta
                    .rows
                    .functions
                    .get(&pkg_info.namespace_path)
                    .and_then(|ns| ns.get(&fdata.name))
                    .and_then(|f| f.inline),
                Some(MethodOwner::Class(class_loc)) => {
                    let cdata = baml_compiler2_hir::item_data::class_data(db, class_loc);
                    let class_ns =
                        baml_compiler2_hir::file_package::file_package(db, class_loc.file(db))
                            .namespace_path;
                    dep_meta
                        .rows
                        .types
                        .get(&class_ns)
                        .and_then(|ns| ns.get(&cdata.name))
                        .and_then(|ty| match ty {
                            baml_bcu::ExportedType::Class { methods, .. } => methods
                                .iter()
                                .find(|m| m.name == fdata.name)
                                .and_then(|m| m.inline),
                            _ => None,
                        })
                }
                _ => None,
            }?;
            Some((dep_root, exp_inline))
        }
        DeclRef::External(ext_fn) => {
            let dep_root = ext_fn.package(db);
            let row = extern_function_row(db, ext_fn);
            let exp_inline = row.inline?;
            Some((dep_root, exp_inline))
        }
    }
}

/// Per-package `inline function` analysis result.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct PackageInlineAnalysis<'db> {
    /// Valid local `inline` functions in callee-before-caller topological order
    /// (excluding functions that participate in a cycle; cyclic members follow
    /// in deterministic source order).
    pub topo_order: Vec<FunctionLoc<'db>>,
    /// Local `inline` functions that read a site token directly or transitively
    /// through another `inline` call.
    pub uses_call_site: FxHashSet<FunctionLoc<'db>>,
    /// Local `inline` functions that capture the caller's `reflect.Package`
    /// directly (`site_package()`) or transitively through another `inline` call.
    pub uses_package: FxHashSet<FunctionLoc<'db>>,
    /// Recursion cycles detected in the intra-package `inline` call graph:
    /// each entry is the canonical list of functions forming the cycle (without
    /// repeating the first element at the end).
    pub cycles: Vec<Vec<FunctionLoc<'db>>>,
}

/// Compute the intra-package `inline` call graph, recursion cycles, topological
/// order, and `uses_call_site` set for `root`.
#[salsa::tracked(returns(ref))]
pub fn package_inline_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> PackageInlineAnalysis<'db> {
    let mut inline_funcs: Vec<FunctionLoc<'db>> = Vec::new();
    for &file in root.files(db) {
        for &func in file_functions(db, file) {
            if function_data(db, func).is_inline && inline_target_violation(db, func).is_none() {
                inline_funcs.push(func);
            }
        }
    }
    if inline_funcs.is_empty() {
        return PackageInlineAnalysis {
            topo_order: Vec::new(),
            uses_call_site: FxHashSet::default(),
            uses_package: FxHashSet::default(),
            cycles: Vec::new(),
        };
    }

    let index_of: FxHashMap<FunctionLoc<'db>, usize> = inline_funcs
        .iter()
        .enumerate()
        .map(|(idx, &f)| (f, idx))
        .collect();
    let n = inline_funcs.len();

    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut uses_site: Vec<bool> = vec![false; n];
    let mut uses_pkg: Vec<bool> = vec![false; n];

    for (idx, &func) in inline_funcs.iter().enumerate() {
        let mut seen_callees: FxHashSet<usize> = FxHashSet::default();
        let is_trust_me_bro = function_data(db, func).trust_me_bro.is_some();
        for owner in [
            BodyOwnerId::Function(func),
            BodyOwnerId::ParameterDefaults(func),
        ] {
            let owner_body = body(db, owner);
            let Some(expr_body) = owner_body.expr_body() else {
                continue;
            };
            if is_trust_me_bro
                && matches!(owner, BodyOwnerId::Function(_))
                && trust_me_bro_uses_site_package(expr_body)
            {
                uses_site[idx] = true;
                uses_pkg[idx] = true;
                continue;
            }
            // Check for direct `Expr::SiteToken(_)` anywhere in the body or its
            // nested lambdas (all live in the same `ExprBody::exprs` arena).
            for (_, e) in expr_body.exprs.iter() {
                if matches!(e, Expr::SiteToken(_)) {
                    uses_site[idx] = true;
                }
            }
            let infer = infer_body(db, owner);
            let direct_callees = collect_direct_call_callees(expr_body);
            // Walk member resolutions in deterministic ExprId order.
            let mut expr_ids: Vec<ExprId> = infer.member_resolutions.keys().copied().collect();
            expr_ids.sort_by_key(|id| id.into_raw());
            for expr_id in expr_ids {
                if !direct_callees.contains(&expr_id) {
                    continue;
                }
                let Some(callee_ref) =
                    resolved_inline_candidate(&infer.member_resolutions[&expr_id])
                else {
                    continue;
                };
                match callee_ref {
                    DeclRef::Source(callee_loc) => {
                        if let Some(&callee_idx) = index_of.get(&callee_loc) {
                            if seen_callees.insert(callee_idx) {
                                edges[idx].push(callee_idx);
                            }
                        } else {
                            if function_uses_call_site(db, callee_ref) {
                                uses_site[idx] = true;
                            }
                            if function_uses_package_token(db, callee_ref) {
                                uses_pkg[idx] = true;
                            }
                        }
                    }
                    DeclRef::External(_) => {
                        if function_uses_call_site(db, callee_ref) {
                            uses_site[idx] = true;
                        }
                        if function_uses_package_token(db, callee_ref) {
                            uses_pkg[idx] = true;
                        }
                    }
                }
            }
        }
    }

    // Cycle detection (DFS 3-color) + callee-first post-order topological sort.
    let mut dfs_state = InlineCycleDfs {
        edges: &edges,
        inline_funcs: &inline_funcs,
        color: vec![DfsColor::White; n],
        stack: Vec::new(),
        topo_indices: Vec::new(),
        cycles: Vec::new(),
        reported_cycles: FxHashSet::default(),
    };
    for i in 0..n {
        if dfs_state.color[i] == DfsColor::White {
            dfs_state.visit(i);
        }
    }
    let topo_indices = dfs_state.topo_indices;
    let cycles = dfs_state.cycles;

    // Propagate `uses_call_site` and `uses_package` to fixpoint.
    let mut changed = true;
    while changed {
        changed = false;
        for u in 0..n {
            if !uses_site[u] && edges[u].iter().any(|&v| uses_site[v]) {
                uses_site[u] = true;
                changed = true;
            }
            if !uses_pkg[u] && edges[u].iter().any(|&v| uses_pkg[v]) {
                uses_pkg[u] = true;
                changed = true;
            }
        }
    }

    let topo_order = topo_indices.into_iter().map(|i| inline_funcs[i]).collect();
    let uses_call_site = uses_site
        .into_iter()
        .enumerate()
        .filter_map(|(i, yes)| yes.then_some(inline_funcs[i]))
        .collect();
    let uses_package = uses_pkg
        .into_iter()
        .enumerate()
        .filter_map(|(i, yes)| yes.then_some(inline_funcs[i]))
        .collect();

    PackageInlineAnalysis {
        topo_order,
        uses_call_site,
        uses_package,
        cycles,
    }
}

/// Collect all BEP-105 diagnostics for `file`:
/// - `E0200` invalid `inline` target
/// - `E0201` recursive `inline` cycle
/// - `E0202` bare value capture of call-site-sensitive `inline` function
pub fn file_inline_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> Vec<(TirTypeError, TextRange)> {
    let mut out = Vec::new();
    let root = file.source_root(db);

    // 1. Declaration validity (E0200).
    for &func in file_functions(db, file) {
        let data = function_data(db, func);
        if data.is_inline
            && let Some(reason) = inline_target_violation(db, func)
        {
            let span = function_source_map(db, func).name_span;
            out.push((
                TirTypeError::InvalidInlineTarget {
                    name: data.name.clone(),
                    reason,
                },
                span,
            ));
        }
    }

    // 2. Recursion cycles anchored in this file (E0201).
    let analysis = package_inline_analysis(db, root);
    for cycle_locs in &analysis.cycles {
        if let Some(&anchor) = cycle_locs.first()
            && anchor.file(db) == file
        {
            let span = function_source_map(db, anchor).name_span;
            let mut cycle: Vec<baml_base::Name> = cycle_locs
                .iter()
                .map(|&loc| function_data(db, loc).name.clone())
                .collect();
            if let Some(first) = cycle.first().cloned() {
                cycle.push(first);
            }
            out.push((TirTypeError::RecursiveInlineFunction { cycle }, span));
        }
    }

    // 3. Bare value capture of call-site-sensitive `inline` functions (E0202).
    let mut owners: Vec<BodyOwnerId<'db>> = Vec::new();
    for &func in file_functions(db, file) {
        owners.push(BodyOwnerId::Function(func));
        owners.push(BodyOwnerId::ParameterDefaults(func));
    }
    for &let_loc in file_lets(db, file) {
        owners.push(BodyOwnerId::Let(let_loc));
    }
    for &class_loc in file_classes(db, file) {
        owners.push(BodyOwnerId::ClassTags(class_loc));
    }
    for &enum_loc in file_enums(db, file) {
        owners.push(BodyOwnerId::EnumTags(enum_loc));
    }

    for owner in owners {
        let owner_body = body(db, owner);
        let Some(expr_body) = owner_body.expr_body() else {
            continue;
        };
        let Some(source_map) = body_source_map(db, owner) else {
            continue;
        };
        let infer = infer_body(db, owner);
        let direct_callees = collect_direct_call_callees(expr_body);
        let generic_apply_parents = collect_generic_apply_parents(expr_body);

        let mut expr_ids: Vec<ExprId> = infer.member_resolutions.keys().copied().collect();
        expr_ids.sort_by_key(|id| id.into_raw());
        for expr_id in expr_ids {
            if direct_callees.contains(&expr_id) {
                continue;
            }
            let (func, is_bound_method) = match &infer.member_resolutions[&expr_id] {
                MemberResolution::Free { func } => (*func, false),
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(func),
                    receiver,
                } => (*func, matches!(receiver, Receiver::Bound)),
                _ => continue,
            };
            if !function_uses_call_site(db, func) {
                continue;
            }
            let ref_expr = generic_apply_parents
                .get(&expr_id)
                .copied()
                .unwrap_or(expr_id);
            let span = source_map.expr_span(ref_expr);
            let reference = expr_body.display_expr(ref_expr);
            let closure_hint = synthesize_closure_hint(db, func, &reference, is_bound_method);
            out.push((
                TirTypeError::CallSiteInlineFunctionValue {
                    name: reference,
                    closure_hint,
                },
                span,
            ));
        }
    }

    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DfsColor {
    White,
    Gray,
    Black,
}

struct InlineCycleDfs<'a, 'db> {
    edges: &'a [Vec<usize>],
    inline_funcs: &'a [FunctionLoc<'db>],
    color: Vec<DfsColor>,
    stack: Vec<usize>,
    topo_indices: Vec<usize>,
    cycles: Vec<Vec<FunctionLoc<'db>>>,
    reported_cycles: FxHashSet<Vec<usize>>,
}

impl<'db> InlineCycleDfs<'_, 'db> {
    fn visit(&mut self, u: usize) {
        self.color[u] = DfsColor::Gray;
        self.stack.push(u);
        for &v in &self.edges[u] {
            match self.color[v] {
                DfsColor::White => self.visit(v),
                DfsColor::Gray => {
                    if let Some(pos) = self.stack.iter().position(|&x| x == v) {
                        let cycle_nodes = &self.stack[pos..];
                        let min_pos = cycle_nodes
                            .iter()
                            .enumerate()
                            .min_by_key(|&(_, &node)| node)
                            .map_or(0, |(i, _)| i);
                        let mut canon: Vec<usize> = Vec::with_capacity(cycle_nodes.len());
                        canon.extend_from_slice(&cycle_nodes[min_pos..]);
                        canon.extend_from_slice(&cycle_nodes[..min_pos]);
                        if self.reported_cycles.insert(canon.clone()) {
                            let locs: Vec<FunctionLoc<'db>> =
                                canon.iter().map(|&i| self.inline_funcs[i]).collect();
                            self.cycles.push(locs);
                        }
                    }
                }
                DfsColor::Black => {}
            }
        }
        self.stack.pop();
        self.color[u] = DfsColor::Black;
        self.topo_indices.push(u);
    }
}

/// Expressions that sit directly in the `callee` position of an `Expr::Call`,
/// `Expr::OptionalCall`, or custom tagged template `` tag`...` `` (including
/// the `base` of a called `Expr::GenericApply`).
fn collect_direct_call_callees(body: &ExprBody) -> FxHashSet<ExprId> {
    let mut callees = FxHashSet::default();
    for (_, expr) in body.exprs.iter() {
        let callee = match expr {
            Expr::Call { callee, .. }
            | Expr::OptionalCall { callee, .. }
            | Expr::Template {
                tag: baml_compiler2_ast::TemplateTag::Custom { tag: callee, .. },
                ..
            } => *callee,
            _ => continue,
        };
        callees.insert(callee);
        if let Expr::GenericApply { base, .. } = &body.exprs[callee] {
            callees.insert(*base);
        }
    }
    callees
}

/// Maps `base` -> enclosing `GenericApply` expr id so bare `foo<int>` reports on
/// the whole `foo<int>` expression rather than just `foo`.
fn collect_generic_apply_parents(body: &ExprBody) -> FxHashMap<ExprId, ExprId> {
    let mut map = FxHashMap::default();
    for (id, expr) in body.exprs.iter() {
        if let Expr::GenericApply { base, .. } = expr {
            map.insert(*base, id);
        }
    }
    map
}

fn resolved_inline_candidate<'db>(res: &MemberResolution<'db>) -> Option<FunctionRef<'db>> {
    match res {
        MemberResolution::Free { func } => Some(*func),
        MemberResolution::Method {
            callee: MethodCallee::Inherent(func),
            ..
        } => Some(*func),
        _ => None,
    }
}

/// Synthesize a BAML closure suggestion like `(data) -> { log.info(data) }`
/// matching the callee's parameter names (skipping `self` on bound methods and
/// omitting optional parameters that can be defaulted).
fn synthesize_closure_hint<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
    reference: &str,
    is_bound_method: bool,
) -> String {
    let params: Vec<(String, bool)> = match func {
        DeclRef::Source(loc) => {
            let data = function_data(db, loc);
            data.params
                .iter()
                .enumerate()
                .filter(|(i, p)| !(is_bound_method && *i == 0 && p.name.as_str() == "self"))
                .map(|(_, p)| (p.name.as_str().to_string(), p.has_default))
                .collect()
        }
        DeclRef::External(ext) => {
            let row = extern_function_row(db, ext);
            row.params
                .iter()
                .enumerate()
                .filter(|(i, p)| {
                    !(is_bound_method
                        && *i == 0
                        && p.name.as_ref().is_some_and(|n| n.as_str() == "self"))
                })
                .map(|(i, p)| {
                    let name = p
                        .name
                        .as_ref()
                        .map_or_else(|| format!("arg{i}"), |n| n.as_str().to_string());
                    (name, p.is_optional())
                })
                .collect()
        }
    };
    // Avoid shadowing the callee or receiver root identifier in `reference`.
    let root_ident = reference
        .split(['.', '<'])
        .next()
        .unwrap_or_default()
        .trim();
    let mut used_names: FxHashSet<String> = FxHashSet::default();
    if !root_ident.is_empty() {
        used_names.insert(root_ident.to_owned());
    }
    let required_or_all: Vec<String> = params
        .iter()
        .filter(|(_, opt)| !*opt)
        .map(|(n, _)| {
            if used_names.insert(n.clone()) {
                n.clone()
            } else {
                let mut candidate = format!("{n}_arg");
                let mut idx = 1usize;
                while !used_names.insert(candidate.clone()) {
                    candidate = format!("{n}_arg{idx}");
                    idx += 1;
                }
                candidate
            }
        })
        .collect();
    let param_list = required_or_all.join(", ");
    let arg_list = required_or_all.join(", ");
    format!("({param_list}) -> {{ {reference}({arg_list}) }}")
}

/// Returns `true` iff a `//baml:trust_me_bro` body's inline MIR text invokes
/// `site_package()` (outside line comments).
fn trust_me_bro_uses_site_package(expr_body: &ExprBody) -> bool {
    let Some(root) = expr_body.root_expr else {
        return false;
    };
    let Expr::Block {
        stmts,
        tail_expr: Some(tail),
        ..
    } = &expr_body.exprs[root]
    else {
        return false;
    };
    if !stmts.is_empty() {
        return false;
    }
    let mir_text: String = match &expr_body.exprs[*tail] {
        Expr::Literal(baml_compiler2_ast::Literal::String(s)) => s.clone(),
        Expr::Template {
            tag: baml_compiler2_ast::TemplateTag::Default { .. },
            segments,
        } => {
            let mut out = String::new();
            for seg in segments {
                match seg {
                    baml_compiler2_ast::TemplateSegment::Text(t) => out.push_str(t),
                    _ => return false,
                }
            }
            out
        }
        _ => return false,
    };
    for line in mir_text.lines() {
        let code = line.split("//").next().unwrap_or(line);
        let bytes = code.as_bytes();
        let needle = b"site_package";
        let mut pos = 0;
        while let Some(idx) = code[pos..].find("site_package") {
            let start = pos + idx;
            let end = start + needle.len();
            let before_ok = start == 0
                || !(bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            let after_rest = code[end..].trim_start();
            if before_ok && after_rest.starts_with('(') {
                return true;
            }
            pos = end;
        }
    }
    false
}
