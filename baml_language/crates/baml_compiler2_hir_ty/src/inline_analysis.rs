//! BEP-105 static analysis for `inline function`s:
//! - Declaration validity (forbidding `inline` on interface methods, `implements`
//!   methods, `rust function`, `builtin function`, and trace hooks).
//! - Intra-package `inline` call graph construction, cycle detection (forbidding
//!   direct or mutual recursion among `inline` functions), and topological order
//!   for pre-flattening `inline -> inline` chains.
//! - Automatic `uses_call_site: bool` propagation across local and cross-package
//!   `inline` functions (scanning bodies, default parameters, and nested lambdas).
//! - Bare value capture check for call-site-sensitive `inline` functions, with
//!   synthesized closure suggestions.

use baml_base::{SourceFile, SourceRoot, SourceRootKind};
use baml_bcu::ExportedType;
use baml_compiler2_ast::{
    BuiltinKind, Expr, ExprBody, ExprId, Literal, SiteToken, TemplateSegment, TemplateTag,
};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody, body, body_source_map, function_body},
    contributions::Definition,
    file_package::file_package,
    item_data::{
        MethodOwner, class_data, file_classes, file_enums, file_functions, file_lets,
        file_tagged_functions, function_data, function_source_map, function_trace_hook,
        method_owner,
    },
    loc::{DeclRef, FunctionLoc},
};
use indexmap::IndexSet;
use rustc_hash::{FxBuildHasher, FxHashSet};
use text_size::TextRange;

use crate::{
    callable::callable_signature,
    diagnostics::TirTypeError,
    extern_loc::{FunctionRef, extern_function_row},
    infer::{InferenceResult, MemberResolution, Receiver, infer_body},
    package_interface::{export_interface_ref, package_interface},
};

type FxIndexSet<T> = IndexSet<T, FxBuildHasher>;

/// Why `function`, marked `inline`, may not be. `None` when it may be, or is
/// not marked.
pub fn inline_target_violation<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Option<&'static str> {
    let data = function_data(db, function);
    if !data.is_inline {
        return None;
    }
    match method_owner(db, function) {
        Some(MethodOwner::Interface(_)) => {
            return Some(
                "`inline` is not allowed on `interface` methods (interface calls dispatch dynamically)",
            );
        }
        Some(MethodOwner::Impl(_)) => {
            return Some("`inline` is not allowed on `implements` block methods");
        }
        Some(MethodOwner::Class(_)) | None => {}
    }
    match function_body(db, function).as_ref() {
        FunctionBody::Builtin(BuiltinKind::Vm | BuiltinKind::Io) => {
            return Some("`inline` is not allowed on `rust function` declarations");
        }
        FunctionBody::Builtin(_) => {
            return Some("`inline` is not allowed on `builtin function` declarations");
        }
        FunctionBody::Expr(_) | FunctionBody::Missing => {}
    }
    if function_trace_hook(db, function).is_some() {
        return Some("`inline` is not allowed on trace-hooked functions");
    }
    if data.trust_me_bro.is_some()
        && function.file(db).source_root(db).kind(db) != SourceRootKind::Stdlib
    {
        return Some(
            "`inline` is only allowed on `//baml:trust_me_bro` functions in the standard library",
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
        // The validity test comes first because the analysis asks this of the
        // functions it does not itself cover, in its own package too.
        DeclRef::Source(loc) => {
            function_is_inline(db, func)
                && package_inline_analysis(db, loc.file(db).source_root(db))
                    .uses_call_site
                    .contains(&loc)
        }
        DeclRef::External(ext) => extern_function_row(db, ext)
            .inline
            .is_some_and(|inline| inline.uses_call_site),
    }
}

/// Exported `inline function` source locations for `root` in the exact
/// deterministic row order used by `.bmeta` (`rows.functions`, then
/// `rows.types` class `methods`).
pub fn exported_inline_functions_in_row_order(
    db: &dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> Vec<FunctionLoc<'_>> {
    let interface = package_interface(db, root);
    let items = baml_compiler2_hir::package::package_items(db, root);
    let mut exported = Vec::new();
    for (namespace, functions) in &interface.functions {
        for (name, row) in functions {
            if row.inline.is_some()
                && let Some(Definition::Function(function)) = items.lookup_value(namespace, name)
            {
                exported.push(function);
            }
        }
    }
    for (namespace, types) in &interface.types {
        for (name, row) in types {
            if let ExportedType::Class { methods, .. } = row
                && let Some(Definition::Class(class)) = items.lookup_type(namespace, name)
            {
                let declared = &class_data(db, class).methods;
                exported.extend(
                    methods
                        .iter()
                        .filter(|row| row.inline.is_some())
                        .filter_map(|row| {
                            declared
                                .iter()
                                .copied()
                                .find(|&method| function_data(db, method).name == row.name)
                        }),
                );
            }
        }
    }
    exported
}

/// Look up the owning `SourceRoot` and `ExportedInline` metadata row for a
/// foreign (source or `.bmeta`-mounted) `inline function`.
pub fn lookup_exported_inline<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> Option<(SourceRoot, baml_bcu::ExportedInline)> {
    match func {
        // The EXPORTED rows, not the package interface: only the export
        // numbers the bodies.
        DeclRef::Source(function) => {
            let package = file_package(db, function.file(db));
            let rows = &export_interface_ref(db, package.root).rows;
            let name = &function_data(db, function).name;
            let row = match method_owner(db, function) {
                None => rows.lookup_function(&package.namespace_path, name)?,
                Some(MethodOwner::Class(class)) => {
                    let class = &class_data(db, class).name;
                    let ExportedType::Class { methods, .. } =
                        rows.lookup_type(&package.namespace_path, class)?
                    else {
                        return None;
                    };
                    methods.iter().find(|method| method.name == *name)?
                }
                Some(MethodOwner::Interface(_) | MethodOwner::Impl(_)) => return None,
            };
            Some((package.root, row.inline?))
        }
        DeclRef::External(function) => Some((
            function.package(db),
            extern_function_row(db, function).inline?,
        )),
    }
}

/// Per-package `inline function` analysis result.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct PackageInlineAnalysis<'db> {
    /// Every valid local `inline` function, callee before caller. Around a
    /// cycle no such order exists; its members still appear, in a
    /// deterministic one.
    pub topo_order: Vec<FunctionLoc<'db>>,
    /// Local `inline` functions that read a site token directly or transitively
    /// through another `inline` call.
    pub uses_call_site: FxHashSet<FunctionLoc<'db>>,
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
    // A function's position here is its node in the call graph.
    let functions: FxIndexSet<FunctionLoc<'db>> = root
        .files(db)
        .iter()
        .flat_map(|&file| file_functions(db, file).iter().copied())
        .filter(|&function| function_is_inline(db, DeclRef::Source(function)))
        .collect();
    let mut callees: Vec<Vec<usize>> = vec![Vec::new(); functions.len()];
    let mut uses_site: Vec<bool> = vec![false; functions.len()];

    for (node, &function) in functions.iter().enumerate() {
        let is_trust_me_bro = function_data(db, function).trust_me_bro.is_some();
        for owner in [
            BodyOwnerId::Function(function),
            BodyOwnerId::ParameterDefaults(function),
        ] {
            let owner_body = body(db, owner);
            let Some(expr_body) = owner_body.expr_body() else {
                continue;
            };
            // The arena holds the bodies of nested lambdas too. The file of a
            // `quote` is not that of the call.
            uses_site[node] |= expr_body
                .exprs
                .iter()
                .any(|(_, expr)| matches!(expr, Expr::SiteToken(token) if *token != SiteToken::QuoteFile))
                || (is_trust_me_bro && trust_me_bro_uses_site_package(expr_body));
            for reference in function_references(db, infer_body(db, owner), expr_body, true) {
                let local = match reference.function {
                    DeclRef::Source(callee) => functions.get_index_of(&callee),
                    DeclRef::External(_) => None,
                };
                match local {
                    Some(callee) => callees[node].push(callee),
                    None => uses_site[node] |= function_uses_call_site(db, reference.function),
                }
            }
        }
    }

    let mut finished = FxIndexSet::default();
    let mut cycles = FxIndexSet::default();
    for node in 0..functions.len() {
        visit_callees_first(&callees, node, &mut Vec::new(), &mut finished, &mut cycles);
    }

    // Callees first, so one pass settles everything but a cycle.
    let mut changed = true;
    while changed {
        changed = false;
        for &node in &finished {
            if !uses_site[node] && callees[node].iter().any(|&callee| uses_site[callee]) {
                uses_site[node] = true;
                changed = true;
            }
        }
    }

    PackageInlineAnalysis {
        topo_order: finished.iter().map(|&node| functions[node]).collect(),
        uses_call_site: functions
            .iter()
            .zip(uses_site)
            .filter_map(|(&function, uses)| uses.then_some(function))
            .collect(),
        cycles: cycles
            .iter()
            .map(|cycle| cycle.iter().map(|&node| functions[node]).collect())
            .collect(),
    }
}

/// Depth-first over the call graph: `node` joins `finished` after its callees.
/// Reaching a function still on `stack` closes a cycle, recorded once,
/// starting from its earliest-declared member.
fn visit_callees_first(
    callees: &[Vec<usize>],
    node: usize,
    stack: &mut Vec<usize>,
    finished: &mut FxIndexSet<usize>,
    cycles: &mut FxIndexSet<Vec<usize>>,
) {
    if finished.contains(&node) {
        return;
    }
    if let Some(start) = stack.iter().position(|&open| open == node) {
        let mut cycle = stack[start..].to_vec();
        let earliest = (0..cycle.len()).min_by_key(|&at| cycle[at]).unwrap_or(0);
        cycle.rotate_left(earliest);
        cycles.insert(cycle);
        return;
    }
    stack.push(node);
    for &callee in &callees[node] {
        visit_callees_first(callees, callee, stack, finished, cycles);
    }
    stack.pop();
    finished.insert(node);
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

    // 1. Declaration validity (E0200).
    for &function in file_functions(db, file) {
        if let Some(reason) = inline_target_violation(db, function) {
            out.push((
                TirTypeError::InvalidInlineTarget {
                    name: function_data(db, function).name.clone(),
                    reason: reason.to_string(),
                },
                function_source_map(db, function).name_span,
            ));
        }
    }

    // 2. Recursion cycles anchored in this file (E0201).
    for cycle in &package_inline_analysis(db, file.source_root(db)).cycles {
        if let Some(&anchor) = cycle.first()
            && anchor.file(db) == file
        {
            out.push((
                TirTypeError::RecursiveInlineFunction {
                    cycle: cycle
                        .iter()
                        .chain([&anchor])
                        .map(|&function| function_data(db, function).name.clone())
                        .collect(),
                },
                function_source_map(db, anchor).name_span,
            ));
        }
    }

    // 3. Bare value capture of call-site-sensitive `inline` functions (E0202).
    let functions = file_functions(db, file).iter().flat_map(|&function| {
        [
            BodyOwnerId::Function(function),
            BodyOwnerId::ParameterDefaults(function),
        ]
    });
    let lets = file_lets(db, file).iter().copied().map(BodyOwnerId::Let);
    let classes = file_classes(db, file)
        .iter()
        .copied()
        .map(BodyOwnerId::ClassTags);
    let enums = file_enums(db, file)
        .iter()
        .copied()
        .map(BodyOwnerId::EnumTags);
    let tagged = file_tagged_functions(db, file)
        .iter()
        .copied()
        .map(BodyOwnerId::FunctionTags);
    for owner in (functions.chain(lets).chain(classes).chain(enums)).chain(tagged) {
        let owner_body = body(db, owner);
        let Some(expr_body) = owner_body.expr_body() else {
            continue;
        };
        for reference in function_references(db, infer_body(db, owner), expr_body, false) {
            if !function_uses_call_site(db, reference.function) {
                continue;
            }
            let Some(source_map) = body_source_map(db, owner) else {
                continue;
            };
            // A bare `foo<int>` reports on the whole expression, not `foo`.
            let expr = expr_body
                .exprs
                .iter()
                .find(|(_, expr)| {
                    matches!(expr, Expr::GenericApply { base, .. } if *base == reference.expr)
                })
                .map_or(reference.expr, |(applied, _)| applied);
            let name = expr_body.display_expr(expr);
            out.push((
                TirTypeError::CallSiteInlineFunctionValue {
                    closure_hint: synthesize_closure_hint(db, &reference, &name),
                    name,
                },
                source_map.expr_span(expr),
            ));
        }
    }

    out
}

/// An expression that names a function.
struct FunctionReference<'db> {
    expr: ExprId,
    function: FunctionRef<'db>,
    /// Whether the expression supplies the function's `self`.
    binds_self: bool,
}

/// The functions `body` names in expression order: those it calls when
/// `called`, else those it uses as values.
fn function_references<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    inference: &InferenceResult<'db>,
    body: &ExprBody,
    called: bool,
) -> Vec<FunctionReference<'db>> {
    let callees = direct_callees(body);
    let mut references: Vec<_> = inference
        .member_resolutions
        .iter()
        .filter(|&(expr, _)| callees.contains(expr) == called)
        .filter_map(|(&expr, resolution)| {
            Some(FunctionReference {
                expr,
                function: resolution.callable(db)?,
                binds_self: matches!(
                    resolution,
                    MemberResolution::Method {
                        receiver: Receiver::Bound,
                        ..
                    }
                ),
            })
        })
        .collect();
    references.sort_by_key(|reference| reference.expr);
    references
}

/// Expressions that sit directly in the `callee` position of an `Expr::Call`,
/// `Expr::OptionalCall`, or custom tagged template `` tag`...` `` (including
/// the `base` of a called `Expr::GenericApply`).
fn direct_callees(body: &ExprBody) -> FxHashSet<ExprId> {
    let mut callees = FxHashSet::default();
    for (_, expr) in body.exprs.iter() {
        let callee = match expr {
            Expr::Call { callee, .. }
            | Expr::OptionalCall { callee, .. }
            | Expr::Template {
                tag: TemplateTag::Custom { tag: callee, .. },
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

/// Synthesize a BAML closure suggestion like `(data) -> { log.info(data) }`
/// for `reference`, spelled `spelling`, matching the callee's parameter names
/// (skipping a `self` the reference binds, and parameters that can be
/// defaulted).
fn synthesize_closure_hint<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    reference: &FunctionReference<'db>,
    spelling: &str,
) -> String {
    // Avoid shadowing the callee or receiver root identifier in `spelling`.
    let root = spelling.split(['.', '<']).next().unwrap_or_default().trim();
    let mut used: FxHashSet<String> = FxHashSet::from_iter([root.to_owned()]);
    let mut names = Vec::new();
    let params = &callable_signature(db, reference.function).params;
    for (position, param) in params.iter().enumerate() {
        let name = param.name.as_ref().map(baml_base::Name::as_str);
        if param.is_optional() || (reference.binds_self && position == 0 && name == Some("self")) {
            continue;
        }
        let name = name.map_or_else(|| format!("arg{position}"), str::to_owned);
        let fresh = std::iter::once(name.clone())
            .chain(std::iter::once(format!("{name}_arg")))
            .chain((1..=params.len()).map(|attempt| format!("{name}_arg{attempt}")))
            .find(|candidate| used.insert(candidate.clone()))
            .expect("there are more candidates than names in use");
        names.push(fresh);
    }
    let names = names.join(", ");
    format!("({names}) -> {{ {spelling}({names}) }}")
}

/// Whether a `//baml:trust_me_bro` body's inline MIR text invokes
/// `site_package()` (outside line comments).
fn trust_me_bro_uses_site_package(body: &ExprBody) -> bool {
    let Some(Expr::Block {
        stmts,
        tail_expr: Some(tail),
    }) = body.root_expr.map(|root| &body.exprs[root])
    else {
        return false;
    };
    if !stmts.is_empty() {
        return false;
    }
    let mir_text = match &body.exprs[*tail] {
        Expr::Literal(Literal::String(text)) => Some(text.clone()),
        Expr::Template {
            tag: TemplateTag::Default { .. },
            segments,
        } => segments
            .iter()
            .map(|segment| match segment {
                TemplateSegment::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect(),
        _ => None,
    };
    mir_text.is_some_and(|text| {
        text.lines().any(|line| {
            let code = line.split_once("//").map_or(line, |(code, _)| code);
            code.match_indices("site_package").any(|(start, name)| {
                let (before, after) = (&code[..start], &code[start + name.len()..]);
                !before.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                    && after.trim_start().starts_with('(')
            })
        })
    })
}
