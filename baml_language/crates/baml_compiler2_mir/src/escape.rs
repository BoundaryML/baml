//! Which heap objects another thread may reach.
//!
//! BEP-034 `spawn` lets several VMs share one heap, so every container access
//! takes a lock and every field access is atomic. An object only this thread
//! can reach needs neither. This analysis finds those objects, per function
//! body, so each backend can pick the unsynchronized accessor at an access
//! site whose object is *thread-local*.
//!
//! An object is thread-local when it was allocated by this invocation and no
//! reference to it can have left the invocation's thread: it never reached a
//! call the analysis cannot see through, a spawn, a sys-op, a cell, a closure,
//! the runtime, or a heap object that is itself not thread-local. Returning it
//! is not a leak: the invocation is over by then, and the caller sees an
//! unknown call result, which is never thread-local.
//!
//! The model is unification-based points-to (Steensgaard): one abstract node
//! per local, merged by every copy, with one `contents` node standing for
//! every field and element of the objects a node holds. Field- and
//! flow-insensitive, so linear in the size of the body. A node is *shared*
//! when anything it holds may be reachable from another thread, or did not
//! come from an allocation this analysis saw; sharing flows from a node to its
//! contents. Everything the analysis cannot name is shared, so a missed case
//! costs a lock, never a race.

use baml_base::{LangPackage, SourceRoot, SourceRootKind};
use baml_compiler2_hir::loc::{DeclRef, FunctionLoc};
use baml_compiler2_hir_ty::extern_loc::{ClassRef, FunctionRef};
use baml_type::Literal;
use rustc_hash::{FxBuildHasher, FxHashMap};

use crate::{
    BcuLookup, BcuResolver, CallHeapOp, Constant, FallibleHeapOp, FuncId, HeapEscapeEffect,
    HeapEscapeReturn, IntrinsicOp, Local, MirFunction, MirFunctionBody, MirFunctionKind, Operand,
    OptLevel, Place, RuntimeTy, Rvalue, StatementKind, Terminator, TypeDefId,
};

/// Locality mask of a node that is shared whatever the caller passes.
pub const NEVER: u64 = u64::MAX;

/// Parameters past this many are always shared: a locality mask has one bit
/// per parameter.
pub const MASKED_PARAMS: usize = 64;

/// The thread-locality of every object a body names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EscapeFacts {
    /// Per block: the parameters its terminator's builtin call takes the
    /// thread-local twin given ([`Self::needs`]), or [`NEVER`].
    twin_needs: Vec<u64>,
    /// Per block: for a call to a source function, each value argument's
    /// [`EscapeFacts::operand_needs`], [`NEVER`] for an argument with nothing
    /// to synchronize; the caller passes the callee a locality mask from
    /// them. `None` for any other terminator.
    call_args: Vec<Option<Box<[u64]>>>,
    /// The node each local's value belongs to.
    local_node: Vec<usize>,
    /// Per node: whether another thread may reach what it holds, as far as
    /// this body knows: when a caller passes nothing it proved thread-local.
    shared: Vec<bool>,
    /// Per node: the node every field and element of its objects belongs to.
    contents: Vec<Option<usize>>,
    /// Per node: the parameters it is thread-local given, as a mask (bit `i`
    /// for parameter `_{i+1}`), or [`NEVER`]. A caller's bit for a parameter
    /// says its argument and everything reachable from it are thread-local;
    /// `0` is thread-local whatever the caller passes.
    needs: Vec<u64>,
}

impl EscapeFacts {
    /// Whether `block`'s modeled builtin receiver is thread-local.
    /// Consumers check the function object for an available lock-free twin.
    pub fn calls_thread_local_twin(&self, block: crate::BlockId) -> bool {
        self.twin_needs(block) == 0
    }

    /// The parameters `block`'s builtin call takes its lock-free twin given:
    /// see [`Self::object_needs`]. [`NEVER`] when the call has no modeled receiver.
    /// Twin availability belongs to the consumer's function object.
    pub fn twin_needs(&self, block: crate::BlockId) -> u64 {
        self.twin_needs.get(block.0).copied().unwrap_or(NEVER)
    }

    /// For a call to a source function in `block`, each value argument's
    /// needs, from which the caller's locality mask for the callee follows:
    /// bit `i` is set when argument `i`'s needs are not [`NEVER`] and the
    /// caller's own mask covers them.
    pub fn call_arg_needs(&self, block: crate::BlockId) -> Option<&[u64]> {
        self.call_args.get(block.0)?.as_deref()
    }

    /// Whether the object `place` evaluates to is thread-local.
    pub fn object_is_thread_local(&self, place: &Place) -> bool {
        self.object_node(place)
            .is_some_and(|node| !self.shared[node])
    }

    /// Whether every object `local` can hold is thread-local.
    pub fn local_is_thread_local(&self, local: Local) -> bool {
        self.object_is_thread_local(&Place::Local(local))
    }

    /// The parameters the object `place` evaluates to is thread-local given:
    /// bit `i` requires parameter `_{i+1}` and everything reachable from it to
    /// be thread-local; `0` needs no caller proof. [`NEVER`] for an unnamed place.
    pub fn object_needs(&self, place: &Place) -> u64 {
        self.object_node(place)
            .map_or(NEVER, |node| self.needs[node])
    }

    /// The parameters `operand`'s value and everything reachable from it are
    /// thread-local given, the condition for passing it as a thread-local
    /// argument. `0` for a value that is no object.
    pub fn operand_needs(&self, operand: &Operand) -> u64 {
        let (Operand::Copy(place) | Operand::Move(place)) = operand else {
            return 0;
        };
        let Some(mut node) = self.object_node(place) else {
            return NEVER;
        };
        let mut needs = 0;
        let mut seen = Vec::new();
        loop {
            needs |= self.needs[node];
            seen.push(node);
            match self.contents[node] {
                Some(inner) if !seen.contains(&inner) => node = inner,
                _ => return needs,
            }
        }
    }

    fn object_node(&self, place: &Place) -> Option<usize> {
        match place {
            Place::Local(local) => self.local_node.get(local.0).copied(),
            Place::Field { base, .. } | Place::Index { base, .. } => {
                self.contents[self.object_node(base)?]
            }
            Place::Capture(_) | Place::Deref(_) => None,
        }
    }
}

/// Classify every object `body` names. `arity` is the parameter count;
/// parameters are `_1..=_arity`. Calls to functions with a summary
/// ([`escape_summary`]) in `lookup.root()` or the stdlib are seen through, at `opt`.
pub fn analyze<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    arity: usize,
    opt: OptLevel,
) -> EscapeFacts {
    let db = lookup.db();
    let types = Types::new(lookup, body);
    let mut facts = build(lookup, body, opt, None, &types).finish(arity);
    let builtins = Builtins::new(db);
    let calls: Vec<_> = body
        .blocks
        .iter()
        .map(|block| match &block.terminator {
            Some(Terminator::Call {
                has_trace: false,
                callee,
                args,
                ntypeargs,
                ..
            }) => Some((callee, args.get(*ntypeargs..).unwrap_or_default())),
            _ => None,
        })
        .collect();
    facts.twin_needs = calls
        .iter()
        .map(|call| match call {
            Some((callee, values))
                if builtins
                    .effect(lookup, callee)
                    .is_some_and(|effect| effect.arity > 0) =>
            {
                match values.first() {
                    Some(Operand::Copy(receiver) | Operand::Move(receiver)) => {
                        facts.object_needs(receiver)
                    }
                    _ => NEVER,
                }
            }
            _ => NEVER,
        })
        .collect();
    facts.call_args = calls
        .iter()
        .map(|call| {
            let (callee, values) = call.as_ref()?;
            let Some(DeclRef::Source(_)) = static_callee(lookup, callee) else {
                return None;
            };
            if builtins.effect(lookup, callee).is_some() {
                return None;
            }
            let needs: Box<[u64]> = values
                .iter()
                .map(|value| match value {
                    Operand::Copy(place) | Operand::Move(place) if !types.immutable(place) => {
                        facts.operand_needs(value)
                    }
                    _ => NEVER,
                })
                .collect();
            needs.iter().any(|&needs| needs != NEVER).then_some(needs)
        })
        .collect();
    facts
}

/// [`analyze`] from this body alone: every call to a source function is
/// opaque, so its arguments are shared. Builtins keep their known effects.
/// Usable while lowering is still in progress, where a callee's summary would
/// ask for MIR that depends on this body.
pub fn analyze_local<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    arity: usize,
    opt: OptLevel,
) -> EscapeFacts {
    let types = Types::new(lookup, body);
    let mut graph = Graph::new(body.locals.len(), &types);
    walk(&mut graph, lookup, body, opt, Callees::Opaque);
    graph.finish(arity)
}

/// What calling `function` does with its arguments and result, for callers:
/// its graph, restricted to what its parameters and return value reach, with
/// parameters assumed thread-local. `None` when the analysis cannot see the
/// body (a builtin, or lowering failed), so callers treat the call as opaque.
pub fn escape_summary<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
    opt: OptLevel,
) -> &'db Option<Summary> {
    escape_summary_tracked(db, function, opt.as_u8())
}

#[salsa::tracked(returns(ref), cycle_result = escape_summary_cycle)]
fn escape_summary_tracked<'db>(
    db: &'db dyn crate::Db,
    function: FunctionLoc<'db>,
    opt_raw: u8,
) -> Option<Summary> {
    let opt = OptLevel::from_u8(opt_raw);
    let root = function.file(db).source_root(db);
    if let Some(&component) = recursive_functions(db, root, opt).get(&function) {
        return component_summaries_tracked(db, root, opt_raw, component)
            .get(&function)
            .cloned();
    }
    let module = crate::lower_package(db, root, opt).as_ref().ok()?;
    let func_id = crate::func_id_for_function(db, root, function)?;
    let mir = &module.funcs.get_local(func_id)?.body;
    let MirFunctionKind::Bytecode(body) = &mir.kind else {
        return None;
    };
    let resolver = BcuResolver::new(db, root, module).ok()?;
    let types = Types::new(&resolver, body);
    Some(build(&resolver, body, opt, Some(function), &types).summary(0, mir.arity))
}

/// The summaries of one component of [`recursive_functions`], from one graph
/// of all its bodies: a call within the component joins its arguments to the
/// callee's parameters and its destination to the callee's return value, as
/// every call of that callee in the component does. A member whose body the
/// analysis cannot see has no summary, and calls to it are opaque.
#[salsa::tracked(returns(ref))]
fn component_summaries_tracked<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    opt_raw: u8,
    component: usize,
) -> FxHashMap<FunctionLoc<'db>, Summary> {
    let opt = OptLevel::from_u8(opt_raw);
    let Ok(module) = crate::lower_package(db, root, opt) else {
        return FxHashMap::default();
    };
    let Ok(resolver) = BcuResolver::new(db, root, module) else {
        return FxHashMap::default();
    };
    let mut members: Vec<(FunctionLoc<'db>, &MirFunction, &MirFunctionBody)> =
        recursive_functions(db, root, opt)
            .iter()
            .filter(|&(_, &id)| id == component)
            .filter_map(|(&function, _)| {
                let func_id = crate::func_id_for_function(db, root, function)?;
                let mir = &module.funcs.get_local(func_id)?.body;
                let MirFunctionKind::Bytecode(body) = &mir.kind else {
                    return None;
                };
                Some((function, mir, body))
            })
            .collect();
    // Node numbering, and so the summaries, must not depend on map order.
    members.sort_by_key(|&(function, ..)| salsa::plumbing::AsId::as_id(&function));
    let types: Vec<Types<'_, 'db, BcuResolver<'_, 'db>>> = members
        .iter()
        .map(|&(_, _, body)| Types::new(&resolver, body))
        .collect();
    let mut offsets = FxHashMap::default();
    let mut total = 0;
    for &(function, mir, body) in &members {
        offsets.insert(function, (total, mir.arity));
        total += body.locals.len();
    }
    let Some(first) = types.first() else {
        return FxHashMap::default();
    };
    let mut graph = Graph::new(total, first);
    for (index, &(function, _, body)) in members.iter().enumerate() {
        graph.offset = offsets[&function].0;
        graph.types = &types[index];
        let callees = Callees::Summarized {
            current: None,
            component: Some(&offsets),
        };
        walk(&mut graph, &resolver, body, opt, callees);
    }
    members
        .iter()
        .map(|&(function, mir, _)| (function, graph.summary(offsets[&function].0, mir.arity)))
        .collect()
}

/// A cycle [`recursive_functions`] did not see: opaque, which is always
/// sound.
fn escape_summary_cycle<'db>(
    _db: &'db dyn crate::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
    _opt_raw: u8,
) -> Option<Summary> {
    None
}

/// The functions of `root` that can reach themselves through direct calls,
/// by strongly connected component. A call within one component is opaque
/// to [`escape_summary`], so summaries never depend on themselves.
pub fn recursive_functions(
    db: &dyn crate::Db,
    root: SourceRoot,
    opt: OptLevel,
) -> &FxHashMap<FunctionLoc<'_>, usize> {
    recursive_functions_tracked(db, root, opt.as_u8())
}

#[salsa::tracked(returns(ref))]
fn recursive_functions_tracked<'db>(
    db: &'db dyn crate::Db,
    root: SourceRoot,
    opt_raw: u8,
) -> FxHashMap<FunctionLoc<'db>, usize> {
    let opt = OptLevel::from_u8(opt_raw);
    let Ok(module) = crate::lower_package(db, root, opt) else {
        return FxHashMap::default();
    };
    let Ok(resolver) = BcuResolver::new(db, root, module) else {
        return FxHashMap::default();
    };
    let functions = baml_compiler2_hir::package::package_functions(db, root);
    let mut index: FxHashMap<FunctionLoc<'db>, usize> =
        FxHashMap::with_capacity_and_hasher(functions.len(), FxBuildHasher);
    for (i, &function) in functions.iter().enumerate() {
        index.insert(function, i);
    }
    let edges: Vec<Vec<usize>> = functions
        .iter()
        .enumerate()
        .map(|(idx, _)| {
            let mut callees = Vec::new();
            let func_id = crate::FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
            if let Some(local_func) = module.funcs.get_local(func_id) {
                direct_callees(&resolver, &local_func.body, &mut |callee| {
                    if callee.file(db).source_root(db) == root
                        && let Some(&callee) = index.get(&callee)
                    {
                        callees.push(callee);
                    }
                });
            }
            callees
        })
        .collect();
    baml_compiler2_hir_ty::globals::strongly_connected_components(&edges)
        .into_iter()
        .enumerate()
        .filter(|(_, component)| component.len() > 1 || edges[component[0]].contains(&component[0]))
        .flat_map(|(id, component)| component.into_iter().map(move |f| (functions[f], id)))
        .collect()
}

/// Every source function `function`'s body or lambdas call directly.
fn direct_callees<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    function: &MirFunction,
    visit: &mut impl FnMut(FunctionLoc<'db>),
) {
    if let MirFunctionKind::Bytecode(body) = &function.kind {
        for block in &body.blocks {
            if let Some(Terminator::Call { callee, .. }) = &block.terminator
                && let Some(DeclRef::Source(callee)) = static_callee(lookup, callee)
            {
                visit(callee);
            }
        }
    }
    for lambda in &function.lambdas {
        direct_callees(lookup, lambda, visit);
    }
}

fn static_callee<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &Operand,
) -> Option<FunctionRef<'db>> {
    match callee {
        Operand::Constant(Constant::Function(func) | Constant::GenericFunction { func, .. }) => {
            lookup.resolve_function_ref(*func)
        }
        _ => None,
    }
}

/// Whether code compiled in `caller` may depend on the body of `callee`: what
/// escape analysis summarizes and the inliner copies.
///
/// User dependency bodies must not affect a caller's artifact: a mounted
/// dependency exposes the same declarations but no MIR. Embedded stdlib source
/// remains eligible in source compiles; runtime compilation can mount it opaque.
pub(crate) fn can_summarize(
    db: &dyn crate::Db,
    caller: SourceRoot,
    callee: FunctionLoc<'_>,
) -> bool {
    let root = callee.file(db).source_root(db);
    // A hot swap can replace any user function with another body (one that
    // leaks its arguments, say), so with swapping on only the stdlib, which
    // cannot be swapped, is safe to look through.
    if baml_env::hotswap_enabled() {
        return root.kind(db) == SourceRootKind::Stdlib;
    }
    root == caller || root.kind(db) == SourceRootKind::Stdlib
}

/// Whether an instance of `class` built in `caller` may have a finalizer.
/// Read from source only where [`can_summarize`] sees bodies, so a user
/// dependency answers the same mounted or not: anything else may.
pub(crate) fn may_finalize(db: &dyn crate::Db, caller: SourceRoot, class: &ClassRef<'_>) -> bool {
    let DeclRef::Source(class) = *class else {
        return true;
    };
    let root = class.file(db).source_root(db);
    if root != caller && root.kind(db) != SourceRootKind::Stdlib {
        return true;
    }
    baml_compiler2_hir_ty::layout::class_cleanup_method(db, class).is_some()
}

/// The constraint graph of one body, before its parameters are classified.
fn build<'a, 'db, L: BcuLookup<'db> + ?Sized>(
    lookup: &'a L,
    body: &'a MirFunctionBody,
    opt: OptLevel,
    current: Option<FunctionLoc<'db>>,
    types: &'a Types<'a, 'db, L>,
) -> Graph<'a, Types<'a, 'db, L>> {
    let mut graph = Graph::new(body.locals.len(), types);
    let callees = Callees::Summarized {
        current,
        component: None,
    };
    walk(&mut graph, lookup, body, opt, callees);
    graph
}

/// How a walk sees the calls a body makes to source functions.
#[derive(Clone, Copy)]
enum Callees<'a, 'db> {
    /// Each one is opaque. For a body still being lowered: a summary reads
    /// lowered MIR, which may be the very function the body belongs to.
    Opaque,
    /// Through their summaries.
    Summarized {
        /// The function whose summary is being built, if any: calls within
        /// its recursive component are opaque.
        current: Option<FunctionLoc<'db>>,
        /// The other bodies of a recursive component, placed in the same
        /// graph: each callee's node offset and arity. A call to one joins
        /// the callee's nodes directly.
        component: Option<&'a FxHashMap<FunctionLoc<'db>, (usize, usize)>>,
    },
}

/// Add `body`'s constraints to `graph`, whose locals for it start at
/// `graph.offset` and whose types are `body`'s.
fn walk<'a, 'db, L: BcuLookup<'db> + ?Sized>(
    graph: &mut Graph<'_, Types<'a, 'db, L>>,
    lookup: &'a L,
    body: &'a MirFunctionBody,
    opt: OptLevel,
    callees: Callees<'_, 'db>,
) {
    let builtins = Builtins::new(lookup.db());
    let (current, component, summaries) = match callees {
        Callees::Opaque => (None, None, false),
        Callees::Summarized { current, component } => (current, component, true),
    };
    let walker = Walker {
        lookup,
        opt,
        current,
        component,
        summaries,
        types: graph.types,
        builtins: &builtins,
    };
    graph.cause = Reason::Captured;
    for (index, decl) in body.locals.iter().enumerate() {
        // A captured local's slot holds its cell, which closures share.
        if decl.is_captured {
            let node = graph.local(index);
            graph.mark_shared(node);
        }
    }
    graph.cause = Reason::Handler;
    for (_, landing) in body.handlers() {
        // The VM writes these: an in-flight error and its context.
        let (error, context) = (
            graph.local(landing.error_local.0),
            graph.local(landing.context_local.0),
        );
        graph.mark_shared(error);
        graph.mark_shared(context);
    }
    for (block_index, block) in body.blocks.iter().enumerate() {
        for (statement_index, statement) in block.statements.iter().enumerate() {
            graph.cause = Reason::At {
                block: block_index,
                statement: Some(statement_index),
            };
            graph.statement(&statement.kind);
        }
        if let Some(terminator) = &block.terminator {
            graph.cause = Reason::At {
                block: block_index,
                statement: None,
            };
            walker.terminator(graph, terminator);
        }
    }
    graph.cause = Reason::Parameter;
}

/// Why an object is shared, for the coverage report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    Parameter,
    Captured,
    Handler,
    Constant,
    Cell,
    /// The statement (or, with no statement, the terminator) of a block.
    At {
        block: usize,
        statement: Option<usize>,
    },
}

/// One container or field access in a body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub kind: AccessKind,
    /// Whether the accessed object is thread-local.
    pub thread_local: bool,
    /// For a shared object, what made it shared.
    pub shared_because: Option<String>,
    /// The parameters the accessed object is thread-local given
    /// ([`EscapeFacts::object_needs`]).
    pub needs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccessKind {
    /// `xs[i]`, read or written.
    Element,
    /// `xs.length()` lowered to a length read.
    Length,
    /// `x.field`, read or written.
    Field,
    /// A call to a builtin array or map method on a receiver.
    ContainerMethod,
}

/// Every container and field access in `body`, classified as [`analyze`]
/// classifies it, with the reason for each shared one. For measuring the
/// analysis, not for compiling.
pub fn coverage<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    arity: usize,
    opt: OptLevel,
) -> Vec<Access> {
    let types = Types::new(lookup, body);
    let mut graph = build(lookup, body, opt, None, &types);
    for local in 1..=arity.min(body.locals.len().saturating_sub(1)) {
        graph.mark_shared(local);
    }
    let resolved = graph.resolve();
    // The same graph with its parameters left unclassified: union-find roots
    // do not depend on sharing, so its nodes are this graph's nodes.
    let facts = build(lookup, body, opt, None, &types).finish(arity);
    let builtins = Builtins::new(lookup.db());
    let mut accesses = Vec::new();
    let mut record = |kind: AccessKind, node: Option<usize>| {
        let thread_local = node.is_some_and(|node| !facts.shared[node]);
        let needs = node.map_or(NEVER, |node| facts.needs[node]);
        let shared_because = (!thread_local).then(|| match node {
            Some(node) => describe(lookup, body, opt, resolved.reasons[node]),
            None => "not an object the analysis tracks".to_string(),
        });
        accesses.push(Access {
            kind,
            thread_local,
            shared_because,
            needs,
        });
    };
    let place = |place: &Place, record: &mut dyn FnMut(AccessKind, Option<usize>)| {
        projections(place, &mut |kind, base| {
            record(kind, facts.object_node(base));
        });
    };
    for block in &body.blocks {
        for statement in &block.statements {
            match &statement.kind {
                StatementKind::Assign { destination, value } => {
                    place(destination, &mut record);
                    crate::memory::walk_rvalue_places(value, &mut |read| place(read, &mut record));
                    if let Rvalue::Len(container) = value {
                        record(AccessKind::Length, facts.object_node(container));
                    }
                }
                StatementKind::Drop(read) => place(read, &mut record),
                StatementKind::Intrinsic { args, .. } => {
                    for arg in args {
                        crate::memory::walk_operand_places(arg, &mut |read| {
                            place(read, &mut record);
                        });
                    }
                }
                StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    for operand in [receiver, value] {
                        crate::memory::walk_operand_places(operand, &mut |read| {
                            place(read, &mut record);
                        });
                    }
                }
                StatementKind::StoreGlobal { value, .. } => {
                    crate::memory::walk_operand_places(value, &mut |read| {
                        place(read, &mut record);
                    });
                }
                StatementKind::FreshCell { .. } | StatementKind::Nop => {}
            }
        }
        let Some(terminator) = &block.terminator else {
            continue;
        };
        let (operands, destinations) = terminator_places(terminator);
        for operand in operands {
            crate::memory::walk_operand_places(operand, &mut |read| place(read, &mut record));
        }
        for destination in destinations {
            place(destination, &mut record);
        }
        match terminator {
            Terminator::Call {
                callee,
                args,
                ntypeargs,
                ..
            } if builtins.effect(lookup, callee).is_some() => {
                let receiver = args.get(*ntypeargs).and_then(|receiver| match receiver {
                    Operand::Copy(receiver) | Operand::Move(receiver) => {
                        facts.object_node(receiver)
                    }
                    Operand::Constant(_) => None,
                });
                record(AccessKind::ContainerMethod, receiver);
            }
            _ => {}
        }
    }
    accesses
}

/// Each field or element access within `place`, with the place of the object
/// it goes through.
fn projections(place: &Place, visit: &mut impl FnMut(AccessKind, &Place)) {
    match place {
        Place::Field { base, .. } => {
            visit(AccessKind::Field, base);
            projections(base, visit);
        }
        Place::Index { base, kind, .. } => {
            if matches!(kind, crate::IndexKind::Array) {
                visit(AccessKind::Element, base);
            }
            projections(base, visit);
        }
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => {}
    }
}

/// The operands a terminator reads and the places it writes.
fn terminator_places(terminator: &Terminator) -> (Vec<&Operand>, Vec<&Place>) {
    match terminator {
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {
            (Vec::new(), Vec::new())
        }
        Terminator::Branch { condition, .. } => (vec![condition], Vec::new()),
        Terminator::Switch { discriminant, .. } => (vec![discriminant], Vec::new()),
        Terminator::NarrowBind { source, .. } => (vec![source], Vec::new()),
        Terminator::Call {
            callee,
            args,
            destination,
            ..
        }
        | Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => (
            std::iter::once(callee).chain(args).collect(),
            vec![destination],
        ),
        Terminator::VirtualCall {
            args, destination, ..
        } => (args.iter().collect(), vec![destination]),
        Terminator::Spawn { plan, future, .. } => (vec![plan], vec![future]),
        Terminator::Await {
            future,
            destination,
            ..
        } => (Vec::new(), vec![future, destination]),
        Terminator::Throw { value } => (vec![value], Vec::new()),
        Terminator::Rethrow { value, context } => (vec![value, context], Vec::new()),
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => (type_args.iter().chain(args).collect(), vec![destination]),
    }
}

fn describe<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    opt: OptLevel,
    reason: Reason,
) -> String {
    let db = lookup.db();
    let root = lookup.root();
    let (block, statement) = match reason {
        Reason::Parameter => return "parameter".into(),
        Reason::Captured => return "captured by a closure".into(),
        Reason::Handler => return "caught error".into(),
        Reason::Constant => return "constant or global".into(),
        Reason::Cell => return "read from a cell".into(),
        Reason::At { block, statement } => (block, statement),
    };
    let block = &body.blocks[block];
    if let Some(statement) = statement {
        return match &block.statements[statement].kind {
            StatementKind::Intrinsic {
                op: IntrinsicOp::Log(_),
                ..
            } => "logged".into(),
            StatementKind::Intrinsic { .. } => "trace hook".into(),
            StatementKind::FreshCell { .. } => "captured by a closure".into(),
            StatementKind::Assign {
                value: Rvalue::MakeClosure { .. },
                ..
            } => "closure".into(),
            StatementKind::Assign {
                value: Rvalue::MakeBoundMethod { .. } | Rvalue::MakeVirtualBoundMethod { .. },
                ..
            } => "bound method".into(),
            StatementKind::StoreGlobal { .. } => "stored in a global".into(),
            StatementKind::Assign { .. }
            | StatementKind::Drop(_)
            | StatementKind::VirtualFieldStore { .. }
            | StatementKind::Nop => "runtime value".into(),
        };
    }
    let name = |callee: &Operand| match static_callee(lookup, callee) {
        Some(func) => crate::function_display_name(db, func),
        None => "a function value".into(),
    };
    match block.terminator.as_ref() {
        Some(Terminator::Call { callee, .. } | Terminator::CallValue { callee, .. }) => {
            match static_callee(lookup, callee) {
                Some(func) if crate::is_io_function(db, func) => format!("sys-op {}", name(callee)),
                Some(DeclRef::Source(loc))
                    if can_summarize(db, root, loc) && escape_summary(db, loc, opt).is_some() =>
                {
                    format!("leaked by {}", name(callee))
                }
                _ => format!("opaque call {}", name(callee)),
            }
        }
        Some(Terminator::VirtualCall { method, .. }) => format!("virtual call .{method}"),
        Some(Terminator::Spawn { .. }) => "spawn".into(),
        Some(Terminator::Await { .. }) => "await".into(),
        Some(Terminator::Throw { .. } | Terminator::Rethrow { .. }) => "throw".into(),
        _ => "runtime value".into(),
    }
}

/// A callee's graph as seen from its call sites: the nodes its parameters
/// and return value reach, with sharing and contents edges.
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub struct Summary {
    /// Per node: whether another thread may reach it, and its contents node.
    nodes: Vec<(bool, Option<usize>)>,
    /// The node of each parameter, in declaration order.
    params: Vec<usize>,
    /// The node of the return value.
    ret: usize,
}

/// Minimal type-classification oracle shared by [`Graph`] across both the
/// Salsa per-package lane ([`Types`]) and the Salsa-free linked lane
/// ([`OracleTypes`]).
trait TypeInfo {
    fn may_finalize(&self, class: TypeDefId) -> bool;
    fn immutable(&self, place: &Place) -> bool;
    fn primitive_map_keys(&self, place: &Place) -> bool;
}

impl<'db, L: BcuLookup<'db> + ?Sized> TypeInfo for Types<'_, 'db, L> {
    fn may_finalize(&self, class: TypeDefId) -> bool {
        Types::may_finalize(self, class)
    }

    fn immutable(&self, place: &Place) -> bool {
        Types::immutable(self, place)
    }

    fn primitive_map_keys(&self, place: &Place) -> bool {
        Types::primitive_map_keys(self, place)
    }
}

/// Static types of a body's places, as far as escape analysis needs them.
struct Types<'a, 'db, L: BcuLookup<'db> + ?Sized> {
    lookup: &'a L,
    body: &'a MirFunctionBody,
    /// Per class-typed local: its class's field types, by slot.
    fields: std::cell::RefCell<FxHashMap<usize, Option<Vec<baml_type::Ty>>>>,
    _db: std::marker::PhantomData<&'db ()>,
}

impl<'a, 'db, L: BcuLookup<'db> + ?Sized> Types<'a, 'db, L> {
    /// [`may_finalize`] for a class built in this body.
    fn may_finalize(&self, class: TypeDefId) -> bool {
        let Some(class_ref) = self.lookup.resolve_class(class) else {
            return true;
        };
        may_finalize(self.lookup.db(), self.lookup.root(), &class_ref)
    }

    fn new(lookup: &'a L, body: &'a MirFunctionBody) -> Self {
        Self {
            lookup,
            body,
            fields: std::cell::RefCell::default(),
            _db: std::marker::PhantomData,
        }
    }

    /// Whether every value `place` can hold is immutable: a scalar, string,
    /// bigint, enum or type, which holds no reference to anything mutable.
    fn immutable(&self, place: &Place) -> bool {
        match place {
            // A captured local's slot holds its cell.
            Place::Local(local) => {
                let decl = &self.body.locals[local.0];
                !decl.is_captured && immutable(&decl.ty)
            }
            Place::Deref(crate::CellId::Local(local)) => immutable(&self.body.locals[local.0].ty),
            Place::Field { base, field } => self
                .field_ty(base, *field)
                .is_some_and(|ty| immutable_ty(&ty)),
            Place::Index { base, .. } => match self.local_ty(base) {
                Some(RuntimeTy::List(element)) => immutable(element),
                Some(RuntimeTy::Map { value, .. }) => immutable(value),
                _ => false,
            },
            Place::Capture(_) | Place::Deref(crate::CellId::Capture(_)) => false,
        }
    }

    /// Whether the map `place` holds has primitive keys, which hash and
    /// compare without running user code.
    fn primitive_map_keys(&self, place: &Place) -> bool {
        match place {
            Place::Field { base, field } => self.field_ty(base, *field).is_some_and(
                |ty| matches!(ty, baml_type::Ty::Map { key, .. } if primitive_ty(&key)),
            ),
            _ => {
                matches!(self.local_ty(place), Some(RuntimeTy::Map { key, .. }) if is_primitive(key))
            }
        }
    }

    fn local_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(local) if !self.body.locals[local.0].is_captured => {
                Some(&self.body.locals[local.0].ty)
            }
            _ => None,
        }
    }

    /// The declared type of slot `field` of the class `base` holds, when
    /// `base` is a local of a known class.
    fn field_ty(&self, base: &Place, field: usize) -> Option<baml_type::Ty> {
        let Place::Local(local) = base else {
            return None;
        };
        let RuntimeTy::Class(class_id, _) = self.local_ty(base)? else {
            return None;
        };
        self.fields
            .borrow_mut()
            .entry(local.0)
            .or_insert_with(|| {
                let class = self.lookup.resolve_class(*class_id)?;
                Some(
                    baml_compiler2_hir_ty::layout::class_fields(self.lookup.db(), class)
                        .into_iter()
                        .map(|(_, ty)| ty)
                        .collect(),
                )
            })
            .as_ref()?
            .get(field)
            .cloned()
    }
}

/// Lowering types some temporaries `null` while they hold an object (an
/// awaited future, a sys-op result), so a bare `null` proves nothing.
fn immutable(ty: &RuntimeTy) -> bool {
    !matches!(ty, RuntimeTy::Null) && immutable_value(ty)
}

fn immutable_value(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..) => true,
        RuntimeTy::Union(members) => members.iter().all(immutable_value),
        _ => false,
    }
}

pub fn immutable_ty(ty: &baml_type::Ty) -> bool {
    use baml_type::Ty;
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..) => true,
        Ty::Union(members) => members.iter().all(immutable_ty),
        _ => false,
    }
}

fn primitive_ty(ty: &baml_type::Ty) -> bool {
    use baml_type::Ty;
    match ty {
        Ty::Int | Ty::String | Ty::Bool => true,
        Ty::Literal(literal, _) => {
            matches!(
                literal,
                Literal::Int(_) | Literal::String(_) | Literal::Bool(_)
            )
        }
        _ => false,
    }
}

struct Walker<'a, 'db, L: BcuLookup<'db> + ?Sized> {
    lookup: &'a L,
    opt: OptLevel,
    /// The function whose summary is being built, if any: calls within its
    /// recursive component are opaque.
    current: Option<FunctionLoc<'db>>,
    /// The bodies of a recursive component sharing this graph: a call to one
    /// joins the callee's nodes directly.
    component: Option<&'a FxHashMap<FunctionLoc<'db>, (usize, usize)>>,
    /// Whether calls to source functions are seen through their summaries.
    summaries: bool,
    types: &'a Types<'a, 'db, L>,
    builtins: &'a Builtins<'db>,
}

impl<'a, 'db, L: BcuLookup<'db> + ?Sized> Walker<'a, 'db, L> {
    fn terminator<T: TypeInfo + ?Sized>(&self, graph: &mut Graph<'_, T>, terminator: &Terminator) {
        match terminator {
            Terminator::Goto { .. }
            | Terminator::Branch { .. }
            | Terminator::Switch { .. }
            | Terminator::Return
            | Terminator::Unreachable => {}
            Terminator::NarrowBind {
                source,
                destination,
                ..
            } => {
                let value = graph.operand(source);
                let destination = graph.local(destination.0);
                graph.flow(Some(destination), value);
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                ..
            } => {
                // Value arguments in parameter order, or the call is opaque.
                let positional = !has_trace;
                let values = args.get(*ntypeargs..).unwrap_or_default();
                if positional && self.compares_against_immutable(callee, values) {
                    // Reads both operands; the result is a bool.
                } else if let Some(effect) = self
                    .builtins
                    .effect(self.lookup, callee)
                    .filter(|effect| positional && self.matches_builtin(effect, values))
                {
                    let result = graph.apply_builtin(effect, values);
                    graph.write(destination, result);
                } else if let Some(&(offset, arity)) = self
                    .component_member(callee)
                    .filter(|&&(_, arity)| positional && arity == values.len())
                {
                    // The callee's parameters are `_1..=_arity`, its return
                    // value `_0`, in its part of this graph.
                    for (index, value) in values.iter().take(arity).enumerate() {
                        let value = graph.operand(value);
                        graph.flow(Some(offset + 1 + index), value);
                    }
                    graph.write(destination, Some(offset));
                } else if let Some(summary) = self
                    .summary(callee)
                    .filter(|summary| positional && summary.params.len() == values.len())
                {
                    graph.apply_summary(summary, values, destination);
                } else {
                    graph.unknown(args, destination, Some(callee));
                }
            }
            Terminator::CallValue {
                callee,
                args,
                destination,
                ..
            } => graph.unknown(args, destination, Some(callee)),
            Terminator::VirtualCall {
                args, destination, ..
            } => graph.unknown(args, destination, None),
            Terminator::Spawn { plan, future, .. } => {
                graph.leak(plan);
                graph.write_shared(future);
            }
            Terminator::Await { destination, .. } => graph.write_shared(destination),
            // A thrown value reaches the VM's in-flight error, and from there
            // any handler or caller.
            Terminator::Throw { value } => graph.leak(value),
            Terminator::Rethrow { value, context } => {
                graph.leak(value);
                graph.leak(context);
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                ..
            } => graph.apply_heap_call(*op, type_args, args, destination),
        }
    }

    /// The offset and arity of a call's target within this graph, when it is
    /// a body of the component being analyzed together.
    fn component_member(&self, callee: &Operand) -> Option<&'a (usize, usize)> {
        let DeclRef::Source(callee) = static_callee(self.lookup, callee)? else {
            return None;
        };
        self.component?.get(&callee)
    }

    /// The summary of a call's target, unless it is opaque or in the same
    /// recursive component as the function being summarized.
    fn summary(&self, callee: &Operand) -> Option<&'db Summary> {
        if !self.summaries {
            return None;
        }
        let DeclRef::Source(callee) = static_callee(self.lookup, callee)? else {
            return None;
        };
        let db = self.lookup.db();
        if !can_summarize(db, self.lookup.root(), callee) {
            return None;
        }
        // A component member the call could not join is opaque: its summary
        // is the one being built.
        if self
            .component
            .is_some_and(|component| component.contains_key(&callee))
        {
            return None;
        }
        if let Some(current) = self.current {
            let root = current.file(db).source_root(db);
            let components = recursive_functions(db, root, self.opt);
            if callee == current
                || components
                    .get(&current)
                    .is_some_and(|component| components.get(&callee) == Some(component))
            {
                return None;
            }
        }
        escape_summary(db, callee, self.opt).as_ref()
    }

    /// `a == b` through `baml.ops.equals_equals` with an immutable operand:
    /// operands of different kinds compare unequal and only two instances of
    /// one class run a user `Equals`, so it runs no user code.
    fn compares_against_immutable(&self, callee: &Operand, values: &[Operand]) -> bool {
        static_callee(self.lookup, callee)
            .is_some_and(|func| Some(func) == self.builtins.equals_equals)
            && values.len() == 2
            && values.iter().any(|value| match value {
                Operand::Constant(Constant::GlobalItem(_)) => false,
                Operand::Constant(_) => true,
                Operand::Copy(place) | Operand::Move(place) => self.types.immutable(place),
            })
    }

    /// Whether a call's value arguments fit `effect`: the declared arity and
    /// a receiver place, whose keys, when it compares them, are primitive.
    fn matches_builtin(&self, effect: &Effect, args: &[Operand]) -> bool {
        let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
            return false;
        };
        // A key hashes and compares through `Hash` and `Equals`, which run
        // user code for anything but a primitive key.
        args.len() == effect.arity
            && (!effect.compares_keys || self.types.primitive_map_keys(receiver))
    }
}

fn is_primitive(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int | RuntimeTy::String | RuntimeTy::Bool => true,
        RuntimeTy::Literal(literal, _) => {
            matches!(
                literal,
                Literal::Int(_) | Literal::String(_) | Literal::Bool(_)
            )
        }
        _ => false,
    }
}

/// What a builtin does with its arguments (receiver at argument 0).
#[derive(Debug)]
pub struct Effect {
    /// Value arguments, receiver included.
    pub arity: usize,
    /// Arguments that become elements or entries of the receiver.
    pub keeps: &'static [usize],
    pub returns: Returns,
    /// It hashes or compares the receiver's keys.
    compares_keys: bool,
    /// Passes receiver elements to user code, which may retain them.
    leaks_contents: bool,
}

#[derive(Debug)]
pub enum Returns {
    Nothing,
    /// An element or entry of the receiver.
    Element,
    /// A new container of the receiver's elements and those of these
    /// arguments.
    Fresh(&'static [usize]),
    /// A new container holding these arguments themselves. Argument 0 is
    /// not a container.
    FreshHolding(&'static [usize]),
}

impl Effect {
    fn from_heap(arity: usize, effect: HeapEscapeEffect) -> Self {
        Self {
            arity,
            keeps: effect.keeps,
            returns: match effect.returns {
                HeapEscapeReturn::Nothing => Returns::Nothing,
                HeapEscapeReturn::Element => Returns::Element,
                HeapEscapeReturn::Fresh(sources) => Returns::Fresh(sources),
                HeapEscapeReturn::FreshHolding(elements) => Returns::FreshHolding(elements),
            },
            compares_keys: effect.compares_keys,
            leaks_contents: effect.leaks_contents,
        }
    }
}

/// Effects by native key, with argument 0 the receiver. `keeps` flows the
/// listed arguments into its contents; `Element` returns those contents;
/// `Fresh` returns a new container holding its contents and the listed
/// arguments' contents. `compares_keys` allows user hash/equality calls on
/// keys, which must be treated as escaping. Empty clauses only read values.
/// An unlisted builtin is opaque, which is sound.
pub const EFFECTS: &[(&str, Effect)] = &[
    // Reads the cached character count and returns an int.
    (
        "baml.String.length",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Reads Vec length without retaining values.
    (
        "baml.Array.length",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Clones the selected element from the receiver.
    (
        "baml.Array.at",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Appends the argument to the receiver Vec.
    (
        "baml.Array.push",
        Effect {
            arity: 2,
            keeps: &[1],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Removes and returns the last receiver element.
    (
        "baml.Array.pop",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Removes and returns the indexed receiver element.
    (
        "baml.Array.remove_at",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Copies both input arrays into a fresh Vec.
    (
        "baml.Array.concat",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Fresh(&[1]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Copies receiver elements into a fresh reversed Vec.
    (
        "baml.Array.reverse",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Copies the selected receiver range into a fresh Vec.
    (
        "baml.Array.slice",
        Effect {
            arity: 3,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Drops receiver elements without retaining them.
    (
        "baml.Array.clear",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Removes and returns the first receiver element.
    (
        "baml.Array.shift",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Inserts the argument at the start of the receiver Vec.
    (
        "baml.Array.unshift",
        Effect {
            arity: 2,
            keeps: &[1],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Inserts the value argument at the given receiver index.
    (
        "baml.Array.insert",
        Effect {
            arity: 3,
            keeps: &[1],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Reads IndexMap length without retaining values.
    (
        "baml.Map.length",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Hashes the key and reads receiver membership.
    (
        "baml.Map.has",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    // A fresh pair holds the receiver's key and value, retaining their sharing.
    (
        "baml.Map._entry_at",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Hashes the key and stores key and value in the receiver.
    (
        "baml.Map.set",
        Effect {
            arity: 3,
            keeps: &[1, 2],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    // Hashes the key and clones the matching receiver value.
    (
        "baml.Map.get",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    // Hashes the key and clones the indexed receiver value.
    (
        "baml.Map.index",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    // Hashes the key and removes its receiver entry.
    (
        "baml.Map.delete",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    // Hashes the key and stores the default if absent, returning an entry.
    (
        "baml.Map.get_or_insert",
        Effect {
            arity: 3,
            keeps: &[1, 2],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    // Drops receiver entries without retaining them.
    (
        "baml.Map.clear",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Allocates an array of immutable string pieces.
    (
        "baml.String.split",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Allocates an array of immutable character strings.
    (
        "baml.String.chars",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Allocates an array of immutable line strings.
    (
        "baml.String.lines",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Allocates an array of scalar UTF-8 bytes.
    (
        "baml.String.to_utf8",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // Allocates an array of scalar Unicode code points.
    (
        "baml.String.to_code_points",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    // ToString overrides receive elements, while join retains only a copied Vec.
    (
        "baml.Array.join",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: true,
        },
    ),
];

/// The builtins whose effect on their arguments is declared. Every other
/// callee is opaque.
struct Builtins<'db> {
    db: &'db dyn crate::Db,
    effects: std::cell::RefCell<FxHashMap<FunctionRef<'db>, Option<&'static Effect>>>,
    /// `baml.ops.equals_equals`, the `==` driver.
    equals_equals: Option<FunctionRef<'db>>,
}

impl<'db> Builtins<'db> {
    fn new(db: &'db dyn crate::Db) -> Self {
        Self {
            db,
            effects: std::cell::RefCell::default(),
            equals_equals: baml_compiler2_hir_ty::callable::lang_function(
                db,
                LangPackage::Baml,
                &["ops"],
                "equals_equals",
            ),
        }
    }

    fn effect(
        &self,
        lookup: &(impl BcuLookup<'db> + ?Sized),
        callee: &Operand,
    ) -> Option<&'static Effect> {
        let func = static_callee(lookup, callee)?;
        *self.effects.borrow_mut().entry(func).or_insert_with(|| {
            let key = match func {
                DeclRef::Source(loc) => {
                    if loc.file(self.db).source_root(self.db).kind(self.db)
                        != SourceRootKind::Stdlib
                    {
                        return None;
                    }
                    crate::native_key_for(self.db, loc)
                }
                // An inherent builtin method's key is its display name; any
                // other external function has no declared effect.
                DeclRef::External(_) => crate::function_display_name(self.db, func),
            };
            EFFECTS
                .iter()
                .find(|(name, _)| *name == key)
                .map(|(_, effect)| effect)
        })
    }
}

/// Union-find over abstract nodes, each with a shared bit and a contents node.
struct Graph<'a, T: TypeInfo + ?Sized> {
    /// Static types: values of immutable types need no tracking.
    types: &'a T,
    parent: Vec<usize>,
    shared: Vec<bool>,
    contents: Vec<Option<usize>>,
    /// Per node: what made it shared, read only by [`coverage`].
    reason: Vec<Reason>,
    /// The reason recorded for anything made shared next.
    cause: Reason,
    locals: usize,
    /// Where the locals of the body being walked start: nonzero only for the
    /// later bodies of a recursive component.
    offset: usize,
}

impl<'a, T: TypeInfo + ?Sized> Graph<'a, T> {
    fn new(locals: usize, types: &'a T) -> Self {
        Self {
            types,
            parent: (0..locals).collect(),
            shared: vec![false; locals],
            contents: vec![None; locals],
            reason: vec![Reason::Parameter; locals],
            cause: Reason::Parameter,
            locals,
            offset: 0,
        }
    }

    fn local(&self, local: usize) -> usize {
        debug_assert!(self.offset + local < self.locals);
        self.offset + local
    }

    fn fresh(&mut self) -> usize {
        let node = self.parent.len();
        self.parent.push(node);
        self.shared.push(false);
        self.contents.push(None);
        self.reason.push(self.cause);
        node
    }

    /// A node for a value that may already be reachable from anywhere.
    fn shared(&mut self) -> usize {
        let node = self.fresh();
        self.shared[node] = true;
        node
    }

    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            let grandparent = self.parent[self.parent[node]];
            self.parent[node] = grandparent;
            node = grandparent;
        }
        node
    }

    fn mark_shared(&mut self, node: usize) {
        let root = self.find(node);
        if !self.shared[root] {
            self.reason[root] = self.cause;
        }
        self.shared[root] = true;
    }

    /// [`Self::shared`], for a value shared for `reason` rather than the cause.
    fn shared_because(&mut self, reason: Reason) -> usize {
        let cause = std::mem::replace(&mut self.cause, reason);
        let node = self.shared();
        self.cause = cause;
        node
    }

    /// The contents node of `node`'s objects, created on first use. A value
    /// that is no object has no contents; reading through one is a type
    /// error the checker already rejected, so it yields a shared node.
    fn contents_of(&mut self, node: Option<usize>) -> usize {
        let Some(node) = node else {
            return self.shared();
        };
        let root = self.find(node);
        if let Some(contents) = self.contents[root] {
            return self.find(contents);
        }
        let contents = self.fresh();
        self.contents[root] = Some(contents);
        contents
    }

    /// The node an operand's value belongs to; `None` when it is no object.
    fn operand(&mut self, operand: &Operand) -> Option<usize> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                (!self.types.immutable(place)).then(|| self.read(place))
            }
            Operand::Constant(constant) => match constant {
                // Immutable: nothing reached through them can change.
                Constant::Int(_)
                | Constant::Float(_)
                | Constant::Bool(_)
                | Constant::Null
                | Constant::OmittedArg
                | Constant::Bigint(_)
                | Constant::String(_)
                | Constant::Function(_)
                | Constant::GenericFunction { .. }
                | Constant::GlobalInitializer(_)
                | Constant::EnumVariant { .. } => None,
                // A global's value is shared by every task.
                Constant::GlobalItem(_) => Some(self.shared_because(Reason::Constant)),
            },
        }
    }

    fn read(&mut self, place: &Place) -> usize {
        match place {
            Place::Local(local) => self.local(local.0),
            Place::Field { base, .. } | Place::Index { base, .. } => {
                let base = self.read(base);
                self.contents_of(Some(base))
            }
            Place::Capture(_) | Place::Deref(_) => self.shared_because(Reason::Cell),
        }
    }

    fn write(&mut self, place: &Place, value: Option<usize>) {
        if self.types.immutable(place) {
            return;
        }
        let into = match place {
            Place::Local(local) => self.local(local.0),
            Place::Field { base, .. } | Place::Index { base, .. } => {
                let base = self.read(base);
                self.contents_of(Some(base))
            }
            Place::Capture(_) | Place::Deref(_) => self.shared_because(Reason::Cell),
        };
        self.flow(Some(into), value);
    }

    fn write_shared(&mut self, place: &Place) {
        let shared = self.shared();
        self.write(place, Some(shared));
    }

    /// `operand`'s value may now be reachable from anywhere.
    fn leak(&mut self, operand: &Operand) {
        let value = self.operand(operand);
        let shared = self.shared();
        self.flow(Some(shared), value);
    }

    /// A call the analysis cannot see through: its arguments and callee leak,
    /// and its result comes from anywhere.
    fn unknown(&mut self, args: &[Operand], destination: &Place, callee: Option<&Operand>) {
        for arg in args.iter().chain(callee) {
            self.leak(arg);
        }
        self.write_shared(destination);
    }

    fn statement(&mut self, kind: &StatementKind) {
        match kind {
            StatementKind::Assign { destination, value } => {
                let value = self.rvalue(value);
                self.write(destination, value);
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::FreshCell { local, .. } => {
                let node = self.local(local.0);
                self.mark_shared(node);
            }
            StatementKind::Intrinsic { op, args } => match op {
                // Logged data goes to the runtime.
                IntrinsicOp::Log(_) | IntrinsicOp::ApplyTraceHook => {
                    for arg in args {
                        self.leak(arg);
                    }
                }
                IntrinsicOp::BindType { .. } | IntrinsicOp::BuiltinTraceHook(_) => {}
            },
            StatementKind::VirtualFieldStore {
                receiver, value, ..
            } => {
                // Field-insensitive: the slot resolved at run time is one of
                // the receiver's fields, all of which are its contents.
                let receiver = self.operand(receiver);
                let value = self.operand(value);
                let contents = Some(self.contents_of(receiver));
                self.flow(contents, value);
            }
            // A global's value is shared by every task.
            StatementKind::StoreGlobal { value, .. } => self.leak(value),
        }
    }

    /// The node an rvalue's result belongs to; `None` when it is no object.
    fn rvalue(&mut self, rvalue: &Rvalue) -> Option<usize> {
        match rvalue {
            Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
                self.operand(operand)
            }
            // The value the caller passed, when it passed one.
            Rvalue::Take(place) => self.operand(&Operand::Copy(place.clone())),
            Rvalue::Array(_, elements) => {
                let array = self.fresh();
                let contents = Some(self.contents_of(Some(array)));
                for element in elements {
                    let element = self.operand(element);
                    self.flow(contents, element);
                }
                Some(array)
            }
            Rvalue::Map(_, _, entries) => {
                let map = self.fresh();
                let contents = Some(self.contents_of(Some(map)));
                for (key, value) in entries {
                    let key = self.operand(key);
                    let value = self.operand(value);
                    self.flow(contents, key);
                    self.flow(contents, value);
                }
                Some(map)
            }
            Rvalue::Aggregate { kind, fields } => {
                let object = self.fresh();
                let contents = Some(self.contents_of(Some(object)));
                for field in fields {
                    let field = self.operand(field);
                    self.flow(contents, field);
                }
                // The collector runs a garbage instance's finalizer in a VM
                // of its own, while the task that built the instance may
                // still hold what its fields hold.
                if let crate::AggregateKind::Class { class, .. } = kind
                    && self.types.may_finalize(*class)
                {
                    let shared = self.shared();
                    self.flow(Some(shared), contents);
                }
                Some(object)
            }
            Rvalue::Uint8Array(_) => Some(self.fresh()),
            Rvalue::VirtualFieldAccess { receiver, .. } => {
                let receiver = self.operand(receiver);
                Some(self.contents_of(receiver))
            }
            // The receiver or wrapped value travels with a callable whose
            // invocation this analysis cannot see.
            Rvalue::MakeBoundMethod { receiver, .. }
            | Rvalue::MakeVirtualBoundMethod { receiver, .. }
            | Rvalue::MakeGenericFunctionFromValue {
                value: receiver, ..
            } => {
                self.leak(receiver);
                Some(self.shared())
            }
            // Captures are cells, already shared.
            Rvalue::MakeClosure { .. }
            | Rvalue::MakeVirtualFunction { .. }
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType { .. }
            | Rvalue::CurrentPackage
            | Rvalue::TraceHookSettings { .. } => Some(self.shared()),
            // Scalars, or a fresh immutable string or bigint, which no access
            // site synchronizes on.
            Rvalue::BinaryOp { .. }
            | Rvalue::UnaryOp { .. }
            | Rvalue::Convert { .. }
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::IsType { .. }
            | Rvalue::IsTypeTag { .. }
            | Rvalue::IsOmitted(_)
            | Rvalue::ConcatStrings(_)
            | Rvalue::SatisfiesBound { .. } => None,
            Rvalue::Heap { op, args } => {
                if let Some(effect) = op
                    .escape_effect()
                    .map(|effect| Effect::from_heap(op.value_arity(), effect))
                    && self.matches_heap_effect(&effect, args)
                {
                    self.apply_builtin(&effect, args)
                } else {
                    for arg in args {
                        self.leak(arg);
                    }
                    Some(self.shared())
                }
            }
        }
    }

    /// Whether `args` satisfy a heap op's escape effect preconditions: exact
    /// arity, non-empty receiver, and (when `compares_keys` is set) primitive
    /// map keys on a receiver place so no user `Hash`/`Equals` runs.
    fn matches_heap_effect(&self, effect: &Effect, args: &[Operand]) -> bool {
        if args.len() != effect.arity || args.is_empty() {
            return false;
        }
        if effect.compares_keys {
            let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
                return false;
            };
            if !self.types.primitive_map_keys(receiver) {
                return false;
            }
        }
        true
    }

    fn operand_is_immutable(&self, value: &Operand) -> bool {
        match value {
            Operand::Constant(Constant::GlobalItem(_)) => false,
            Operand::Constant(_) => true,
            Operand::Copy(place) | Operand::Move(place) => self.types.immutable(place),
        }
    }

    /// Apply a [`Terminator::HeapCall`]'s escape effect (if modeled) or fall
    /// back conservatively to leaking its operands and writing a shared result.
    fn apply_heap_call(
        &mut self,
        op: CallHeapOp,
        type_args: &[Operand],
        args: &[Operand],
        destination: &Place,
    ) {
        if type_args.is_empty()
            && op == CallHeapOp::Fallible(FallibleHeapOp::EqualsEquals)
            && args.len() == 2
            && args.iter().any(|value| self.operand_is_immutable(value))
        {
            // Reads both operands; the result is a bool.
            return;
        }
        if type_args.is_empty()
            && let Some(effect) = op
                .escape_effect()
                .map(|effect| Effect::from_heap(op.value_arity(), effect))
            && self.matches_heap_effect(&effect, args)
        {
            let result = self.apply_builtin(&effect, args);
            self.write(destination, result);
            return;
        }
        for ta in type_args {
            self.leak(ta);
        }
        self.unknown(args, destination, None);
    }

    /// Apply a builtin's effect to arguments [`Walker::matches_builtin`]
    /// accepted, returning the node its result belongs to.
    fn apply_builtin(&mut self, effect: &Effect, args: &[Operand]) -> Option<usize> {
        if let Returns::FreshHolding(elements) = &effect.returns {
            let holder = self.fresh();
            let contents = Some(self.contents_of(Some(holder)));
            for &element in *elements {
                let element = self.operand(&args[element]);
                self.flow(contents, element);
            }
            return Some(holder);
        }
        // An immutable receiver (a string) holds no objects: no contents.
        let receiver = self.operand(&args[0]);
        let contents = receiver.map(|receiver| self.contents_of(Some(receiver)));
        if effect.leaks_contents
            && let Some(contents) = contents
        {
            self.mark_shared(contents);
        }
        for &kept in effect.keeps {
            if contents.is_some() {
                let value = self.operand(&args[kept]);
                self.flow(contents, value);
            } else {
                // Kept by something this graph does not name.
                self.leak(&args[kept]);
            }
        }
        match &effect.returns {
            Returns::Nothing => None,
            Returns::Element => contents,
            Returns::FreshHolding(_) => unreachable!("returned above"),
            Returns::Fresh(sources) => {
                let copy = self.fresh();
                let copy_contents = Some(self.contents_of(Some(copy)));
                self.flow(copy_contents, contents);
                for &source in *sources {
                    let source = self.operand(&args[source]);
                    let source_contents = Some(self.contents_of(source));
                    self.flow(copy_contents, source_contents);
                }
                Some(copy)
            }
        }
    }

    /// The summary of the body whose locals start at `offset`, as a callee
    /// with `arity` parameters, before its parameters are classified.
    fn summary(&mut self, offset: usize, arity: usize) -> Summary {
        let resolved = self.resolve();
        let roots: Vec<usize> = (0..=arity.min(self.locals.saturating_sub(offset + 1)))
            .map(|local| resolved.roots[offset + local])
            .collect();
        let mut compact: FxHashMap<usize, usize> = FxHashMap::default();
        let mut order = Vec::new();
        let mut pending = roots.clone();
        while let Some(node) = pending.pop() {
            if compact.contains_key(&node) {
                continue;
            }
            compact.insert(node, order.len());
            order.push(node);
            pending.extend(resolved.contents[node]);
        }
        Summary {
            nodes: order
                .iter()
                .map(|&node| {
                    (
                        resolved.shared[node],
                        resolved.contents[node].map(|contents| compact[&contents]),
                    )
                })
                .collect(),
            params: roots[1..].iter().map(|root| compact[root]).collect(),
            ret: compact[&roots[0]],
        }
    }

    /// A call to a summarized callee: a fresh copy of its graph, joined to the
    /// arguments and the destination.
    fn apply_summary(&mut self, summary: &Summary, args: &[Operand], destination: &Place) {
        let copies: Vec<usize> = summary
            .nodes
            .iter()
            .map(|&(shared, _)| if shared { self.shared() } else { self.fresh() })
            .collect();
        for (node, &(_, contents)) in summary.nodes.iter().enumerate() {
            if let Some(contents) = contents {
                let inner = self.contents_of(Some(copies[node]));
                self.union(inner, copies[contents]);
            }
        }
        for (arg, &param) in args.iter().zip(&summary.params) {
            let value = self.operand(arg);
            self.flow(Some(copies[param]), value);
        }
        self.write(destination, Some(copies[summary.ret]));
    }

    /// `value` may now be held wherever `into` is.
    fn flow(&mut self, into: Option<usize>, value: Option<usize>) {
        if let (Some(into), Some(value)) = (into, value) {
            self.union(into, value);
        }
    }

    fn union(&mut self, a: usize, b: usize) {
        let mut pending = vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            let (a, b) = (self.find(a), self.find(b));
            if a == b {
                continue;
            }
            self.parent[b] = a;
            if !self.shared[a] && self.shared[b] {
                self.reason[a] = self.reason[b];
            }
            self.shared[a] |= self.shared[b];
            match (self.contents[a], self.contents[b]) {
                (Some(x), Some(y)) => pending.push((x, y)),
                (None, Some(y)) => self.contents[a] = Some(y),
                (_, None) => {}
            }
        }
    }

    /// Resolve every node to its root and push sharing into contents, with
    /// each node's locality conditioned on the `arity` parameters.
    fn finish(mut self, arity: usize) -> EscapeFacts {
        let params = arity.min(self.locals.saturating_sub(1));
        // Beyond the mask, a parameter's argument may already be shared.
        for local in MASKED_PARAMS + 1..=params {
            self.mark_shared(local);
        }
        let resolved = self.resolve();
        let needs = resolved.param_needs(params.min(MASKED_PARAMS));
        EscapeFacts {
            twin_needs: Vec::new(),
            call_args: Vec::new(),
            local_node: resolved.roots[..self.locals].to_vec(),
            shared: needs.iter().map(|&needs| needs != 0).collect(),
            contents: resolved.contents,
            needs,
        }
    }

    /// Every node's root, and per root its contents and whether sharing
    /// reaches it, from itself or from any node whose contents it is.
    fn resolve(&mut self) -> Resolved {
        let nodes = self.parent.len();
        let roots: Vec<usize> = (0..nodes).map(|node| self.find(node)).collect();
        let mut contents: Vec<Option<usize>> = vec![None; nodes];
        for node in 0..nodes {
            if let Some(inner) = self.contents[node] {
                contents[roots[node]] = Some(roots[inner]);
            }
        }
        let mut shared = vec![false; nodes];
        let mut reasons = self.reason.clone();
        let mut pending: Vec<usize> = (0..nodes)
            .filter(|&node| self.shared[node])
            .map(|node| roots[node])
            .collect();
        for &node in &pending {
            shared[node] = true;
        }
        // What an object holds is shared for the reason the object is.
        while let Some(node) = pending.pop() {
            if let Some(inner) = contents[node]
                && !std::mem::replace(&mut shared[inner], true)
            {
                reasons[inner] = reasons[node];
                pending.push(inner);
            }
        }
        Resolved {
            roots,
            shared,
            contents,
            reasons,
        }
    }
}

/// A graph's nodes after union-find, with sharing propagated.
struct Resolved {
    roots: Vec<usize>,
    shared: Vec<bool>,
    contents: Vec<Option<usize>>,
    reasons: Vec<Reason>,
}

impl Resolved {
    /// Per node, the first `params` parameters it is thread-local given: a
    /// node is reachable from a parameter's argument when it is the
    /// parameter's node or within its contents, and marking that parameter
    /// shared would make exactly those nodes shared.
    fn param_needs(&self, params: usize) -> Vec<u64> {
        let mut needs: Vec<u64> = self
            .shared
            .iter()
            .map(|&shared| if shared { NEVER } else { 0 })
            .collect();
        for param in 1..=params {
            let bit = 1 << (param - 1);
            let mut node = Some(self.roots[param]);
            while let Some(current) = node {
                if needs[current] & bit != 0 {
                    break;
                }
                needs[current] |= bit;
                node = self.contents[current];
            }
        }
        needs
    }
}

// ============================================================================
// Salsa-Free Linked Escape Analysis (`EscapeOracle`)
// ============================================================================

/// Read-only, Salsa-free oracle supplying the type and callee metadata
/// escape analysis needs across a linked MIR program.
pub trait EscapeOracle {
    /// Whether an instance of `class` may have a `cleanup` finalizer.
    fn class_may_finalize(&self, class: TypeDefId) -> bool;

    /// Whether slot `field` of `class` holds an immutable value.
    fn field_is_immutable(&self, class: TypeDefId, field: usize) -> bool;

    /// Whether slot `field` of `class` holds a map with primitive keys.
    fn field_has_primitive_map_keys(&self, class: TypeDefId, field: usize) -> bool;

    /// The declared builtin effect of `func`, if it is a modeled VM builtin.
    fn builtin_effect(&self, func: FuncId) -> Option<&'static Effect>;

    /// Whether `func` is `baml.ops.equals_equals`.
    fn is_equals_equals(&self, func: FuncId) -> bool;

    /// Whether `func` is a compiled bytecode function (eligible for locality
    /// mask arguments at call sites).
    fn is_bytecode_function(&self, func: FuncId) -> bool;
}

/// Look up the declared escape effect for a VM builtin's `native_key`.
pub fn lookup_effect(native_key: &str) -> Option<&'static Effect> {
    EFFECTS
        .iter()
        .find(|(name, _)| *name == native_key)
        .map(|(_, effect)| effect)
}

/// Whether a class field's lowered runtime type holds only immutable values
/// (matching `immutable_ty(&baml_type::Ty)`).
pub fn field_ty_is_immutable(ty: &RuntimeTy) -> bool {
    immutable_value(ty)
}

/// Whether a class field's lowered runtime type is a map with primitive keys.
pub fn field_ty_has_primitive_map_keys(ty: &RuntimeTy) -> bool {
    matches!(ty, RuntimeTy::Map { key, .. } if is_primitive(key))
}

struct OracleTypes<'a, O: EscapeOracle + ?Sized> {
    oracle: &'a O,
    body: &'a MirFunctionBody,
}

impl<'a, O: EscapeOracle + ?Sized> OracleTypes<'a, O> {
    fn local_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(local) if !self.body.locals[local.0].is_captured => {
                Some(&self.body.locals[local.0].ty)
            }
            _ => None,
        }
    }
}

impl<O: EscapeOracle + ?Sized> TypeInfo for OracleTypes<'_, O> {
    fn may_finalize(&self, class: TypeDefId) -> bool {
        self.oracle.class_may_finalize(class)
    }

    fn immutable(&self, place: &Place) -> bool {
        match place {
            Place::Local(local) => {
                let decl = &self.body.locals[local.0];
                !decl.is_captured && immutable(&decl.ty)
            }
            Place::Deref(crate::CellId::Local(local)) => immutable(&self.body.locals[local.0].ty),
            Place::Field { base, field } => {
                if let Place::Local(_) = base.as_ref()
                    && let Some(RuntimeTy::Class(class_id, _)) = self.local_ty(base)
                {
                    self.oracle.field_is_immutable(*class_id, *field)
                } else {
                    false
                }
            }
            Place::Index { base, .. } => match self.local_ty(base) {
                Some(RuntimeTy::List(element)) => immutable(element),
                Some(RuntimeTy::Map { value, .. }) => immutable(value),
                _ => false,
            },
            Place::Capture(_) | Place::Deref(crate::CellId::Capture(_)) => false,
        }
    }

    fn primitive_map_keys(&self, place: &Place) -> bool {
        match place {
            Place::Field { base, field } => {
                if let Place::Local(_) = base.as_ref()
                    && let Some(RuntimeTy::Class(class_id, _)) = self.local_ty(base)
                {
                    self.oracle.field_has_primitive_map_keys(*class_id, *field)
                } else {
                    false
                }
            }
            _ => {
                matches!(self.local_ty(place), Some(RuntimeTy::Map { key, .. }) if is_primitive(key))
            }
        }
    }
}

fn static_callee_id(callee: &Operand) -> Option<FuncId> {
    match callee {
        Operand::Constant(Constant::Function(func) | Constant::GenericFunction { func, .. }) => {
            Some(*func)
        }
        _ => None,
    }
}

fn direct_callee_ids(function: &MirFunction, visit: &mut impl FnMut(FuncId)) {
    if let MirFunctionKind::Bytecode(body) = &function.kind {
        for block in &body.blocks {
            if let Some(Terminator::Call { callee, .. }) = &block.terminator
                && let Some(fid) = static_callee_id(callee)
            {
                visit(fid);
            }
        }
    }
    for lambda in &function.lambdas {
        direct_callee_ids(lambda, visit);
    }
}

struct OracleWalker<'a, O: EscapeOracle + ?Sized> {
    oracle: &'a O,
    summaries: &'a [Option<Summary>],
    component: Option<&'a FxHashMap<FuncId, (usize, usize)>>,
    types: &'a OracleTypes<'a, O>,
}

impl<O: EscapeOracle + ?Sized> OracleWalker<'_, O> {
    fn terminator<T: TypeInfo + ?Sized>(&self, graph: &mut Graph<'_, T>, terminator: &Terminator) {
        match terminator {
            Terminator::Goto { .. }
            | Terminator::Branch { .. }
            | Terminator::Switch { .. }
            | Terminator::Return
            | Terminator::Unreachable => {}
            Terminator::NarrowBind {
                source,
                destination,
                ..
            } => {
                let value = graph.operand(source);
                let destination = graph.local(destination.0);
                graph.flow(Some(destination), value);
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                ..
            } => {
                let positional = !has_trace;
                let values = args.get(*ntypeargs..).unwrap_or_default();
                let fid = static_callee_id(callee);
                if positional && self.compares_against_immutable(fid, values) {
                    // Reads both operands; the result is a bool.
                } else if let Some(effect) = fid
                    .and_then(|f| self.oracle.builtin_effect(f))
                    .filter(|effect| positional && self.matches_builtin(effect, values))
                {
                    let result = graph.apply_builtin(effect, values);
                    graph.write(destination, result);
                } else if let Some(&(offset, arity)) = fid
                    .and_then(|f| self.component?.get(&f))
                    .filter(|&&(_, arity)| positional && arity == values.len())
                {
                    for (index, value) in values.iter().take(arity).enumerate() {
                        let value = graph.operand(value);
                        graph.flow(Some(offset + 1 + index), value);
                    }
                    graph.write(destination, Some(offset));
                } else if let Some(summary) = fid
                    .filter(|f| self.component.is_none_or(|c| !c.contains_key(f)))
                    .and_then(|f| self.summaries.get(f.as_usize())?.as_ref())
                    .filter(|summary| positional && summary.params.len() == values.len())
                {
                    graph.apply_summary(summary, values, destination);
                } else {
                    graph.unknown(args, destination, Some(callee));
                }
            }
            Terminator::CallValue {
                callee,
                args,
                destination,
                ..
            } => graph.unknown(args, destination, Some(callee)),
            Terminator::VirtualCall {
                args, destination, ..
            } => graph.unknown(args, destination, None),
            Terminator::Spawn { plan, future, .. } => {
                graph.leak(plan);
                graph.write_shared(future);
            }
            Terminator::Await { destination, .. } => graph.write_shared(destination),
            Terminator::Throw { value } => graph.leak(value),
            Terminator::Rethrow { value, context } => {
                graph.leak(value);
                graph.leak(context);
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                ..
            } => graph.apply_heap_call(*op, type_args, args, destination),
        }
    }

    fn compares_against_immutable(&self, fid: Option<FuncId>, values: &[Operand]) -> bool {
        fid.is_some_and(|f| self.oracle.is_equals_equals(f))
            && values.len() == 2
            && values.iter().any(|value| match value {
                Operand::Constant(Constant::GlobalItem(_)) => false,
                Operand::Constant(_) => true,
                Operand::Copy(place) | Operand::Move(place) => self.types.immutable(place),
            })
    }

    fn matches_builtin(&self, effect: &Effect, args: &[Operand]) -> bool {
        let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
            return false;
        };
        args.len() == effect.arity
            && (!effect.compares_keys || self.types.primitive_map_keys(receiver))
    }
}

fn walk_oracle<'a, O: EscapeOracle + ?Sized>(
    graph: &mut Graph<'a, OracleTypes<'a, O>>,
    oracle: &'a O,
    summaries: &'a [Option<Summary>],
    body: &'a MirFunctionBody,
    component: Option<&'a FxHashMap<FuncId, (usize, usize)>>,
) {
    let walker = OracleWalker {
        oracle,
        summaries,
        component,
        types: graph.types,
    };
    graph.cause = Reason::Captured;
    for (index, decl) in body.locals.iter().enumerate() {
        if decl.is_captured {
            let node = graph.local(index);
            graph.mark_shared(node);
        }
    }
    graph.cause = Reason::Handler;
    for (_, landing) in body.handlers() {
        let (error, context) = (
            graph.local(landing.error_local.0),
            graph.local(landing.context_local.0),
        );
        graph.mark_shared(error);
        graph.mark_shared(context);
    }
    for (block_index, block) in body.blocks.iter().enumerate() {
        for (statement_index, statement) in block.statements.iter().enumerate() {
            graph.cause = Reason::At {
                block: block_index,
                statement: Some(statement_index),
            };
            graph.statement(&statement.kind);
        }
        if let Some(terminator) = &block.terminator {
            graph.cause = Reason::At {
                block: block_index,
                statement: None,
            };
            walker.terminator(graph, terminator);
        }
    }
    graph.cause = Reason::Parameter;
}

/// Compute bottom-up interprocedural escape [`Summary`] values for all
/// `FuncId(0..num_funcs)` in a linked MIR program with zero Salsa queries.
///
/// Strongly connected components are visited in reverse topological order
/// (callees before callers); recursive components are solved together in one
/// shared unification graph, matching `component_summaries_tracked`.
pub fn compute_linked_summaries<'a, O: EscapeOracle + ?Sized>(
    num_funcs: usize,
    get_func: impl Fn(FuncId) -> Option<&'a MirFunction>,
    oracle: &O,
) -> Vec<Option<Summary>> {
    let edges: Vec<Vec<usize>> = (0..num_funcs)
        .map(|idx| {
            let fid = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
            let mut callees = Vec::new();
            if let Some(mir) = get_func(fid) {
                direct_callee_ids(mir, &mut |callee| {
                    let target = callee.as_usize();
                    if target < num_funcs {
                        callees.push(target);
                    }
                });
            }
            callees
        })
        .collect();

    let sccs = baml_compiler2_hir_ty::globals::strongly_connected_components(&edges);
    let mut summaries: Vec<Option<Summary>> = vec![None; num_funcs];

    for mut scc in sccs {
        let is_recursive = scc.len() > 1 || edges[scc[0]].contains(&scc[0]);
        if !is_recursive {
            let idx = scc[0];
            let fid = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
            let Some(mir) = get_func(fid) else {
                continue;
            };
            let MirFunctionKind::Bytecode(body) = &mir.kind else {
                continue;
            };
            let types = OracleTypes { oracle, body };
            let mut graph = Graph::new(body.locals.len(), &types);
            walk_oracle(&mut graph, oracle, &summaries, body, None);
            summaries[idx] = Some(graph.summary(0, mir.arity));
            continue;
        }

        // Deterministic node numbering inside multi-function recursive SCCs.
        scc.sort_unstable();
        let members: Vec<(FuncId, &MirFunction, &MirFunctionBody)> = scc
            .iter()
            .filter_map(|&idx| {
                let fid = FuncId::new(u32::try_from(idx).expect("funcs fit u32"));
                let mir = get_func(fid)?;
                let MirFunctionKind::Bytecode(body) = &mir.kind else {
                    return None;
                };
                Some((fid, mir, body))
            })
            .collect();
        if members.is_empty() {
            continue;
        }

        let types: Vec<OracleTypes<'_, O>> = members
            .iter()
            .map(|&(_, _, body)| OracleTypes { oracle, body })
            .collect();
        let mut offsets: FxHashMap<FuncId, (usize, usize)> =
            FxHashMap::with_capacity_and_hasher(members.len(), FxBuildHasher);
        let mut total = 0;
        for &(fid, mir, body) in &members {
            offsets.insert(fid, (total, mir.arity));
            total += body.locals.len();
        }
        let mut graph = Graph::new(total, &types[0]);
        for (index, &(fid, _, body)) in members.iter().enumerate() {
            graph.offset = offsets[&fid].0;
            graph.types = &types[index];
            walk_oracle(&mut graph, oracle, &summaries, body, Some(&offsets));
        }
        let component_results: Vec<(usize, Summary)> = members
            .iter()
            .map(|&(fid, mir, _)| (fid.as_usize(), graph.summary(offsets[&fid].0, mir.arity)))
            .collect();
        for (idx, summary) in component_results {
            summaries[idx] = Some(summary);
        }
    }

    summaries
}

/// Salsa-free counterpart to [`analyze`] for emitting a linked MIR program.
pub fn analyze_with_oracle<O: EscapeOracle + ?Sized>(
    oracle: &O,
    summaries: &[Option<Summary>],
    body: &MirFunctionBody,
    arity: usize,
) -> EscapeFacts {
    let types = OracleTypes { oracle, body };
    let mut graph = Graph::new(body.locals.len(), &types);
    walk_oracle(&mut graph, oracle, summaries, body, None);
    let mut facts = graph.finish(arity);

    let calls: Vec<_> = body
        .blocks
        .iter()
        .map(|block| match &block.terminator {
            Some(Terminator::Call {
                has_trace: false,
                callee,
                args,
                ntypeargs,
                ..
            }) => Some((callee, args.get(*ntypeargs..).unwrap_or_default())),
            _ => None,
        })
        .collect();
    facts.twin_needs = calls
        .iter()
        .map(|call| match call {
            Some((callee, values))
                if static_callee_id(callee)
                    .and_then(|f| oracle.builtin_effect(f))
                    .is_some_and(|effect| effect.arity > 0) =>
            {
                match values.first() {
                    Some(Operand::Copy(receiver) | Operand::Move(receiver)) => {
                        facts.object_needs(receiver)
                    }
                    _ => NEVER,
                }
            }
            _ => NEVER,
        })
        .collect();
    facts.call_args = calls
        .iter()
        .map(|call| {
            let (callee, values) = call.as_ref()?;
            let fid = static_callee_id(callee)?;
            if !oracle.is_bytecode_function(fid) || oracle.builtin_effect(fid).is_some() {
                return None;
            }
            let needs: Box<[u64]> = values
                .iter()
                .map(|value| match value {
                    Operand::Copy(place) | Operand::Move(place) if !types.immutable(place) => {
                        facts.operand_needs(value)
                    }
                    _ => NEVER,
                })
                .collect();
            needs.iter().any(|&needs| needs != NEVER).then_some(needs)
        })
        .collect();
    facts
}
