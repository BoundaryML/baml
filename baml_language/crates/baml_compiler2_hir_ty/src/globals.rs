//! Global variables: what a top-level binding needs before its initializer can
//! run, and the order `$init` runs the initializers in.
//!
//! # What a global is
//!
//! Each global initializer (`const NAME = …`) is evaluated once, eagerly,
//! by its package's synthesized `$init`, before any request runs. Its value is
//! then frozen into the engine's shared global table, so an initializer that
//! reads another global must run after that global's own initializer.
//!
//! # The dependency rule
//!
//! This is Go's package-initialization rule, and for the same reason: it is
//! decidable from the source alone, it never depends on values, and its errors
//! are stable under edits elsewhere. A global `a` **depends on** a global `b`
//! of the same package when `a`'s initializer refers to `b`, or refers to a
//! function whose body (or parameter defaults) refers to `b`, transitively.
//!
//! - *Refers* is lexical. A lambda the initializer builds counts even though
//!   nothing may call it during `$init`: a stored thunk can be invoked by a
//!   later initializer, and deciding whether one is would need the values.
//! - References are taken from inference's resolution tables
//!   ([`crate::infer::InferenceResult`]), never from spellings, so a local
//!   that shadows a global is not an edge, and a qualified `root.ns.x` is.
//! - The walk stays inside the package. A dependency's bodies cannot name this
//!   package's globals, and its own globals are initialized first, by its own
//!   `$init` (the linker orders packages).
//! - Syntax that calls a method (an operator, an index, a `for`, an
//!   interpolation) refers to every method of the `implements` block it
//!   dispatches to: an interface's default method may call any of them.
//! - Dynamic dispatch (a virtual interface call, a call through a type
//!   parameter's bound, a function value received as an argument) resolves to
//!   no body here, so it adds no edge. Nothing stops such a call from reading
//!   a global that is not initialized yet.
//!
//! Globals run in dependency order; independent globals run in source order
//! (file path, then position), which does not depend on the order files were
//! loaded in. A cycle is a compile error (E0181), reported once, at the first
//! global of the cycle in source order.

use std::collections::{BTreeSet, VecDeque};

use baml_base::{Name, SourceFile, SourceRoot};
use baml_compiler2_ast::{Expr, ExprBody, ExprId, Stmt, TemplateTag};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    item_data::{self, MethodOwner, file_lets, let_data},
    loc::{DeclRef, FunctionLoc, LetLoc},
};
use baml_type::interned::{InferInterface, InferTy, Ty};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    diagnostics::TirTypeError,
    impls::{AliasOnlyFacts, expand_alias_head, resolve_impl, try_interned_ty},
    infer::{InferenceResult, MemberResolution, MethodCallee, infer_body},
    layout,
    lower::substitute_params,
    ops,
};

/// The type every reader of global `binding` sees: its annotation when it has
/// one, else its initializer's type widened as at any binding site (`let n =
/// 5` is an `int`, not the literal `5`). `None` when the initializer is
/// missing or was not typed, and when its type depends on itself: only what
/// the initializer refers to can lead back to it, so [`let_init_cycle_diagnostics`]
/// reports that. Every global on such a cycle has none, whichever is asked
/// for first.
///
/// The one definition of a global's type: the checker's reads within the
/// package and the package interface's export both take it from here.
#[salsa::tracked(returns(clone), cycle_result = global_type_needs_itself)]
pub fn global_value_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Option<baml_type::Ty> {
    if let Some(declared) = crate::lower::let_declared_type(db, binding) {
        return Some(declared.clone());
    }
    let body = baml_compiler2_hir::body::let_body(db, binding)?;
    let inference = infer_body(db, BodyOwnerId::Let(binding));
    let root_ty = inference.type_of_expr.get(&body.root_expr?)?;
    Some(root_ty.clone().widen_fresh())
}

fn global_type_needs_itself<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _binding: LetLoc<'db>,
) -> Option<baml_type::Ty> {
    None
}

/// [`global_value_type`] for inference to read, an annotation as the source
/// spells it.
pub(crate) fn global_value_type_as_written(
    db: &dyn baml_compiler2_hir::Db,
    binding: LetLoc<'_>,
) -> Option<baml_type::interned::Ty> {
    match crate::lower::let_type_as_written(db, binding) {
        Some(declared) => Some(declared.as_ty().clone()),
        None => global_value_type(db, binding).map(|ty| baml_type::interned::Ty::from_plain(&ty)),
    }
}

/// One same-package declaration a body refers to that can matter to
/// initialization order, at the first expression (arena order) that does.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
struct InitRef<'db> {
    expr: ExprId,
    target: InitTarget<'db>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, salsa::SalsaValue)]
enum InitTarget<'db> {
    /// A global that is read.
    Global(LetLoc<'db>),
    /// A function that is called, or taken as a value.
    Function(FunctionLoc<'db>),
}

/// What `owners`, the bodies of one item of `package`, refer to.
fn init_refs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    owners: &[BodyOwnerId<'db>],
) -> Vec<InitRef<'db>> {
    let mut refs = Vec::new();
    let mut refer = |expr: ExprId, file: SourceFile, target: InitTarget<'db>| {
        if file.source_root(db) == package {
            refs.push(InitRef { expr, target });
        }
    };
    for &owner in owners {
        let inference = infer_body(db, owner);
        let members = inference
            .member_resolutions
            .iter()
            .map(|(&expr, resolution)| (expr, resolution));
        // A value-rooted path (`x.method.field`) resolves its intermediate
        // segments here rather than in `member_resolutions`.
        let segments = inference
            .path_resolutions
            .iter()
            .flat_map(|(&expr, path)| path.resolutions().map(move |resolution| (expr, resolution)));
        for (expr, resolution) in members.chain(segments) {
            // A virtual call and a served package's function have no body to
            // walk here.
            if let MemberResolution::Free {
                func: DeclRef::Source(function),
            }
            | MemberResolution::Method {
                callee:
                    MethodCallee::Inherent(DeclRef::Source(function))
                    | MethodCallee::Concrete {
                        func: DeclRef::Source(function),
                        ..
                    },
                ..
            } = resolution
            {
                refer(expr, function.file(db), InitTarget::Function(*function));
            }
        }
        for (&expr, path) in &inference.path_resolutions {
            if let Some(DeclRef::Source(global)) = path.base.global() {
                refer(expr, global.file(db), InitTarget::Global(global));
            }
        }
        if let Some(body) = baml_compiler2_hir::body::body(db, owner) {
            for (expr, method) in syntax_callees(db, body, inference) {
                refer(expr, method.file(db), InitTarget::Function(method));
            }
        }
    }
    // Arena order is deterministic (and close to source order), so the entry
    // kept for each target is the first place the body names it.
    refs.sort_by_key(|init_ref| init_ref.expr);
    let mut seen = FxHashSet::default();
    refs.retain(|init_ref| seen.insert(init_ref.target));
    refs
}

/// The methods that syntax in `body` can call, each at the operand whose type
/// picks the implementation.
fn syntax_callees<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    body: &ExprBody,
    inference: &InferenceResult<'db>,
) -> Vec<(ExprId, FunctionLoc<'db>)> {
    // Each receiver, the interface it is used through, and the operand that
    // fills the interface's parameter.
    let mut uses: Vec<(ExprId, &[&str], &str, Option<ExprId>)> = Vec::new();
    for (id, expr) in body.exprs.iter() {
        match expr {
            // `x == null` tests a type and calls no method.
            Expr::Binary { .. } if inference.equality_tests.contains_key(&id) => {}
            Expr::Binary { op, lhs, rhs } => {
                if let Some(dispatch) = ops::binary_operator(*op) {
                    // `Equals` and `Compare` take no parameter.
                    let rhs = (!matches!(dispatch.interface, "Equals" | "Compare")).then_some(*rhs);
                    uses.push((*lhs, &["ops"], dispatch.interface, rhs));
                }
            }
            Expr::Unary { op, expr } => {
                if let Some(dispatch) = ops::unary_operator(*op) {
                    uses.push((*expr, &["ops"], dispatch.interface, None));
                }
            }
            Expr::Index { base, index } | Expr::OptionalIndex { base, index } => {
                uses.push((*base, &["ops"], ops::INDEX_DISPATCH.interface, Some(*index)));
            }
            Expr::Template {
                tag: TemplateTag::Default { .. },
                segments,
            } => {
                uses.extend(
                    baml_compiler2_ast::traverse::interpolated(segments)
                        .into_iter()
                        .map(|value| (value, &[][..], "ToString", None)),
                );
            }
            _ => {}
        }
    }
    for (_, stmt) in body.stmts.iter() {
        match stmt {
            Stmt::AssignOp { target, op, value } => {
                let dispatch = ops::assign_operator(*op);
                uses.push((*target, &["ops"], dispatch.interface, Some(*value)));
            }
            // A collection is often its own iterator.
            Stmt::For { collection, .. } => {
                uses.push((*collection, &["iter"], "Iterable", None));
                uses.push((*collection, &["iter"], "Iterator", None));
            }
            _ => {}
        }
    }

    let facts = AliasOnlyFacts::new(db);
    let operands = |expr: ExprId, structural: Option<&(InferInterface, Name)>| {
        let mut types = Vec::new();
        if let Some(ty) = inference.type_of_expr.get(&expr).and_then(try_interned_ty) {
            collect_operands(db, &facts, &ty, structural, &mut Vec::new(), &mut types);
        }
        types
    };
    let mut callees = Vec::new();
    for (receiver, namespace, interface, argument) in uses {
        // Comparing or printing a value does so to what it holds.
        let structural = match interface {
            "Equals" => Some("eq"),
            "Compare" => Some("cmp"),
            "ToString" => Some("to_string"),
            _ => None,
        }
        .and_then(|method| {
            let goal = ops::lang_interface_goal(db, namespace, interface, None)?;
            Some((goal, Name::new(method)))
        });
        let receivers = operands(receiver, structural.as_ref());
        let arguments = match argument {
            Some(argument) => operands(argument, None).into_iter().map(Some).collect(),
            None => vec![None],
        };
        for argument in &arguments {
            let Some(goal) = ops::lang_interface_goal(db, namespace, interface, argument.as_ref())
            else {
                continue;
            };
            for ty in &receivers {
                if let Some(resolved) = resolve_impl(db, ty, &goal)
                    && let DeclRef::Source(block) = resolved.block
                {
                    let methods =
                        &baml_compiler2_hir::item_data::impl_block_data(db, block).methods;
                    callees.extend(methods.iter().map(|&method| (receiver, method)));
                }
            }
        }
    }
    callees
}

/// The types a value of type `ty` can have where an operator picks its
/// implementation: `ty`, or each member of the union it names, and with
/// `structural`, an interface and its method, those of what a tuple, list or map
/// holds, and of the fields of a class with no such method of its own.
///
/// `within` holds the classes whose fields are being read, each with the size
/// of its type. At a larger type of one of them, which is what
/// `class Grow<T> { tail: Grow<(T, T)>? }` leads to at every step, the walk
/// reads the type arguments in place of the fields.
fn collect_operands(
    db: &dyn baml_compiler2_hir::Db,
    facts: &AliasOnlyFacts<'_>,
    ty: &Ty,
    structural: Option<&(InferInterface, Name)>,
    within: &mut Vec<(baml_type::DeclName, usize)>,
    types: &mut Vec<Ty>,
) {
    /// Ends the walk of an alias that names a larger type at every step.
    const MAX_OPERANDS: usize = 256;
    let ty = expand_alias_head(ty, facts).widen_literal();
    if types.len() == MAX_OPERANDS || types.contains(&ty) {
        return;
    }
    types.push(ty.clone());
    let mut collect = |ty: &Ty| collect_operands(db, facts, ty, structural, within, types);
    match (ty.kind(), structural) {
        (InferTy::Union(members), _) => members.iter().for_each(collect),
        (InferTy::Tuple(held), Some(_)) => held.iter().for_each(collect),
        (InferTy::List(held), Some(_)) => collect(held),
        (InferTy::Map { key, value }, Some(_)) => {
            collect(key);
            collect(value);
        }
        (InferTy::Class(name, args), Some((interface, method)))
            if resolve_impl(db, &ty, interface)
                .is_none_or(|own| own.provided_method(db, method).is_none()) =>
        {
            let size = node_count(&ty);
            if within
                .iter()
                .any(|(outer, outer_size)| outer == name && *outer_size < size)
            {
                for arg in args {
                    collect_operands(db, facts, arg, structural, within, types);
                }
                return;
            }
            let fields = layout::class_ref_of(db, name)
                .map(|class| layout::class_fields(db, class))
                .unwrap_or_default();
            within.push((name.clone(), size));
            for (_, field) in fields {
                if let Some(field) = try_interned_ty(&field) {
                    let field = substitute_params(&field, args);
                    collect_operands(db, facts, &field, structural, within, types);
                }
            }
            within.pop();
        }
        _ => {}
    }
}

fn node_count(ty: &Ty) -> usize {
    let mut count = 1;
    baml_type::interned::for_each_child(ty.kind(), |child| count += node_count(child));
    count
}

/// What a global's initializer refers to.
#[salsa::tracked(returns(ref))]
fn let_init_refs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Vec<InitRef<'db>> {
    let package = binding.file(db).source_root(db);
    init_refs(db, package, &[BodyOwnerId::Let(binding)])
}

/// What a function refers to when it runs: its body and, because a call
/// evaluates them, its parameter defaults.
#[salsa::tracked(returns(ref))]
fn function_init_refs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Vec<InitRef<'db>> {
    let package = function.file(db).source_root(db);
    let has_defaults = baml_compiler2_hir::signature::function_parameter_defaults(db, function)
        .params
        .iter()
        .any(Option::is_some);
    let body = BodyOwnerId::Function(function);
    if has_defaults {
        let defaults = BodyOwnerId::ParameterDefaults(function);
        init_refs(db, package, &[body, defaults])
    } else {
        init_refs(db, package, &[body])
    }
}

/// One global another global's initializer needs, and how it is reached.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
struct GlobalDep<'db> {
    global: LetLoc<'db>,
    /// The expression in the DEPENDENT initializer the path starts at: the
    /// global's own read, or the call/reference of the first function.
    anchor: ExprId,
    /// The functions the path passes through, in call order (empty when the
    /// initializer reads the global directly).
    via: Vec<FunctionLoc<'db>>,
}

/// The same-package globals `binding`'s initializer needs initialized first,
/// each with the shortest path that needs it. May include `binding` itself.
///
/// A breadth-first walk over the memoized per-body reference tables, on an
/// explicit queue: recursion in user code is a revisit, not a query cycle.
#[salsa::tracked(returns(ref))]
fn global_init_deps<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Vec<GlobalDep<'db>> {
    // A file's test global holds its registrar without calling it: nothing
    // the tests reach runs during `$init`, so it waits on no other global.
    // Walking the registrar would visit every function the file's tests call.
    if let_data(db, binding).origin == baml_compiler2_ast::LetOrigin::TestFile {
        return Vec::new();
    }
    let mut deps = Vec::new();
    let mut seen = FxHashSet::default();
    // Each body with the functions the path to it passes through and, once
    // the path has left the initializer, the anchor it left at.
    let mut queue = VecDeque::from([(let_init_refs(db, binding), Vec::new(), None)]);
    while let Some((refs, via, left_at)) = queue.pop_front() {
        for init_ref in refs {
            if !seen.insert(init_ref.target) {
                continue;
            }
            let anchor = left_at.unwrap_or(init_ref.expr);
            let mut via = via.clone();
            match init_ref.target {
                InitTarget::Global(global) => deps.push(GlobalDep {
                    global,
                    anchor,
                    via,
                }),
                InitTarget::Function(function) => {
                    via.push(function);
                    queue.push_back((function_init_refs(db, function), via, Some(anchor)));
                }
            }
        }
    }
    deps
}

/// One initialization cycle, reported at its first global in source order.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct GlobalCycle<'db> {
    /// The global the cycle is reported at.
    pub global: LetLoc<'db>,
    /// Where in that global's initializer the cycle starts.
    pub anchor: ExprId,
    /// The cycle as names, starting and ending at `global`, with every
    /// function it passes through.
    pub chain: Vec<Name>,
}

/// How a package's globals are initialized: the order, and any cycles.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct GlobalInitPlan<'db> {
    /// The order `$init` evaluates the initializers in. Every global of the
    /// package appears once; members of a cycle (a compile error) are placed in
    /// source order after everything they need outside the cycle.
    pub order: Vec<LetLoc<'db>>,
    pub cycles: Vec<GlobalCycle<'db>>,
}

/// The initialization plan for every global of `root` (the package `$init`).
#[salsa::tracked(returns(ref))]
pub fn package_global_init_plan<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> GlobalInitPlan<'db> {
    let mut globals: Vec<LetLoc<'db>> = root
        .files(db)
        .iter()
        .flat_map(|&file| file_lets(db, file).iter().copied())
        .collect();
    // Source order: file path, then position. Independent of the order files
    // were added to the database, which is not stable across processes.
    globals.sort_by_cached_key(|&binding| {
        let span = item_data::let_source_map(db, binding).span;
        (binding.file(db).path(db), span.start())
    });
    let position: FxHashMap<LetLoc<'db>, usize> = globals
        .iter()
        .enumerate()
        .map(|(position, &binding)| (binding, position))
        .collect();
    let edges: Vec<Vec<usize>> = globals
        .iter()
        .map(|&binding| {
            global_init_deps(db, binding)
                .iter()
                .map(|dep| position[&dep.global])
                .collect()
        })
        .collect();

    // A component goes by its first member: `component_of` maps each global
    // to it, and only its entries of the tables below are used.
    let mut component_of = vec![0; globals.len()];
    let mut members = vec![Vec::new(); globals.len()];
    for component in strongly_connected_components(&edges) {
        let first = component[0];
        for &member in &component {
            component_of[member] = first;
        }
        members[first] = component;
    }

    // Kahn's algorithm over the condensation, always taking the ready
    // component whose first member comes first in source order.
    let mut unmet = vec![0usize; globals.len()];
    let mut needed_by = vec![Vec::new(); globals.len()];
    for (from, targets) in edges.iter().enumerate() {
        for &to in targets {
            let (from, to) = (component_of[from], component_of[to]);
            if from != to {
                unmet[from] += 1;
                needed_by[to].push(from);
            }
        }
    }
    let mut ready: BTreeSet<usize> = (0..globals.len())
        .filter(|&global| component_of[global] == global && unmet[global] == 0)
        .collect();
    let mut order = Vec::with_capacity(globals.len());
    let mut cycles = Vec::new();
    while let Some(first) = ready.pop_first() {
        if members[first].len() > 1 || edges[first].contains(&first) {
            let cycle: FxHashSet<_> = members[first].iter().map(|&at| globals[at]).collect();
            cycles.push(describe_cycle(db, globals[first], &cycle));
        }
        order.extend(members[first].iter().map(|&member| globals[member]));
        for &dependent in &needed_by[first] {
            unmet[dependent] -= 1;
            if unmet[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    debug_assert_eq!(order.len(), globals.len(), "the condensation is acyclic");
    GlobalInitPlan { order, cycles }
}

/// Tarjan's algorithm, iterative. Each component's members are sorted, so for
/// globals a component's first member is its earliest in source order. A
/// component comes after every component it has an edge to.
pub fn strongly_connected_components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    /// The index of a node whose component is complete: above every other, so
    /// an edge to it lowers no `lowlink`.
    const COMPLETE: usize = usize::MAX - 1;

    let mut index_of = vec![UNSEEN; edges.len()];
    let mut lowlink = vec![0usize; edges.len()];
    let mut next_index = 0usize;
    let mut stack = Vec::new();
    let mut components = Vec::new();
    for start in 0..edges.len() {
        if index_of[start] != UNSEEN {
            continue;
        }
        // (node, next edge to visit)
        let mut work = vec![(start, 0usize)];
        while let Some(&mut (node, ref mut edge)) = work.last_mut() {
            if index_of[node] == UNSEEN {
                index_of[node] = next_index;
                lowlink[node] = next_index;
                next_index += 1;
                stack.push(node);
            }
            if let Some(&target) = edges[node].get(*edge) {
                *edge += 1;
                if index_of[target] == UNSEEN {
                    work.push((target, 0));
                } else {
                    lowlink[node] = lowlink[node].min(index_of[target]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                lowlink[parent] = lowlink[parent].min(lowlink[node]);
            }
            if lowlink[node] == index_of[node] {
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    index_of[member] = COMPLETE;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                members.sort_unstable();
                components.push(members);
            }
        }
    }
    components
}

/// The shortest cycle through `global`, which is on one, as the path a reader
/// can follow: from it, through every function and global on the way, back.
fn describe_cycle<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    global: LetLoc<'db>,
    component: &FxHashSet<LetLoc<'db>>,
) -> GlobalCycle<'db> {
    // Breadth-first over dependency hops, remembering the first hop to each
    // global, until one closes the cycle.
    let mut hop_to: FxHashMap<LetLoc<'db>, (LetLoc<'db>, &GlobalDep<'db>)> = FxHashMap::default();
    let mut queue = VecDeque::from([global]);
    while !hop_to.contains_key(&global) {
        let from = queue
            .pop_front()
            .unwrap_or_else(|| unreachable!("a cyclic component reaches its first member"));
        let deps = global_init_deps(db, from).iter();
        // What is outside of the component leads to no way back.
        for dep in deps.filter(|dep| component.contains(&dep.global)) {
            hop_to.entry(dep.global).or_insert_with(|| {
                queue.push_back(dep.global);
                (from, dep)
            });
        }
    }
    let mut hops = Vec::new();
    let mut at = global;
    loop {
        let (from, dep) = hop_to[&at];
        hops.push(dep);
        at = from;
        if at == global {
            break;
        }
    }
    hops.reverse();

    let mut chain = vec![let_data(db, global).name.clone()];
    for dep in &hops {
        chain.extend(
            dep.via
                .iter()
                .map(|&function| function_display_name(db, function)),
        );
        chain.push(let_data(db, dep.global).name.clone());
    }
    GlobalCycle {
        global,
        anchor: hops[0].anchor,
        chain,
    }
}

/// A function as a reader finds it in source: `name`, or `Owner.name` for a
/// method.
fn function_display_name(db: &dyn baml_compiler2_hir::Db, function: FunctionLoc<'_>) -> Name {
    let name = &item_data::function_data(db, function).name;
    let owner = match item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => &item_data::class_data(db, class).name,
        Some(MethodOwner::Interface(interface)) => &item_data::interface_data(db, interface).name,
        Some(MethodOwner::Impl(block)) => {
            let facts = crate::impls::impl_facts(db, block).resolved();
            match facts.map(|facts| facts.for_ty_pattern.to_plain()) {
                Some(baml_type::Ty::Class(head, _) | baml_type::Ty::Enum(head)) => {
                    return Name::new(format!("{}.{name}", head.name()));
                }
                _ => return name.clone(),
            }
        }
        None => return name.clone(),
    };
    Name::new(format!("{owner}.{name}"))
}

/// E0181 for one global: the initialization cycle it is the reported member
/// of, if any.
pub fn let_init_cycle_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Vec<(text_size::TextRange, TirTypeError)> {
    let plan = package_global_init_plan(db, binding.file(db).source_root(db));
    let Some(cycle) = plan.cycles.iter().find(|cycle| cycle.global == binding) else {
        return Vec::new();
    };
    let span = baml_compiler2_hir::body::body_source_map(db, BodyOwnerId::Let(binding))
        .map(|source_map| source_map.expr_span(cycle.anchor))
        .unwrap_or_else(|| item_data::let_source_map(db, binding).name_span);
    vec![(
        span,
        TirTypeError::GlobalInitializationCycle {
            chain: cycle.chain.clone(),
        },
    )]
}

/// E0183 (a warning) for one global variable: its initializer can throw, and
/// nothing in it catches the throw.
///
/// An uncaught throw in `$init` has no caller to reach: it stops the engine
/// from being created. That is often what a program wants — a configuration
/// that does not parse should keep it from starting — so this is a warning
/// that names the risk, not an error; a `catch` in the initializer settles it
/// either way (`baml.sys.panic` keeps the refusal explicit).
///
/// Only source globals are judged.
pub fn let_init_throw_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Vec<(text_size::TextRange, TirTypeError)> {
    let data = let_data(db, binding);
    if data.origin != baml_compiler2_ast::LetOrigin::Source {
        return Vec::new();
    }
    let inference = infer_body(db, BodyOwnerId::Let(binding));
    if matches!(inference.throws, baml_type::Ty::Never)
        || baml_type::contains_error(&inference.throws)
    {
        return Vec::new();
    }
    vec![(
        item_data::let_source_map(db, binding).name_span,
        TirTypeError::InitThrowNotHandled {
            declaration: data.name.clone(),
            thrown: inference.throws.clone(),
        },
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cycle_names_the_owner_of_an_impl_method() {
        let (db, root) = crate::test_heads::make_test_db(
            "\
interface I { function g(self) -> int throws never }
class C { n: int
    implements I { function g(self) -> int throws never { A } }
}
class E { n: int }
implement I for E { function g(self) -> int throws never { C { n: 1 }.g() } }
const A: int = E { n: 1 }.g()
",
        );
        let plan = package_global_init_plan(&db, root);
        let chains: Vec<Vec<&str>> = plan
            .cycles
            .iter()
            .map(|cycle| cycle.chain.iter().map(Name::as_str).collect())
            .collect();
        assert_eq!(chains, [["A", "E.g", "C.g", "A"]]);
    }
}
