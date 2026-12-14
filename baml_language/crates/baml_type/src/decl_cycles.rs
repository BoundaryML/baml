//! Type-alias recursion detection and declaration cycle diagnostics.
//!
//! Subtyping and equivalence live in the canonical algebra
//! ([`crate::normalize`], driven by a a [`crate::normalize::TypeContext`] context); this
//! module holds the two things that are *not* part of that relation:
//!
//! - recursive-alias detection (now `ResolvedAliases::from_aliases` in
//!   `baml_type`): which type aliases are self-referential, so
//!   runtime lowering ([`crate::ResolvedAliases`]) knows which to keep opaque
//!   rather than expand.
//! - [`find_invalid_alias_cycles`] / [`find_invalid_class_cycles`]: the

use std::{
    borrow::Cow,
    collections::{BTreeSet, HashMap, HashSet},
};

use baml_base::Name;

use crate::{DeclName, ParamTy, Ty};

// ═══════════════════════════════════════════════════════════════════════════
// RECURSIVE ALIAS DETECTION
// ═══════════════════════════════════════════════════════════════════════════

// ═══════════════════════════════════════════════════════════════════════════
// INVALID CYCLE DETECTION (Tarjan's SCC + structural edges)
// ═══════════════════════════════════════════════════════════════════════════
//
// Mirrors the approach in `baml_compiler_tir/src/cycles.rs`:
// 2. Find SCCs via Tarjan's algorithm (deterministic ordering).

///
///
/// Returns a set of qualified type names that should receive cycle diagnostics.
///
/// Any Tarjan SCC containing a generic alias is unconditionally rejected
/// (alias-level recursion on generic aliases is forbidden; class-mediated
/// recursion like `type Expr<T> = Lit<T> | Add<T>` is not an alias cycle).
/// Non-generic aliases follow the existing productivity rule (`Json` allowed).
pub fn find_invalid_alias_cycles(aliases: &HashMap<DeclName, Ty>) -> HashSet<DeclName> {
    find_invalid_alias_cycles_with_generics(aliases, &HashSet::new())
}

pub fn find_invalid_alias_cycles_with_generics(
    aliases: &HashMap<DeclName, Ty>,
    generic_aliases: &HashSet<DeclName>,
) -> HashSet<DeclName> {
    find_invalid_alias_cycles_impl(aliases, generic_aliases, &HashMap::new())
}

/// Like [`find_invalid_alias_cycles_with_generics`], but also receives generic
/// alias `(params, rhs)` templates so productivity analysis evaluates
/// instantiated generic alias bodies (e.g. `type Id<T> = T; type Bad = Id<Bad>`
/// is rejected as non-productive while `type Wrap<T> = T[]; type Ok = Wrap<Ok>`
/// is accepted).
///
/// `aliases` may contain both non-generic aliases and generic aliases (whose
/// entries may include bound types for SCC detection); any alias present in
/// `generic_alias_templates` is treated as a generic alias for the generic-SCC
/// rule.
pub fn find_invalid_alias_cycles_with_generic_templates(
    aliases: &HashMap<DeclName, Ty>,
    generic_alias_templates: &HashMap<DeclName, (Vec<ParamTy>, Ty)>,
) -> HashSet<DeclName> {
    let generic_aliases: HashSet<DeclName> = generic_alias_templates.keys().cloned().collect();
    let graph_aliases: Cow<'_, HashMap<DeclName, Ty>> = if generic_alias_templates
        .keys()
        .any(|name| !aliases.contains_key(name))
    {
        let mut combined = aliases.clone();
        for (name, (_, body)) in generic_alias_templates {
            combined.entry(name.clone()).or_insert_with(|| body.clone());
        }
        Cow::Owned(combined)
    } else {
        Cow::Borrowed(aliases)
    };
    find_invalid_alias_cycles_impl(&graph_aliases, &generic_aliases, generic_alias_templates)
}

fn cyclic_generic_sccs(
    sccs: &[Vec<DeclName>],
    is_generic: impl Fn(&DeclName) -> bool,
) -> HashSet<DeclName> {
    sccs.iter()
        .filter(|scc| scc.iter().any(&is_generic))
        .flatten()
        .cloned()
        .collect()
}

fn find_invalid_alias_cycles_impl(
    aliases: &HashMap<DeclName, Ty>,
    generic_aliases: &HashSet<DeclName>,
    generic_alias_templates: &HashMap<DeclName, (Vec<ParamTy>, Ty)>,
) -> HashSet<DeclName> {
    let graph = build_alias_graph(aliases);

    // 2. Find SCCs via Tarjan's (deterministic, only real cycles)
    let sccs = Tarjan::components(&graph);
    let cyclic_generic_aliases = cyclic_generic_sccs(&sccs, |n| generic_aliases.contains(n));
    let productive = productive_aliases(aliases, generic_alias_templates, &cyclic_generic_aliases);

    sccs.into_iter()
        .filter(|scc| {
            scc.iter().any(|name| generic_aliases.contains(name))
                || !scc.iter().all(|name| productive.contains(name))
        })
        .flatten()
        .collect()
}

fn build_alias_graph(aliases: &HashMap<DeclName, Ty>) -> HashMap<DeclName, HashSet<DeclName>> {
    aliases
        .iter()
        .map(|(alias_name, ty)| {
            let (mut deps, guarded) = extract_type_alias_deps(ty, aliases);
            deps.extend(guarded);
            (alias_name.clone(), deps)
        })
        .collect()
}

struct ProductivityCtx<'a> {
    aliases: &'a HashMap<DeclName, Ty>,
    generic_alias_templates: &'a HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    cyclic_generic_aliases: &'a HashSet<DeclName>,
    known: &'a HashSet<DeclName>,
    memo: HashMap<(DeclName, Box<[bool]>), bool>,
}

impl ProductivityCtx<'_> {
    fn is_alias_productive(&self, qn: &DeclName) -> bool {
        !self.cyclic_generic_aliases.contains(qn)
            && (!self.aliases.contains_key(qn) || self.known.contains(qn))
    }

    /// Evaluate whether `ty` has a finite value under the current `known`
    /// productive set and type-parameter environment `(env_params, env_vals)`.
    ///
    /// Returns `(is_productive, hit_cycle)` so partial results encountering a
    /// `visiting` back-edge are never memoized.
    fn eval(
        &mut self,
        ty: &Ty,
        env_params: &[ParamTy],
        env_vals: &[bool],
        visiting: &mut HashSet<DeclName>,
    ) -> (bool, bool) {
        match ty {
            Ty::TypeVar(param) => (
                env_params
                    .iter()
                    .zip(env_vals)
                    .find_map(|(p, &v)| (p == param).then_some(v))
                    .unwrap_or(true),
                false,
            ),
            Ty::TypeAlias(qn) => (self.is_alias_productive(qn), false),
            Ty::GenericTypeAlias(qn, args) => {
                if self.cyclic_generic_aliases.contains(qn) {
                    return (false, false);
                }
                if visiting.contains(qn) {
                    return (false, true);
                }
                let Some((params, body)) = self.generic_alias_templates.get(qn) else {
                    return (self.is_alias_productive(qn), false);
                };
                if params.len() != args.len() {
                    // Malformed arity is reported separately; treat like `Ty::Error`.
                    return (true, false);
                }
                let mut arg_vals = Vec::with_capacity(args.len());
                let mut args_hit_cycle = false;
                for arg in args {
                    let (val, c) = self.eval(arg, env_params, env_vals, visiting);
                    args_hit_cycle |= c;
                    arg_vals.push(val);
                }
                let key = (qn.clone(), arg_vals.into_boxed_slice());
                if let Some(&cached) = self.memo.get(&key) {
                    return (cached, args_hit_cycle);
                }
                visiting.insert(qn.clone());
                let (result, body_hit_cycle) = self.eval(body, params, &key.1, visiting);
                visiting.remove(qn);
                if !body_hit_cycle {
                    self.memo.insert(key, result);
                }
                (result, args_hit_cycle || body_hit_cycle)
            }
            Ty::Union(members) => {
                let mut hit_cycle = false;
                for member in members {
                    let (is_prod, c) = self.eval(member, env_params, env_vals, visiting);
                    hit_cycle |= c;
                    if is_prod {
                        return (true, hit_cycle);
                    }
                }
                (false, hit_cycle)
            }
            Ty::Tuple(elements) => {
                let mut hit_cycle = false;
                for element in elements {
                    let (is_prod, c) = self.eval(element, env_params, env_vals, visiting);
                    hit_cycle |= c;
                    if !is_prod {
                        return (false, hit_cycle);
                    }
                }
                (true, hit_cycle)
            }
            Ty::Never => (false, false),
            _ => (true, false),
        }
    }
}

fn productive_aliases(
    aliases: &HashMap<DeclName, Ty>,
    generic_alias_templates: &HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    cyclic_generic_aliases: &HashSet<DeclName>,
) -> HashSet<DeclName> {
    let mut known = HashSet::new();
    let mut visiting = HashSet::new();
    loop {
        let mut ctx = ProductivityCtx {
            aliases,
            generic_alias_templates,
            cyclic_generic_aliases,
            known: &known,
            memo: HashMap::new(),
        };
        let found: Vec<DeclName> = aliases
            .iter()
            .filter(|(name, _)| {
                !ctx.known.contains(*name) && !generic_alias_templates.contains_key(*name)
            })
            .filter(|(_, ty)| ctx.eval(ty, &[], &[], &mut visiting).0)
            .map(|(name, _)| name.clone())
            .collect();
        if found.is_empty() {
            return known;
        }
        known.extend(found);
    }
}

/// Extract type alias dependencies from a resolved type.
///
fn extract_type_alias_deps(
    ty: &Ty,
    aliases: &HashMap<DeclName, Ty>,
) -> (HashSet<DeclName>, HashSet<DeclName>) {
    fn visit(
        ty: &Ty,
        aliases: &HashMap<DeclName, Ty>,
        unguarded: &mut HashSet<DeclName>,
        guarded: &mut HashSet<DeclName>,
        in_guard: bool,
    ) {
        match ty {
            Ty::TypeAlias(qn) if aliases.contains_key(qn) => {
                if in_guard {
                    guarded.insert(qn.clone());
                } else {
                    unguarded.insert(qn.clone());
                }
            }
            Ty::GenericTypeAlias(qn, args) => {
                if aliases.contains_key(qn) {
                    if in_guard {
                        guarded.insert(qn.clone());
                    } else {
                        unguarded.insert(qn.clone());
                    }
                }
                for arg in args {
                    visit(arg, aliases, unguarded, guarded, in_guard);
                }
            }
            Ty::List(inner) => {
                visit(inner, aliases, unguarded, guarded, true);
            }
            Ty::Map { key, value, .. } => {
                visit(key, aliases, unguarded, guarded, true);
                visit(value, aliases, unguarded, guarded, true);
            }
            Ty::Union(members) => {
                for m in members {
                    visit(m, aliases, unguarded, guarded, in_guard);
                }
            }
            Ty::Tuple(elements) => {
                for e in elements {
                    visit(e, aliases, unguarded, guarded, true);
                }
            }
            Ty::Class(_, type_args) => {
                // Nominal type_args are pass-through for cycle classification.
                // so their generic arguments inherit the surrounding context.
                for t in type_args {
                    visit(t, aliases, unguarded, guarded, in_guard);
                }
            }
            Ty::Interface(_, type_args, associated_bindings) => {
                for t in type_args {
                    visit(t, aliases, unguarded, guarded, in_guard);
                }
                for (_, ty) in associated_bindings {
                    visit(ty, aliases, unguarded, guarded, in_guard);
                }
            }
            Ty::AssociatedTypeProjection {
                base, interface, ..
            } => {
                visit(base, aliases, unguarded, guarded, in_guard);
                for ty in interface.tys() {
                    visit(ty, aliases, unguarded, guarded, in_guard);
                }
            }
            Ty::Function {
                params,
                ret,
                throws,
                ..
            } => {
                for param in params {
                    visit(&param.ty, aliases, unguarded, guarded, in_guard);
                }
                visit(ret, aliases, unguarded, guarded, in_guard);
                visit(throws, aliases, unguarded, guarded, in_guard);
            }
            _ => {}
        }
    }

    let mut unguarded = HashSet::new();
    let mut guarded = HashSet::new();
    visit(ty, aliases, &mut unguarded, &mut guarded, false);
    (unguarded, guarded)
}

// ── Tarjan's SCC ─────────────────────────────────────────────────────────────
//
// Adapted from `baml_compiler_tir/src/cycles.rs` — deterministic ordering
// via sorted traversal, component reversal, and rotation to minimum element.

/// State of each node for Tarjan's algorithm.
#[derive(Clone, Copy)]
struct NodeState {
    index: usize,
    low_link: usize,
    on_stack: bool,
}

/// Tarjan's strongly connected components algorithm.
///
/// Only returns real cycles (multi-node SCCs or single nodes with self-loops).
/// Components are sorted deterministically.
struct Tarjan<'g> {
    graph: &'g HashMap<DeclName, HashSet<DeclName>>,
    index: usize,
    stack: Vec<DeclName>,
    state: HashMap<DeclName, NodeState>,
    components: Vec<Vec<DeclName>>,
}

impl<'g> Tarjan<'g> {
    const UNVISITED: usize = usize::MAX;

    fn components(graph: &'g HashMap<DeclName, HashSet<DeclName>>) -> Vec<Vec<DeclName>> {
        let mut tarjan = Self {
            graph,
            index: 0,
            stack: Vec::new(),
            state: graph
                .keys()
                .map(|node| {
                    (
                        node.clone(),
                        NodeState {
                            index: Self::UNVISITED,
                            low_link: Self::UNVISITED,
                            on_stack: false,
                        },
                    )
                })
                .collect(),
            components: Vec::new(),
        };

        // Sort nodes for deterministic traversal order.
        let mut nodes: Vec<_> = graph.keys().cloned().collect();
        nodes.sort();

        for node in &nodes {
            if tarjan.state[node].index == Self::UNVISITED {
                tarjan.strong_connect(node);
            }
        }

        // Sort components by first element for deterministic output.
        tarjan.components.sort_by(|a, b| a[0].cmp(&b[0]));

        tarjan.components
    }

    fn strong_connect(&mut self, node_id: &DeclName) {
        let mut node = NodeState {
            index: self.index,
            low_link: self.index,
            on_stack: true,
        };
        self.index += 1;
        self.state.insert(node_id.clone(), node);
        self.stack.push(node_id.clone());

        // Sort successors for deterministic DFS order.
        let mut successors: Vec<_> = self.graph[node_id].iter().collect();
        successors.sort();

        for successor_id in successors {
            let mut successor = self.state[successor_id];
            if successor.index == Self::UNVISITED {
                self.strong_connect(successor_id);
                successor = self.state[successor_id];
                node.low_link = std::cmp::min(node.low_link, successor.low_link);
            } else if successor.on_stack {
                node.low_link = std::cmp::min(node.low_link, successor.index);
            }
        }

        self.state.insert(node_id.clone(), node);

        if node.low_link == node.index {
            let mut component = Vec::new();
            while let Some(top) = self.stack.pop() {
                if let Some(st) = self.state.get_mut(&top) {
                    st.on_stack = false;
                }
                let is_root = &top == node_id;
                component.push(top);
                if is_root {
                    break;
                }
            }

            // Reverse: stack pop order → DFS visitation order
            component.reverse();

            // Only keep real cycles: multi-node or single node with self-loop.
            let is_cycle = component.len() > 1
                || (component.len() == 1 && self.graph[node_id].contains(node_id));

            if is_cycle {
                // Rotate to start at the lexicographically smallest element
                // for deterministic cycle paths.
                if let Some(min_idx) = component
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| a.cmp(b))
                    .map(|(i, _)| i)
                {
                    component.rotate_left(min_idx);
                }
                self.components.push(component);
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════════
// CLASS REQUIRED-FIELD CYCLE DETECTION
// ═══════════════════════════════════════════════════════════════════════════
//
// Classes with required (non-optional, non-list, non-map) fields that form
// a cycle are impossible to construct at runtime. We detect these using the
// same Tarjan's SCC infrastructure.
//
// Unlike type alias cycles, there is no "structural guard" exemption —
// every SCC found is unconditionally an error.

/// A class cycle: the classes participating, in cycle order.
pub struct ClassCycleInfo {
    /// All class names in this cycle.
    pub members: Vec<DeclName>,
}

impl ClassCycleInfo {
    /// The cycle as a path, `A -> B -> A`, with each head spelled by `render`
    /// (a compile-time head has no spelling of its own; the caller supplies
    /// the viewpoint).
    pub fn cycle_path(&self, render: impl Fn(&DeclName) -> String) -> String {
        match self.members.as_slice() {
            [only] => render(only),
            members => members
                .iter()
                .chain(members.first())
                .map(render)
                .collect::<Vec<_>>()
                .join(" -> "),
        }
    }
}

/// Find all classes that participate in unconstructable required-field cycles.
///
/// A "required" field is one that is NOT optional, NOT a list, and NOT a map.
/// Optional/list/map fields can be null/empty, breaking the construction chain.
///
/// Returns a list of `ClassCycleInfo`, one per SCC found.
pub fn find_invalid_class_cycles(
    class_fields: &HashMap<DeclName, Vec<(Name, Ty)>>,
    type_aliases: &HashMap<DeclName, Ty>,
) -> Vec<ClassCycleInfo> {
    find_invalid_class_cycles_with_generics(class_fields, type_aliases, &HashMap::new())
}

/// Like [`find_invalid_class_cycles`], but substitutes generic type alias
/// arguments before collecting required class dependencies so applications like
/// `Id<Node>` (`type Id<T> = T`) produce a `Node` edge while cycle-breaking
/// aliases like `Many<Node>` (`type Many<T> = T[]`) do not.
pub fn find_invalid_class_cycles_with_generics(
    class_fields: &HashMap<DeclName, Vec<(Name, Ty)>>,
    type_aliases: &HashMap<DeclName, Ty>,
    generic_aliases: &HashMap<DeclName, (Vec<ParamTy>, Ty)>,
) -> Vec<ClassCycleInfo> {
    let graph = build_class_graph(class_fields, type_aliases, generic_aliases);
    let sccs = Tarjan::components(&graph);

    sccs.into_iter()
        .map(|scc| ClassCycleInfo { members: scc })
        .collect()
}

type ClassDepSet = BTreeSet<DeclName>;

struct ClassDepResolver<'a> {
    class_fields: &'a HashMap<DeclName, Vec<(Name, Ty)>>,
    type_aliases: &'a HashMap<DeclName, Ty>,
    generic_aliases: &'a HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    cyclic_generic_aliases: &'a HashSet<DeclName>,
    alias_memo: HashMap<DeclName, ClassDepSet>,
    generic_memo: HashMap<(DeclName, Box<[ClassDepSet]>), ClassDepSet>,
}

impl ClassDepResolver<'_> {
    fn eval_type_alias(
        &mut self,
        qn: &DeclName,
        visiting: &mut HashSet<DeclName>,
        deps: &mut ClassDepSet,
    ) -> bool {
        if visiting.contains(qn) {
            return true;
        }
        if let Some(cached) = self.alias_memo.get(qn) {
            deps.extend(cached.iter().cloned());
            return false;
        }
        let Some(alias_ty) = self.type_aliases.get(qn) else {
            return false;
        };
        visiting.insert(qn.clone());
        let mut body_deps = BTreeSet::new();
        let hit_cycle = self.eval_deps(alias_ty, &[], &[], visiting, &mut body_deps);
        visiting.remove(qn);
        if !hit_cycle {
            self.alias_memo.insert(qn.clone(), body_deps.clone());
        }
        deps.extend(body_deps);
        hit_cycle
    }

    /// Extract required class dependencies from `ty` under `(env_params, env_deps)`.
    ///
    /// A class reference is required iff it is NOT behind Optional (`T | null`),
    /// List, or Map. Generic alias arguments are evaluated to dep sets before
    /// memoized body evaluation, avoiding exponential AST expansion.
    ///
    /// Returns `true` if a `visiting` cycle guard was hit during evaluation.
    fn eval_deps(
        &mut self,
        ty: &Ty,
        env_params: &[ParamTy],
        env_deps: &[ClassDepSet],
        visiting: &mut HashSet<DeclName>,
        deps: &mut ClassDepSet,
    ) -> bool {
        match ty {
            Ty::Class(qn, _) => {
                if self.class_fields.contains_key(qn) {
                    deps.insert(qn.clone());
                }
                false
            }
            Ty::TypeVar(param) => {
                if let Some(bound) = env_params
                    .iter()
                    .zip(env_deps)
                    .find_map(|(p, d)| (p == param).then_some(d))
                {
                    deps.extend(bound.iter().cloned());
                }
                false
            }
            Ty::TypeAlias(qn) => self.eval_type_alias(qn, visiting, deps),
            Ty::GenericTypeAlias(qn, args) => {
                let Some((params, body)) = self.generic_aliases.get(qn) else {
                    return self.eval_type_alias(qn, visiting, deps);
                };
                if self.cyclic_generic_aliases.contains(qn) {
                    return false;
                }
                if visiting.contains(qn) {
                    return true;
                }
                let mut arg_deps = Vec::with_capacity(params.len().min(args.len()));
                let mut args_hit_cycle = false;
                for arg in args.iter().take(params.len()) {
                    let mut single = BTreeSet::new();
                    args_hit_cycle |=
                        self.eval_deps(arg, env_params, env_deps, visiting, &mut single);
                    arg_deps.push(single);
                }
                let key = (qn.clone(), arg_deps.into_boxed_slice());
                if let Some(cached) = self.generic_memo.get(&key) {
                    deps.extend(cached.iter().cloned());
                    return args_hit_cycle;
                }
                visiting.insert(qn.clone());
                let mut body_deps = BTreeSet::new();
                let body_hit_cycle = self.eval_deps(body, params, &key.1, visiting, &mut body_deps);
                visiting.remove(qn);
                if !body_hit_cycle {
                    self.generic_memo.insert(key, body_deps.clone());
                }
                deps.extend(body_deps);
                args_hit_cycle || body_hit_cycle
            }
            // `T?` lowers to `Union([T, Null])`; only a hard dep if ALL variants yield the same single class.
            Ty::Union(members) => {
                let mut variants = Vec::with_capacity(members.len());
                let mut hit_cycle = false;
                for member in members {
                    let mut v = BTreeSet::new();
                    hit_cycle |= self.eval_deps(member, env_params, env_deps, visiting, &mut v);
                    variants.push(v);
                }
                if let Some(first) = variants.first()
                    && first.len() == 1
                    && variants.iter().all(|d| d == first)
                {
                    deps.extend(first.iter().cloned());
                }
                hit_cycle
            }
            Ty::Tuple(elements) => elements.iter().fold(false, |hit, elem| {
                hit | self.eval_deps(elem, env_params, env_deps, visiting, deps)
            }),
            // List, Map, primitives, and all other types break or introduce no hard deps.
            _ => false,
        }
    }
}

/// Build a dependency graph of classes based on required field types.
fn build_class_graph(
    class_fields: &HashMap<DeclName, Vec<(Name, Ty)>>,
    type_aliases: &HashMap<DeclName, Ty>,
    generic_aliases: &HashMap<DeclName, (Vec<ParamTy>, Ty)>,
) -> HashMap<DeclName, HashSet<DeclName>> {
    let cyclic_generic_aliases = if generic_aliases.is_empty() {
        HashSet::new()
    } else {
        let mut combined = type_aliases.clone();
        for (name, (_, body)) in generic_aliases {
            combined.insert(name.clone(), body.clone());
        }
        let sccs = Tarjan::components(&build_alias_graph(&combined));
        cyclic_generic_sccs(&sccs, |n| generic_aliases.contains_key(n))
    };

    let mut resolver = ClassDepResolver {
        class_fields,
        type_aliases,
        generic_aliases,
        cyclic_generic_aliases: &cyclic_generic_aliases,
        alias_memo: HashMap::new(),
        generic_memo: HashMap::new(),
    };
    let mut visiting = HashSet::new();

    class_fields
        .iter()
        .map(|(class_name, fields)| {
            let mut deps = BTreeSet::new();
            for (_, field_ty) in fields {
                resolver.eval_deps(field_ty, &[], &[], &mut visiting, &mut deps);
            }
            (class_name.clone(), deps.into_iter().collect())
        })
        .collect()
}

#[cfg(test)]
mod tests {

    use super::*;

    fn qn(name: &str) -> DeclName {
        crate::test_roots::new(Name::new("test"), vec![], Name::new(name))
    }

    fn type_alias(name: &str) -> Ty {
        Ty::TypeAlias(qn(name))
    }

    #[test]
    fn direct_self_reference_is_recursive() {
        // `type List = null | List`
        let mut aliases = HashMap::new();
        aliases.insert(
            qn("List"),
            Ty::Union(Box::new([Ty::Null, type_alias("List")])),
        );

        assert!(
            crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("List"))
        );
    }

    #[test]
    fn non_recursive_alias_is_not_marked() {
        // `type MyInt = int`
        let mut aliases = HashMap::new();
        aliases.insert(qn("MyInt"), Ty::Int);

        assert!(
            !crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("MyInt"))
        );
    }

    #[test]
    fn recursion_through_class_type_arg_is_detected() {
        // `type A = Box<A>` — recursion goes through a class generic argument.
        // Cycle detection must descend into class type_args or it would miss this
        // and expansion would recurse forever.
        let mut aliases = HashMap::new();
        aliases.insert(qn("A"), Ty::Class(qn("Box"), Box::new([type_alias("A")])));

        assert!(
            crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("A")),
            "expected `type A = Box<A>` to be detected as recursive"
        );
    }

    #[test]
    fn recursion_through_interface_type_arg_is_detected() {
        // `type A = BoxLike<A>` — recursion through an interface generic argument,
        // detected just like class generic arguments.
        let mut aliases = HashMap::new();
        aliases.insert(
            qn("A"),
            Ty::Interface(qn("BoxLike"), Box::new([type_alias("A")]), Box::new([])),
        );

        assert!(
            crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("A")),
            "expected `type A = BoxLike<A>` to be detected as recursive"
        );
    }

    fn tuple(elements: Vec<Ty>) -> Ty {
        Ty::Tuple(elements.into_boxed_slice())
    }

    fn optional(ty: Ty) -> Ty {
        Ty::Union(Box::new([ty, Ty::Null]))
    }

    fn invalid(decls: &[(&str, Ty)]) -> Vec<String> {
        let aliases: HashMap<DeclName, Ty> = decls
            .iter()
            .map(|(name, ty)| (qn(name), ty.clone()))
            .collect();
        let mut names: Vec<String> = find_invalid_alias_cycles(&aliases)
            .iter()
            .map(|name| name.name().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn tuple_recursion_terminated_by_null_is_valid() {
        assert!(
            invalid(&[("Chain", tuple(vec![Ty::Int, optional(type_alias("Chain"))]))]).is_empty()
        );
        assert!(
            invalid(&[("Chain", optional(tuple(vec![Ty::Int, type_alias("Chain")])))]).is_empty()
        );
        assert!(
            invalid(&[(
                "T",
                tuple(vec![Ty::Int, Ty::List(Box::new(type_alias("T")))])
            )])
            .is_empty()
        );
    }

    #[test]
    fn tuple_recursion_without_a_finite_value_is_invalid() {
        assert_eq!(
            invalid(&[("T", tuple(vec![Ty::Int, type_alias("T")]))]),
            ["T"]
        );
        assert_eq!(
            invalid(&[("Bad", tuple(vec![type_alias("Bad"), optional(Ty::Int)]))]),
            ["Bad"]
        );
        assert_eq!(
            invalid(&[(
                "T",
                tuple(vec![type_alias("T"), Ty::List(Box::new(type_alias("T")))])
            )]),
            ["T"]
        );
    }

    #[test]
    fn mutual_tuple_recursion_through_null_is_valid() {
        assert!(
            invalid(&[
                ("A", tuple(vec![Ty::Int, type_alias("B")])),
                ("B", optional(type_alias("A"))),
            ])
            .is_empty()
        );
        assert_eq!(
            invalid(&[
                ("A", tuple(vec![Ty::Int, type_alias("B")])),
                ("B", tuple(vec![type_alias("A"), Ty::String])),
            ]),
            ["A", "B"]
        );
    }

    #[test]
    fn vacuous_self_member_beside_a_finite_one_is_valid() {
        assert!(invalid(&[("A", optional(type_alias("A")))]).is_empty());
        assert_eq!(invalid(&[("A", type_alias("A"))]), ["A"]);
    }

    #[test]
    fn class_cycle_follows_tuple_elements() {
        let required: HashMap<DeclName, Vec<(Name, Ty)>> = HashMap::from([(
            qn("A"),
            vec![(
                Name::new("x"),
                tuple(vec![Ty::Int, Ty::Class(qn("A"), Box::new([]))]),
            )],
        )]);
        assert_eq!(
            find_invalid_class_cycles(&required, &HashMap::new()).len(),
            1
        );
        let optional_field: HashMap<DeclName, Vec<(Name, Ty)>> = HashMap::from([(
            qn("A"),
            vec![(
                Name::new("x"),
                tuple(vec![Ty::Int, optional(Ty::Class(qn("A"), Box::new([])))]),
            )],
        )]);
        assert!(find_invalid_class_cycles(&optional_field, &HashMap::new()).is_empty());
    }

    fn tvar(p: &ParamTy) -> Ty {
        Ty::TypeVar(p.clone())
    }

    fn g1(name: &str, arg: Ty) -> Ty {
        Ty::GenericTypeAlias(qn(name), Box::new([arg]))
    }

    fn cls(name: &str) -> Ty {
        Ty::Class(qn(name), Box::new([]))
    }

    fn field_cycles(
        class_name: &str,
        field_ty: Ty,
        generics: &HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    ) -> Vec<Vec<DeclName>> {
        let fields = HashMap::from([(qn(class_name), vec![(Name::new("x"), field_ty)])]);
        find_invalid_class_cycles_with_generics(&fields, &HashMap::new(), generics)
            .into_iter()
            .map(|c| c.members)
            .collect()
    }

    fn invalid_with_templates(
        decls: &[(&str, Ty)],
        templates: &[(&str, Vec<ParamTy>, Ty)],
    ) -> Vec<String> {
        let aliases = decls.iter().map(|(n, t)| (qn(n), t.clone())).collect();
        let generic_templates = templates
            .iter()
            .map(|(n, p, b)| (qn(n), (p.clone(), b.clone())))
            .collect();
        let mut names: Vec<String> =
            find_invalid_alias_cycles_with_generic_templates(&aliases, &generic_templates)
                .into_iter()
                .map(|n| n.name().to_string())
                .collect();
        names.sort();
        names
    }

    #[test]
    fn class_cycle_substitutes_generic_alias_arguments() {
        let t = ParamTy::new(0, Name::new("T"));
        let g = HashMap::from([
            (qn("Id"), (vec![t.clone()], tvar(&t))),
            (qn("Many"), (vec![t.clone()], Ty::List(Box::new(tvar(&t))))),
        ]);
        let node = cls("Node");
        assert_eq!(
            field_cycles("Node", g1("Id", node.clone()), &g),
            [vec![qn("Node")]]
        );
        assert_eq!(
            field_cycles("Node", g1("Id", g1("Id", node.clone())), &g),
            [vec![qn("Node")]]
        );
        assert!(field_cycles("Node", g1("Many", node), &g).is_empty());
    }

    #[test]
    fn class_cycle_wide_tuple_does_not_exhaust_sibling_generic_budget() {
        let t = ParamTy::new(0, Name::new("T"));
        let g = HashMap::from([(qn("Id"), (vec![t.clone()], tvar(&t)))]);
        let mut elems: Vec<Ty> = (0..260).map(|_| g1("Id", Ty::Int)).collect();
        elems.push(g1("Id", cls("Node")));
        assert_eq!(field_cycles("Node", tuple(elems), &g), [vec![qn("Node")]]);
    }

    #[test]
    fn class_cycle_branching_cyclic_generic_alias_terminates() {
        let t = ParamTy::new(0, Name::new("T"));
        let boom = g1("Boom", tvar(&t));
        let g = HashMap::from([(qn("Boom"), (vec![t], tuple(vec![boom.clone(), boom])))]);
        assert!(field_cycles("Node", g1("Boom", cls("Node")), &g).is_empty());
    }

    #[test]
    fn generic_alias_instantiated_productivity_rejects_unproductive_cycle() {
        let t = ParamTy::new(0, Name::new("T"));
        let check = |g_name: &str, body: Ty, a_name: &str, ty: Ty| {
            invalid_with_templates(
                &[(g_name, body.clone()), (a_name, ty)],
                &[(g_name, vec![t.clone()], body)],
            )
        };
        let id = tvar(&t);
        let pair = tuple(vec![tvar(&t), Ty::Int]);
        let wrap = Ty::List(Box::new(tvar(&t)));
        let loop_body = optional(g1("Loop", tvar(&t)));

        assert_eq!(
            check("Id", id.clone(), "Bad", g1("Id", type_alias("Bad"))),
            ["Bad"]
        );
        assert_eq!(
            check(
                "Id",
                id.clone(),
                "Bad",
                g1("Id", g1("Id", type_alias("Bad")))
            ),
            ["Bad"]
        );
        assert_eq!(
            check("Pair", pair, "BadPair", g1("Pair", type_alias("BadPair"))),
            ["BadPair"]
        );
        assert!(check("Id", id, "Ok", optional(g1("Id", type_alias("Ok")))).is_empty());
        assert!(check("Wrap", wrap, "OkList", g1("Wrap", type_alias("OkList"))).is_empty());
        assert_eq!(
            check("Loop", loop_body, "X", g1("Loop", type_alias("X"))),
            ["Loop", "X"]
        );
    }

    #[test]
    fn repeated_acyclic_doubling_body_alias_is_linear() {
        // `A0<T> = T; A1<T> = (A0<T>, A0<T>); ...; A28<T> = (A27<T>, A27<T>)`
        let t = ParamTy::new(0, Name::new("T"));
        let mut g = HashMap::from([(qn("A0"), (vec![t.clone()], tvar(&t)))]);
        let mut aliases = HashMap::from([(qn("A0"), tvar(&t))]);
        for k in 1..=28 {
            let app = g1(&format!("A{}", k - 1), tvar(&t));
            let body = tuple(vec![app.clone(), app]);
            g.insert(qn(&format!("A{k}")), (vec![t.clone()], body.clone()));
            aliases.insert(qn(&format!("A{k}")), body);
        }

        assert!(field_cycles("Node", g1("A28", Ty::Int), &g).is_empty());
        assert_eq!(
            field_cycles("Node", g1("A28", cls("Node")), &g),
            [vec![qn("Node")]]
        );

        aliases.insert(qn("Bad"), g1("A28", type_alias("Bad")));
        aliases.insert(
            qn("Ok"),
            Ty::Union(Box::new([g1("A28", Ty::Int), type_alias("Ok")])),
        );
        let invalid = find_invalid_alias_cycles_with_generic_templates(&aliases, &g);
        assert!(invalid.contains(&qn("Bad")) && !invalid.contains(&qn("Ok")));
    }

    #[test]
    fn repeated_acyclic_doubling_arg_alias_is_linear() {
        // `A0<T> = Box<T>`, `B0<T> = T`, `U0<T> = T | Node`; `{A,B,U}{k}<T> = prev<(T, T)>`
        let t = ParamTy::new(0, Name::new("T"));
        let mut g = HashMap::new();
        let mut aliases = HashMap::new();
        for (name, body) in [
            ("A0", Ty::Class(qn("Box"), Box::new([tvar(&t)]))),
            ("B0", tvar(&t)),
            ("U0", Ty::Union(Box::new([tvar(&t), cls("Node")]))),
        ] {
            g.insert(qn(name), (vec![t.clone()], body.clone()));
            aliases.insert(qn(name), body);
        }
        let pair = tuple(vec![tvar(&t), tvar(&t)]);
        for k in 1..=24 {
            for p in ["A", "B", "U"] {
                let body = g1(&format!("{p}{}", k - 1), pair.clone());
                g.insert(qn(&format!("{p}{k}")), (vec![t.clone()], body.clone()));
                aliases.insert(qn(&format!("{p}{k}")), body);
            }
        }

        assert_eq!(
            field_cycles("Box", g1("A24", Ty::Int), &g),
            [vec![qn("Box")]]
        );
        assert_eq!(
            field_cycles("Node", g1("B24", cls("Node")), &g),
            [vec![qn("Node")]]
        );
        assert_eq!(
            field_cycles("Node", g1("U24", cls("Node")), &g),
            [vec![qn("Node")]]
        );
        assert!(field_cycles("Node", g1("U24", Ty::Int), &g).is_empty());

        aliases.insert(qn("BadB"), g1("B24", type_alias("BadB")));
        aliases.insert(qn("OkA"), g1("A24", type_alias("OkA")));
        let invalid = find_invalid_alias_cycles_with_generic_templates(&aliases, &g);
        assert!(invalid.contains(&qn("BadB")) && !invalid.contains(&qn("OkA")));
    }

    #[test]
    fn wide_class_with_many_alias_fields_detects_nested_id_cycle() {
        let t = ParamTy::new(0, Name::new("T"));
        let g = HashMap::from([(qn("Id"), (vec![t.clone()], tvar(&t)))]);
        let mut fields: Vec<_> = (0..85)
            .map(|i| (Name::new(format!("f{i}")), g1("Id", Ty::Int)))
            .collect();
        fields.push((Name::new("self_ref"), g1("Id", g1("Id", cls("C")))));
        let cycles = find_invalid_class_cycles_with_generics(
            &HashMap::from([(qn("C"), fields)]),
            &HashMap::new(),
            &g,
        );
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].members, vec![qn("C")]);
    }
}
