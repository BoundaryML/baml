//! Type aliases as declarations: which of them lowering may read, and the
//! template a use of one is replaced by.
//!
//! An alias is transparent. A use of an alias means the alias's body, with
//! the use's arguments in place of the alias's parameters. Lowering makes
//! that replacement where the use is written, so no finished type holds an
//! alias with arguments. An alias without parameters may stay a reference by
//! name, which the type algebra reads through; that is how a recursive type
//! is written.
//!
//! Replacement ends only if the aliases it follows do not lead back to
//! themselves. So the cycles are found first, here, from the names the
//! declarations mention and nothing else. No type is lowered to find them,
//! which is what lets every later query read an alias's body without first
//! asking whether that is safe.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use baml_base::Name;
use baml_compiler2_hir::{
    contributions::Definition,
    item_data::GenericParamData,
    type_ref::{TypeRefId, TypeRefKind, TypeRefStore},
};
use baml_type::{DeclName, ParamTy, Ty};

use crate::{
    lower::{
        ConcreteProjections, LowerCtx, ResolvedTypeDefinition, lower_ctx_for_file, qualify_def,
    },
    package_interface::ExportedType,
};

/// What lowering does with a use of an alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasStanding {
    /// A use is replaced by the alias's body.
    Acyclic,
    /// The alias leads back to itself through aliases that take no
    /// parameters. It denotes a recursive type: a use stays a reference by
    /// name, and the type algebra unfolds it
    /// ([`crate::lower::type_alias_value`]).
    Recursive,
    /// The same, at [`AliasPlace::Head`], where reading the alias's body
    /// reads nothing that names the alias as a header. A bound and a
    /// `requires` or `implements` target have to be an interface, so there a
    /// use is replaced by the body. The whole right-hand side of another
    /// alias stays a reference by name.
    RecursiveHead,
    /// The alias leads back to itself through an alias with parameters. That
    /// is an error at each alias on the cycle, and a use of one is the error
    /// type.
    Rejected,
}

/// Where a name is written, which decides what lowering reads of the
/// declaration it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasPlace {
    /// As the whole of a bound, an `implements` or `requires` target, or the
    /// right-hand side of an alias. An interface here is a constraint, which
    /// leaves out the associated types it does not mention.
    Head,
    /// As a type. An interface here is a type of values, so its associated
    /// types are filled in from its defaults.
    Value,
}

/// The cycles among one package's aliases.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AliasCycles {
    /// The aliases on a cycle through an alias with parameters.
    rejected: BTreeSet<DeclName>,
    /// The parameterless aliases on a cycle of parameterless aliases.
    recursive: BTreeMap<DeclName, Recursion>,
}

/// How a parameterless alias leads back to itself. Ordered: an alias on
/// several cycles is the last of these that any of them makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Recursion {
    /// Only with the defaults of the interface the alias names, which a use
    /// at [`AliasPlace::Value`] reads and one at [`AliasPlace::Head`] does
    /// not.
    Defaults,
    /// By reading its own body.
    Body,
    /// By reading its own body, on a cycle where an interface names one of
    /// the cycle's aliases as a header: a bound, a `requires` target, or the
    /// interface of a projection.
    ///
    /// ```baml
    /// interface Node requires Tree { type Kids }
    /// type Tree = Node<Kids = (Leaf as Node).Kids[]>
    /// ```
    ///
    /// Reading the body of `Tree` looks in `Node` for the interface that
    /// declares `Kids`, which reads that header.
    Header,
}

impl AliasCycles {
    pub fn standing(&self, alias: &DeclName, place: AliasPlace) -> AliasStanding {
        if self.rejected.contains(alias) {
            return AliasStanding::Rejected;
        }
        match (self.recursive.get(alias), place) {
            (None, _) | (Some(Recursion::Defaults), AliasPlace::Head) => AliasStanding::Acyclic,
            (Some(Recursion::Body), AliasPlace::Head) => AliasStanding::RecursiveHead,
            (Some(Recursion::Header), AliasPlace::Head) | (Some(_), AliasPlace::Value) => {
                AliasStanding::Recursive
            }
        }
    }

    /// The aliases on a rejected cycle, in name order.
    pub fn rejected(&self) -> impl Iterator<Item = &DeclName> {
        self.rejected.iter()
    }
}

/// The standing of a use of the alias `name` at `place`, whichever package
/// declares the alias.
///
/// An alias read from a package's interface is acyclic: its own package
/// checked it, and exported its body already replaced.
pub fn alias_standing(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
    place: AliasPlace,
) -> AliasStanding {
    if baml_compiler2_hir::package::is_served_from_interface(db, name.root()) {
        return AliasStanding::Acyclic;
    }
    package_alias_cycles(db, name.root()).standing(name, place)
}

/// One thing lowering reads of a declaration. These are the nodes of the
/// graph [`package_alias_cycles`] searches, and an edge means that reading
/// the one lowers a type that reads the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Reading {
    /// An alias's body and its parameters' bounds.
    Body,
    /// What an interface written as a type is filled in from: the defaults
    /// of its associated types. For an alias, its body, and then this of the
    /// declaration the body names.
    Defaults,
    /// An interface's `requires` targets, and theirs in turn. Reading a
    /// default reads them, to find whether the default leads back to itself
    /// ([`crate::interfaces::cyclic_self_references`]). For an alias, its
    /// body, and then this of the declaration the body names.
    Requires,
    /// Where a projection looks for the interface that declares its member:
    /// an interface's `requires` targets and its associated types' bounds.
    /// For an alias, its body, and then this of the declaration the body
    /// names.
    Closure,
}

type Node = (DeclName, Reading);

/// The cycles among the aliases of the package at `root`.
///
/// Interfaces are part of the graph because lowering a type that names one
/// can read the interface's declaration, and so an alias can reach itself
/// through it:
///
/// ```baml
/// type Boxed<T> = Box<T> | Node
/// interface Node { type Next = Boxed<int> }
/// ```
///
/// A class is not: lowering a class's name reads nothing of its fields. That
/// is why recursion through a class is allowed.
///
/// An `implements` block is not either. A projection from a class reads the
/// block that binds its member, and what the block reads is not followed from
/// here. `Mentions` says what is assumed instead.
///
/// A package cannot name a package that depends on it, so no cycle leaves
/// the package.
#[salsa::tracked(returns(ref))]
pub fn package_alias_cycles(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> AliasCycles {
    let mut graph: HashMap<Node, HashSet<Node>> = HashMap::new();
    let mut coarse: HashMap<Node, HashSet<Node>> = HashMap::new();
    let mut follows_blocks: Vec<Node> = Vec::new();
    let mut aliases: HashMap<DeclName, bool> = HashMap::new();
    for ns in baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
    {
        for (name, def) in &ns.types {
            let head = qualify_def(db, *def, name);
            match def {
                Definition::TypeAlias(alias) => {
                    let data = baml_compiler2_hir::item_data::type_alias_data(db, *alias);
                    let ctx = lower_ctx_for_file(db, alias.file(db));
                    let params = type_params(&ctx, &data.generic_params, &data.type_refs);
                    let mentions = |ids: &mut dyn Iterator<Item = TypeRefId>| {
                        let mut mentions = Mentions::new(&ctx, &params, &data.type_refs);
                        ids.for_each(|id| mentions.collect(id, AliasPlace::Head));
                        mentions
                    };
                    let value = mentions(&mut data.value.into_iter());
                    let bounds = data.generic_params.iter().flat_map(|p| p.bounds.iter());
                    let whole = mentions(&mut data.value.iter().chain(bounds).copied());
                    let body = (head.clone(), Reading::Body);
                    for reading in [Reading::Defaults, Reading::Requires, Reading::Closure] {
                        let named = value.heads().map(|name| (name.clone(), reading));
                        graph.insert(
                            (head.clone(), reading),
                            named.chain([body.clone()]).collect(),
                        );
                    }
                    if whole.follows_blocks {
                        follows_blocks.push(body.clone());
                    }
                    coarse.insert(body.clone(), whole.coarse().collect());
                    graph.insert(body, whole.reads().collect());
                    aliases.insert(head, !params.is_empty());
                }
                Definition::Interface(interface) => {
                    let data = baml_compiler2_hir::item_data::interface_data(db, *interface);
                    let ctx = lower_ctx_for_file(db, interface.file(db));
                    let mut params = type_params(&ctx, &data.generic_params, &data.type_refs);
                    params.push(TypeParam {
                        name: Name::new("Self"),
                        bounds: vec![head.clone()],
                        declares: Some(
                            data.associated_types
                                .iter()
                                .map(|assoc| assoc.name.clone())
                                .collect(),
                        ),
                    });
                    let mut defaults = Mentions::new(&ctx, &params, &data.type_refs);
                    let mut closure = Mentions::new(&ctx, &params, &data.type_refs);
                    for assoc in &data.associated_types {
                        if let Some(default) = assoc.default {
                            defaults.collect(default, AliasPlace::Value);
                        }
                        if let Some(bound) = assoc.bound {
                            closure.collect(bound, AliasPlace::Head);
                        }
                    }
                    // [`Reading::Requires`] lowers a target outside the
                    // interface's scope, where neither a parameter nor `Self`
                    // is bounded by anything.
                    let mut requires = Mentions::new(&ctx, &[], &data.type_refs);
                    for target in &data.requires {
                        requires.collect(*target, AliasPlace::Head);
                        closure.collect(*target, AliasPlace::Head);
                    }
                    let has_default = data.associated_types.iter().any(|a| a.default.is_some());
                    // Both are lowered under the interface's own bounds.
                    for bound in data.generic_params.iter().flat_map(|p| p.bounds.iter()) {
                        if has_default {
                            defaults.collect(*bound, AliasPlace::Head);
                        }
                        closure.collect(*bound, AliasPlace::Head);
                    }
                    let own = (head.clone(), Reading::Closure);
                    let of_self = defaults.projects.then_some(own);
                    for (reading, mentions, own) in [
                        (Reading::Defaults, &defaults, of_self),
                        (Reading::Requires, &requires, None),
                        (Reading::Closure, &closure, None),
                    ] {
                        let node = (head.clone(), reading);
                        if mentions.follows_blocks {
                            follows_blocks.push(node.clone());
                        }
                        coarse.insert(node, mentions.coarse().chain(own).collect());
                    }
                    let own = (head.clone(), Reading::Requires);
                    let checked = has_default.then(|| own.clone());
                    graph.insert(
                        (head.clone(), Reading::Defaults),
                        defaults.reads().chain(checked).collect(),
                    );
                    let next = requires
                        .heads()
                        .map(|name| (name.clone(), Reading::Requires));
                    graph.insert(own, requires.reads().chain(next).collect());
                    let next = closure.heads().map(|name| (name.clone(), Reading::Closure));
                    graph.insert(
                        (head, Reading::Closure),
                        closure.reads().chain(next).collect(),
                    );
                }
                Definition::Class(_)
                | Definition::Enum(_)
                | Definition::Function(_)
                | Definition::Let(_) => {}
            }
        }
    }
    for node in leading_to(&follows_blocks, &graph, &coarse) {
        if let Some(more) = coarse.remove(&node) {
            graph.entry(node).or_default().extend(more);
        }
    }
    // A name that is no node (a class, an enum, another package's item) leads
    // to no cycle.
    let nodes: HashSet<Node> = graph.keys().cloned().collect();
    for targets in graph.values_mut() {
        targets.retain(|target| nodes.contains(target));
    }
    let mut cycles = AliasCycles::default();
    for cycle in baml_type::decl_cycles::cycles(&graph) {
        // Looking through closures ends by itself: each interface is visited
        // once. So a cycle counts only for the aliases it lowers.
        let lowered = cycle.iter().filter(|(name, reading)| {
            aliases.contains_key(name)
                && match reading {
                    Reading::Body | Reading::Defaults => true,
                    Reading::Requires | Reading::Closure => false,
                }
        });
        if lowered.clone().any(|(name, _)| aliases[name]) {
            cycles
                .rejected
                .extend(lowered.map(|(name, _)| name.clone()));
        } else {
            // An interface's node reads an alias's body only for a header
            // the interface writes.
            let header = cycle.iter().any(|node| {
                !aliases.contains_key(&node.0)
                    && graph[node].iter().any(|read| {
                        read.1 == Reading::Body
                            && aliases.contains_key(&read.0)
                            && cycle.contains(read)
                    })
            });
            for (name, reading) in lowered {
                let recursion = match reading {
                    Reading::Body if header => Recursion::Header,
                    Reading::Body => Recursion::Body,
                    Reading::Defaults => Recursion::Defaults,
                    Reading::Requires | Reading::Closure => unreachable!("filtered out above"),
                };
                let known = cycles.recursive.entry(name.clone()).or_insert(recursion);
                *known = recursion.max(*known);
            }
        }
    }
    cycles
}

/// The nodes from which `ends` can be reached by the edges of either graph,
/// `ends` included.
fn leading_to(
    ends: &[Node],
    graph: &HashMap<Node, HashSet<Node>>,
    coarse: &HashMap<Node, HashSet<Node>>,
) -> HashSet<Node> {
    let mut reversed: HashMap<&Node, Vec<&Node>> = HashMap::new();
    for (node, targets) in graph.iter().chain(coarse) {
        for target in targets {
            reversed.entry(target).or_default().push(node);
        }
    }
    let mut found: HashSet<Node> = ends.iter().cloned().collect();
    let mut queue: Vec<&Node> = ends.iter().collect();
    while let Some(node) = queue.pop() {
        for &from in reversed.get(node).into_iter().flatten() {
            if found.insert(from.clone()) {
                queue.push(from);
            }
        }
    }
    found
}

/// A type parameter that a declaration's types may name.
struct TypeParam {
    name: Name,
    /// The names at the head of its bounds.
    bounds: Vec<DeclName>,
    /// The associated types that its bounds themselves declare, one entry for
    /// each bound that declares it. `None` if a bound is not an interface by
    /// name.
    declares: Option<Vec<Name>>,
}

impl TypeParam {
    fn one_bound_declares(&self, member: &Name) -> bool {
        self.declares.as_ref().is_some_and(|declares| {
            let mut declaring = declares.iter().filter(|name| *name == member);
            declaring.next().is_some() && declaring.next().is_none()
        })
    }
}

fn type_params(
    ctx: &LowerCtx<'_>,
    declared: &[GenericParamData],
    store: &TypeRefStore,
) -> Vec<TypeParam> {
    let mut params: Vec<TypeParam> = declared
        .iter()
        .map(|param| TypeParam {
            name: param.name.clone(),
            bounds: Vec::new(),
            declares: None,
        })
        .collect();
    // The names a bound mentions do not depend on what the parameters are
    // bounded by, so the parameters can still be without bounds here.
    let bounds: Vec<_> = declared
        .iter()
        .map(|param| {
            let mut mentions = Mentions::new(ctx, &params, store);
            let mut declares = Some(Vec::new());
            for bound in &param.bounds {
                mentions.collect(*bound, AliasPlace::Head);
                declares = declares
                    .zip(mentions.interface_members(*bound))
                    .map(|(all, own)| [all, own].concat());
            }
            (mentions.heads().cloned().collect(), declares)
        })
        .collect();
    for (param, (bounds, declares)) in params.iter_mut().zip(bounds) {
        param.bounds = bounds;
        param.declares = declares;
    }
    params
}

/// The aliases and interfaces named by some of the types one declaration
/// writes, and those that its projections look in.
///
/// Two kinds of projection read nothing but the interfaces that bound a type
/// parameter `T` (in an interface, `Self` is bounded by that interface):
///
/// - `T.Item`, where exactly one bound of `T` declares `Item` itself.
/// - `(T as Interface).Item`, where the interface is written by name, without
///   arguments.
///
/// Any other projection may read `implements` blocks. `Q.Item` and
/// `(Q as J).Item`, for a class `Q`, look for the block and read what it
/// binds. `T.A.B` does if `T.A` turns out to be a class. An interface found
/// further away, or written with arguments, may have to be compared with
/// another, and that reduces the projections in their arguments.
///
/// Blocks are not nodes of the graph, so what such a projection reads is not
/// known here. [`package_alias_cycles`] then assumes more than is read: that
/// each projection looks in every name its declaration mentions. It assumes
/// that of the declaration with the projection, and of all that lead to it,
/// because what a block reads can lead back to any of them.
struct Mentions<'a, 'db> {
    ctx: &'a LowerCtx<'db>,
    /// The type parameters in scope.
    params: &'a [TypeParam],
    store: &'a TypeRefStore,
    found: Vec<(DeclName, AliasPlace)>,
    /// The names whose [`Reading::Closure`] a projection reads.
    searched: Vec<DeclName>,
    /// Whether any of the types is or holds a projection.
    projects: bool,
    /// Whether any of the projections may read an `implements` block.
    follows_blocks: bool,
}

impl<'a, 'db> Mentions<'a, 'db> {
    fn new(ctx: &'a LowerCtx<'db>, params: &'a [TypeParam], store: &'a TypeRefStore) -> Self {
        Mentions {
            ctx,
            params,
            store,
            found: Vec::new(),
            searched: Vec::new(),
            projects: false,
            follows_blocks: false,
        }
    }

    /// The names written at [`AliasPlace::Head`].
    fn heads(&self) -> impl Iterator<Item = &DeclName> {
        self.found
            .iter()
            .filter(|(_, place)| *place == AliasPlace::Head)
            .map(|(name, _)| name)
    }

    /// What lowering the types reads.
    fn reads(&self) -> impl Iterator<Item = Node> {
        let named = self.found.iter().map(|(name, place)| {
            let reading = match place {
                AliasPlace::Head => Reading::Body,
                AliasPlace::Value => Reading::Defaults,
            };
            (name.clone(), reading)
        });
        let searched = self.searched.iter();
        named.chain(searched.map(|name| (name.clone(), Reading::Closure)))
    }

    /// What lowering the types is assumed to read besides, where it may
    /// follow an `implements` block.
    fn coarse(&self) -> impl Iterator<Item = Node> {
        let found = self.found.iter().filter(|_| self.projects);
        found.map(|(name, _)| (name.clone(), Reading::Closure))
    }

    /// Adds the names written in the type `id`, which is itself at `place`.
    /// A type inside another is always at [`AliasPlace::Value`], apart from
    /// the interface a projection goes through.
    fn collect(&mut self, id: TypeRefId, place: AliasPlace) {
        let store = self.store;
        let mut each = |ids: &mut dyn Iterator<Item = TypeRefId>| {
            for id in ids {
                self.collect(id, AliasPlace::Value);
            }
        };
        match &store[id].kind {
            TypeRefKind::Path {
                path,
                generic_args,
                associated_type_bindings,
            } => {
                each(&mut generic_args.iter().copied());
                each(&mut associated_type_bindings.iter().map(|binding| binding.ty));
                // A path rooted in a parameter is that parameter, or a
                // projection from it, whatever else has the same spelling.
                // Two parameters with one name are an error reported elsewhere;
                // either may be the one lowering reads.
                let named: Vec<_> = self.params.iter().filter(|p| p.name == path[0]).collect();
                if !named.is_empty() {
                    if path.len() > 1 {
                        self.projects = true;
                        self.follows_blocks |= match (named.as_slice(), path.segments()) {
                            ([param], [_, member]) => !param.one_bound_declares(member),
                            _ => true,
                        };
                        let bounds = named.iter().flat_map(|param| &param.bounds);
                        self.searched.extend(bounds.cloned());
                    }
                    return;
                }
                let head = self.ctx.type_path_head(path.origin(), path);
                // A longer path may name a type by a prefix and project a
                // member from it.
                for len in 1..path.len() {
                    if let Some(prefix) = self.ctx.resolve_type(head, &path[..len]) {
                        self.projects = true;
                        self.follows_blocks = true;
                        self.note(&prefix, AliasPlace::Head);
                    }
                }
                if let Some(whole) = self.ctx.resolve_type(head, path) {
                    self.note(&whole, place);
                    if place == AliasPlace::Head && self.may_be_an_argument(&whole) {
                        for arg in generic_args {
                            self.collect(*arg, AliasPlace::Head);
                        }
                    }
                }
            }
            TypeRefKind::AssociatedTypeProjection {
                base, interface, ..
            } => {
                each(&mut std::iter::once(*base));
                if let Some(interface) = interface {
                    self.collect(*interface, AliasPlace::Head);
                }
                if self.is_unresolved(*base) {
                    return;
                }
                self.projects = true;
                match self.param_of(*base) {
                    Some(param) if interface.is_some_and(|id| self.is_bare_interface(id)) => {
                        self.searched.extend(param.bounds.iter().cloned());
                    }
                    Some(_) | None => self.follows_blocks = true,
                }
            }
            TypeRefKind::Optional { inner } | TypeRefKind::List { inner } => {
                each(&mut std::iter::once(*inner));
            }
            TypeRefKind::Map { key, value } => each(&mut [*key, *value].into_iter()),
            TypeRefKind::Union { variants: items } | TypeRefKind::Tuple { elements: items } => {
                each(&mut items.iter().copied());
            }
            TypeRefKind::Function {
                params,
                ret,
                throws,
            } => each(
                &mut params
                    .iter()
                    .map(|param| param.ty)
                    .chain(std::iter::once(*ret))
                    .chain(*throws),
            ),
            TypeRefKind::Int
            | TypeRefKind::Bigint
            | TypeRefKind::Float
            | TypeRefKind::String
            | TypeRefKind::Bool
            | TypeRefKind::Null
            | TypeRefKind::Never
            | TypeRefKind::Uint8Array
            | TypeRefKind::Literal { .. }
            | TypeRefKind::Unknown
            | TypeRefKind::Type
            | TypeRefKind::Error
            | TypeRefKind::Missing
            | TypeRefKind::Infer => {}
        }
    }

    /// The type parameter that the type `id` is, if it is one.
    fn param_of(&self, id: TypeRefId) -> Option<&'a TypeParam> {
        let params = self.params;
        let TypeRefKind::Path { path, .. } = &self.store[id].kind else {
            return None;
        };
        let [name] = path.segments() else {
            return None;
        };
        let mut named = params.iter().filter(|param| param.name == *name);
        named.next().filter(|_| named.next().is_none())
    }

    /// Whether the type `id` is a name that nothing in scope has, or is
    /// projected from one. It lowers to the error type, and a projection from
    /// that looks nowhere.
    fn is_unresolved(&self, mut id: TypeRefId) -> bool {
        while let TypeRefKind::AssociatedTypeProjection { base, .. } = &self.store[id].kind {
            id = *base;
        }
        let TypeRefKind::Path { path, .. } = &self.store[id].kind else {
            return false;
        };
        let head = self.ctx.type_path_head(path.origin(), path);
        !self.params.iter().any(|param| param.name == path[0])
            && (1..=path.len()).all(|len| self.ctx.resolve_type(head, &path[..len]).is_none())
    }

    /// Whether the type `id` is an interface by name, without arguments.
    fn is_bare_interface(&self, id: TypeRefId) -> bool {
        matches!(
            &self.store[id].kind,
            TypeRefKind::Path {
                generic_args,
                associated_type_bindings,
                ..
            } if generic_args.is_empty() && associated_type_bindings.is_empty()
        ) && self.interface_members(id).is_some()
    }

    /// The associated types declared by the interface that the type `id`
    /// names. `None` if it names no interface, or names one through an alias.
    fn interface_members(&self, id: TypeRefId) -> Option<Vec<Name>> {
        let TypeRefKind::Path { path, .. } = &self.store[id].kind else {
            return None;
        };
        if self.params.iter().any(|param| param.name == path[0]) {
            return None;
        }
        let head = self.ctx.type_path_head(path.origin(), path);
        match self.ctx.resolve_type(head, path)? {
            ResolvedTypeDefinition::Source(Definition::Interface(interface)) => {
                let data = baml_compiler2_hir::item_data::interface_data(self.ctx.db(), interface);
                Some(
                    data.associated_types
                        .iter()
                        .map(|a| a.name.clone())
                        .collect(),
                )
            }
            ResolvedTypeDefinition::Exported(exported) => match *exported {
                ExportedType::Interface {
                    associated_types, ..
                } => Some(associated_types.into_iter().map(|a| a.name).collect()),
                ExportedType::Class { .. }
                | ExportedType::Enum { .. }
                | ExportedType::TypeAlias { .. } => None,
            },
            ResolvedTypeDefinition::Source(
                Definition::Class(_)
                | Definition::Enum(_)
                | Definition::TypeAlias(_)
                | Definition::Function(_)
                | Definition::Let(_),
            ) => None,
        }
    }

    fn note(&mut self, resolved: &ResolvedTypeDefinition<'db>, place: AliasPlace) {
        let ResolvedTypeDefinition::Source(def) = resolved else {
            return;
        };
        let db = self.ctx.db();
        let name = match def {
            Definition::TypeAlias(alias) => {
                &baml_compiler2_hir::item_data::type_alias_data(db, *alias).name
            }
            Definition::Interface(interface) => {
                &baml_compiler2_hir::item_data::interface_data(db, *interface).name
            }
            Definition::Class(_)
            | Definition::Enum(_)
            | Definition::Function(_)
            | Definition::Let(_) => return,
        };
        let name = qualify_def(db, *def, name);
        self.found.push((name, place));
    }

    /// Whether a use of `resolved` may be the same type as one of its
    /// arguments, as with `type Id<T> = T`. An alias of another alias with
    /// arguments counts, because that one may pass an argument through.
    fn may_be_an_argument(&self, resolved: &ResolvedTypeDefinition<'db>) -> bool {
        let db = self.ctx.db();
        match resolved {
            ResolvedTypeDefinition::Source(Definition::TypeAlias(alias)) => {
                let data = baml_compiler2_hir::item_data::type_alias_data(db, *alias);
                let Some(value) = data.value else {
                    return false;
                };
                let TypeRefKind::Path {
                    path, generic_args, ..
                } = &data.type_refs[value].kind
                else {
                    return false;
                };
                if data.generic_params.iter().any(|p| p.name == path[0]) {
                    return path.len() == 1;
                }
                let ctx = lower_ctx_for_file(db, alias.file(db));
                let head = ctx.type_path_head(path.origin(), path);
                !generic_args.is_empty() && ctx.names_generic_alias(head, path)
            }
            ResolvedTypeDefinition::Exported(exported) => matches!(
                **exported,
                ExportedType::TypeAlias {
                    resolved: Ty::TypeVar(_),
                    ..
                }
            ),
            ResolvedTypeDefinition::Source(
                Definition::Class(_)
                | Definition::Enum(_)
                | Definition::Interface(_)
                | Definition::Function(_)
                | Definition::Let(_),
            ) => false,
        }
    }
}

/// An alias as a use of it reads it: the parameters it takes and the body
/// they stand in.
///
/// The body is a finished type, so no alias with arguments is left in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AliasTemplate {
    pub params: Vec<ParamTy>,
    pub body: Ty,
}

impl AliasTemplate {
    /// The body with `args` in place of the parameters.
    pub fn instantiate(&self, args: &[Ty]) -> Ty {
        debug_assert_eq!(self.params.len(), args.len());
        if self.params.is_empty() {
            return self.body.clone();
        }
        let bindings = self
            .params
            .iter()
            .cloned()
            .zip(args.iter().cloned())
            .collect();
        baml_type::unify::substitute_ty(&self.body, &bindings)
    }

    /// How many nodes [`Self::instantiate`] would build, given the size of
    /// each argument. Saturates, so a size beyond any limit still compares
    /// above the limit.
    pub fn instantiated_size(&self, arg_sizes: &[u64]) -> u64 {
        debug_assert_eq!(self.params.len(), arg_sizes.len());
        let mut size: u64 = 0;
        let _ = self.body.as_lowering_ty().any_node(&mut |node| {
            let node_size = match node {
                baml_type::LoweringTy::TypeVar(param) => self
                    .params
                    .iter()
                    .position(|p| p == param)
                    .map_or(1, |index| arg_sizes[index]),
                _ => 1,
            };
            size = size.saturating_add(node_size);
            false
        });
        size
    }
}

/// The template of the alias `name`, from its source or from its package's
/// interface. `None` when `name` names no alias.
pub fn alias_template(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
    concrete_projections: ConcreteProjections,
) -> Option<AliasTemplate> {
    if let Some(Definition::TypeAlias(alias)) = crate::facts::source_definition_of(db, name) {
        return Some(AliasTemplate {
            params: crate::lower::type_alias_generic_frame(db, alias),
            body: crate::lower::type_alias_body(db, alias, concrete_projections).clone(),
        });
    }
    match crate::package_interface::mounted_type_row(db, name) {
        Some(crate::package_interface::ExportedType::TypeAlias {
            generic_params,
            resolved,
            ..
        }) => Some(AliasTemplate {
            params: generic_params.clone(),
            body: resolved.clone(),
        }),
        _ => None,
    }
}

/// The most nodes a type built by replacing a use of an alias may have.
///
/// Replacement can double a type at every step (`type Pair<T> = (T, T)`
/// applied to itself), so a short program can ask for a type too large to
/// build. A use whose replacement would pass this size is an error where it
/// is written.
pub const MAX_ALIAS_EXPANSION_NODES: u64 = 1 << 16;

/// The number of nodes in `ty`.
pub fn node_count(ty: &baml_type::LoweringTy) -> u64 {
    let mut size: u64 = 0;
    let _ = ty.any_node(&mut |_| {
        size = size.saturating_add(1);
        false
    });
    size
}
