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

use std::collections::{BTreeSet, HashMap, HashSet};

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
    written_head::named_interface,
};

/// What lowering does with a use of an alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AliasStanding {
    /// A use is replaced by the alias's body.
    Acyclic,
    /// The alias leads back to itself through aliases that take no
    /// parameters. It denotes a recursive type: a use as a type of values
    /// stays a reference by name, and the type algebra unfolds it.
    Recursive,
    /// The alias leads back to itself in a way that has no reading. That is an
    /// error at each alias on the cycle, and a use of one is the error type.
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
    /// The aliases on a cycle that has no reading: one through an alias with
    /// parameters, or one where what an alias is takes what it is
    /// (`type A = B; type B = A`).
    rejected: BTreeSet<DeclName>,
    /// The other aliases on a cycle. Each has a body that says what it is:
    /// `type D = I<D>` is an `I`. At [`AliasPlace::Head`] a use is replaced by
    /// that body, once, and the uses inside it are at [`AliasPlace::Value`] and
    /// stay names.
    recursive: BTreeSet<DeclName>,
}

impl AliasCycles {
    pub fn standing(&self, alias: &DeclName, place: AliasPlace) -> AliasStanding {
        if self.rejected.contains(alias) {
            return AliasStanding::Rejected;
        }
        match place {
            AliasPlace::Value if self.recursive.contains(alias) => AliasStanding::Recursive,
            AliasPlace::Value | AliasPlace::Head => AliasStanding::Acyclic,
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
    /// Where a projection looks for the interface that declares its member:
    /// an interface's `requires` targets and its associated types' bounds.
    /// For an alias, its body, and then this of the declaration the body
    /// names.
    Closure,
}

type Node = (DeclName, Reading);
type Graph = HashMap<Node, HashSet<Node>>;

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
/// The headers of `implements` blocks are not. A projection from a class looks
/// in them, but which ones depends on types and not on names alone, so an
/// alias that needs itself that way is found while it is lowered
/// (`lower::AliasValue::NeedsItself`).
///
/// Neither is a class: lowering a class's name reads nothing of its fields.
/// That is why recursion through a class is allowed.
///
/// A package cannot name a package that depends on it, so no cycle leaves
/// the package.
#[salsa::tracked(returns(ref))]
pub fn package_alias_cycles(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> AliasCycles {
    let mut graph = Graph::new();
    // Each alias, with whether it has parameters.
    let mut aliases: HashMap<DeclName, bool> = HashMap::new();
    for ns in baml_compiler2_hir::package::package_items(db, root)
        .namespaces
        .values()
    {
        for (name, def) in &ns.types {
            let head = qualify_def(db, *def, name);
            let node = |reading| (head.clone(), reading);
            match def {
                Definition::TypeAlias(alias) => {
                    let data = baml_compiler2_hir::item_data::type_alias_data(db, *alias);
                    let ctx = lower_ctx_for_file(db, alias.file(db));
                    let generics = &data.generic_params;
                    let mentions = |ids: &mut dyn Iterator<Item = TypeRefId>| {
                        let mut mentions = Mentions::new(&ctx, generics, &data.type_refs);
                        ids.for_each(|id| mentions.collect(id, AliasPlace::Head));
                        mentions
                    };
                    let value = mentions(&mut data.value.into_iter());
                    let bounds = generics.iter().flat_map(|p| p.bounds.iter());
                    let whole = mentions(&mut data.value.iter().chain(bounds).copied());
                    for reading in [Reading::Defaults, Reading::Closure] {
                        let named = value.heads().map(|name| (name.clone(), reading));
                        graph.insert(node(reading), named.chain([node(Reading::Body)]).collect());
                    }
                    graph.insert(node(Reading::Body), whole.reads().collect());
                    aliases.insert(head, !generics.is_empty());
                }
                Definition::Interface(interface) => {
                    let data = baml_compiler2_hir::item_data::interface_data(db, *interface);
                    let ctx = lower_ctx_for_file(db, interface.file(db));
                    let generics = &data.generic_params;
                    let mut defaults = Mentions::new(&ctx, generics, &data.type_refs);
                    let mut closure = Mentions::new(&ctx, generics, &data.type_refs);
                    for assoc in &data.associated_types {
                        if let Some(default) = assoc.default {
                            defaults.collect(default, AliasPlace::Value);
                        }
                        if let Some(bound) = assoc.bound {
                            closure.collect(bound, AliasPlace::Head);
                        }
                    }
                    for target in &data.requires {
                        closure.collect(*target, AliasPlace::Head);
                    }
                    // Both are lowered under the interface's own bounds.
                    for bound in generics.iter().flat_map(|p| p.bounds.iter()) {
                        if data.associated_types.iter().any(|a| a.default.is_some()) {
                            defaults.collect(*bound, AliasPlace::Head);
                        }
                        closure.collect(*bound, AliasPlace::Head);
                    }
                    // A projection from `Self` looks in this interface.
                    let of_self = defaults.projects_from_self.then(|| node(Reading::Closure));
                    graph.insert(
                        node(Reading::Defaults),
                        defaults.reads().chain(of_self).collect(),
                    );
                    let next = closure.heads().map(|name| (name.clone(), Reading::Closure));
                    graph.insert(
                        node(Reading::Closure),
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
    // A name that is no node (a class, an enum, another package's item) leads
    // to no cycle.
    let nodes: HashSet<Node> = graph.keys().cloned().collect();
    for targets in graph.values_mut() {
        targets.retain(|target| nodes.contains(target));
    }
    let mut cycles = AliasCycles::default();
    // Replacing each alias by the next never ends on a cycle of bodies alone.
    let bodies: Graph = graph
        .iter()
        .filter(|(node, _)| is_body(node))
        .map(|(node, targets)| {
            let bodies = targets.iter().filter(|target| is_body(target));
            (node.clone(), bodies.cloned().collect())
        })
        .collect();
    for cycle in baml_type::decl_cycles::cycles(&bodies) {
        cycles
            .rejected
            .extend(cycle.into_iter().map(|(name, _)| name));
    }
    for cycle in baml_type::decl_cycles::cycles(&graph) {
        // Looking through closures ends by itself: each interface is visited
        // once. So a cycle counts only for the aliases it lowers.
        let lowered: Vec<DeclName> = cycle
            .into_iter()
            .filter(|(name, reading)| aliases.contains_key(name) && *reading != Reading::Closure)
            .map(|(name, _)| name)
            .collect();
        if lowered.iter().any(|name| aliases[name]) {
            cycles.rejected.extend(lowered);
        } else {
            cycles.recursive.extend(lowered);
        }
    }
    cycles
}

fn is_body((_, reading): &Node) -> bool {
    *reading == Reading::Body
}

/// What lowering reads for some of the types that one declaration writes.
struct Mentions<'a, 'db> {
    ctx: &'a LowerCtx<'db>,
    /// The declaration's own type parameters.
    generics: &'a [GenericParamData],
    store: &'a TypeRefStore,
    /// The aliases and interfaces the types name.
    found: Vec<(DeclName, AliasPlace)>,
    /// What projections are from, or go through: where the interface that
    /// declares the member is looked for.
    projected: Vec<DeclName>,
    /// Whether a projection is from `Self`, which looks in the interface that
    /// writes it.
    projects_from_self: bool,
}

impl<'a, 'db> Mentions<'a, 'db> {
    fn new(
        ctx: &'a LowerCtx<'db>,
        generics: &'a [GenericParamData],
        store: &'a TypeRefStore,
    ) -> Self {
        Mentions {
            ctx,
            generics,
            store,
            found: Vec::new(),
            projected: Vec::new(),
            projects_from_self: false,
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
        let found = self.found.iter().map(|(name, place)| {
            let reading = match place {
                AliasPlace::Head => Reading::Body,
                AliasPlace::Value => Reading::Defaults,
            };
            (name.clone(), reading)
        });
        let projected = self
            .projected
            .iter()
            .map(|name| (name.clone(), Reading::Closure));
        found.chain(projected)
    }

    /// Adds what the type `id`, which is itself at `place`, reads. A type
    /// inside another is always at [`AliasPlace::Value`], apart from the
    /// interface a projection goes through.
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
                if let Some(bounds) = self.parameter_bounds(&path[0]) {
                    if path.len() > 1 {
                        self.project_from_parameter(bounds);
                    }
                    return;
                }
                let head = self.ctx.type_path_head(path.origin(), path);
                if let Some(whole) = self.ctx.resolve_type(head, path) {
                    self.note(&whole, place);
                    return;
                }
                // Otherwise the longest prefix that names a type is what the
                // rest is projected from.
                let prefix = (1..path.len())
                    .rev()
                    .find_map(|len| self.ctx.resolve_type(head, &path[..len]));
                if let Some(prefix) = prefix {
                    self.project_from(&prefix);
                }
            }
            TypeRefKind::AssociatedTypeProjection {
                base, interface, ..
            } => {
                each(&mut std::iter::once(*base));
                if let TypeRefKind::Path { path, .. } = &store[*base].kind {
                    if let Some(bounds) = self.parameter_bounds(&path[0]) {
                        self.project_from_parameter(bounds);
                    } else {
                        let head = self.ctx.type_path_head(path.origin(), path);
                        if let Some(base) = self.ctx.resolve_type(head, path) {
                            self.project_from(&base);
                        }
                    }
                }
                if let Some(interface) = interface {
                    self.collect(*interface, AliasPlace::Head);
                    self.projected.extend(
                        named_interface(self.ctx, store, *interface).map(|named| named.name),
                    );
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

    /// The bounds of the type parameter `name`. `Self` is one too, whose bound
    /// is the declaration itself. `None` when `name` is no parameter.
    fn parameter_bounds(&self, name: &Name) -> Option<ParameterBounds<'a>> {
        if name.as_str() == "Self" {
            return Some(ParameterBounds::OfSelf);
        }
        let param = self.generics.iter().find(|param| param.name == *name)?;
        Some(ParameterBounds::Written(&param.bounds))
    }

    fn project_from_parameter(&mut self, bounds: ParameterBounds<'_>) {
        match bounds {
            ParameterBounds::OfSelf => self.projects_from_self = true,
            ParameterBounds::Written(bounds) => {
                for &bound in bounds {
                    self.projected
                        .extend(named_definition(self.ctx, self.store, bound));
                }
            }
        }
    }

    fn project_from(&mut self, base: &ResolvedTypeDefinition<'db>) {
        self.note(base, AliasPlace::Head);
        self.projected.extend(definition_name(self.ctx, base));
    }

    fn note(&mut self, resolved: &ResolvedTypeDefinition<'db>, place: AliasPlace) {
        if let Some(name) = definition_name(self.ctx, resolved) {
            self.found.push((name, place));
        }
    }
}

/// Where the interface that declares a parameter's associated type is found.
#[derive(Clone, Copy)]
enum ParameterBounds<'a> {
    /// `Self`, whose bound is the declaration itself.
    OfSelf,
    /// The bounds written on a type parameter.
    Written(&'a [TypeRefId]),
}

/// The name of an alias or interface in source. Nothing else is a node of the
/// graph.
fn definition_name(ctx: &LowerCtx<'_>, resolved: &ResolvedTypeDefinition<'_>) -> Option<DeclName> {
    let ResolvedTypeDefinition::Source(def) = resolved else {
        return None;
    };
    let db = ctx.db();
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
        | Definition::Let(_) => return None,
    };
    Some(qualify_def(db, *def, name))
}

/// The alias or interface that the whole of the type `id` names.
fn named_definition(ctx: &LowerCtx<'_>, store: &TypeRefStore, id: TypeRefId) -> Option<DeclName> {
    let TypeRefKind::Path { path, .. } = &store[id].kind else {
        return None;
    };
    let head = ctx.type_path_head(path.origin(), path);
    definition_name(ctx, &ctx.resolve_type(head, path)?)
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
    if let Some(Definition::TypeAlias(alias)) = crate::facts::definition_of(db, name) {
        return Some(AliasTemplate {
            params: crate::lower::type_alias_generic_frame(db, alias),
            body: match concrete_projections {
                ConcreteProjections::Resolve => crate::lower::type_alias_value(db, alias),
                ConcreteProjections::Keep => {
                    crate::lower::type_alias_value_with_projections(db, alias).clone()
                }
            },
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
