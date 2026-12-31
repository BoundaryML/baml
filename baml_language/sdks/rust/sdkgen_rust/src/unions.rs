//! Union representation: one Rust enum per distinct union per module,
//! named by the shared rule (`baml_sdkgen_types::UnionNamer`).
//!
//! BAML unions are structural; Rust needs nominal types. A union is its flat
//! set of members (aliases and nested unions spliced, duplicates dropped,
//! `null` taken out: a nullable union is `Option` of the enum), so
//! `string | bool`, `bool | string` and an alias of either are one enum,
//! `BoolOrString`, with one variant per member in the name's order. An alias
//! of a union stays a `pub type` of that enum; where an alias was spliced
//! into a wider union, `From` converts the alias's enum into the wider one.
//! Placement is per module (the module whose symbols use the union), as the
//! names are: two different unions that would get one name in a module are
//! told apart by the rule's numeric suffix, and a name a user type already
//! holds gets `_` appended.
//!
//! Decode is a trial of the members, which is sound only when they are
//! pairwise discriminable on the wire (distinct wire kinds, FQN-verified
//! nominals, distinct literal values). A union that is not — a `string`
//! member alongside a string-literal member — or that has a member the SDK
//! cannot represent is unsupported, fail-closed.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use baml_sdkgen_types::{Symbol, SymbolPool, Ty, UnionNamer, UnionShape, name_unions};

use crate::analyze::{Analysis, ClassShape};

/// The enums for one generation run, by the module they are emitted in.
#[derive(Default)]
pub(crate) struct UnionRegistry {
    /// Enums per module, by the union's identity ([`UnionShape::key`]).
    by_leaf: BTreeMap<Vec<String>, BTreeMap<String, UnionEnum>>,
    /// Every union written in the program, by its written form
    /// ([`written_key`]): what it flattens to.
    written: HashMap<String, Flat>,
    /// The identity of every union written, by its written form with `null`
    /// taken out (as some callers look an enum up).
    stripped: HashMap<String, String>,
    /// Rule 6: (module and key of a wider union, module and key of an
    /// alias's union spliced into it).
    conversions: BTreeSet<(Vec<String>, String, Vec<String>, String)>,
}

/// What a written union flattens to.
#[derive(Clone)]
pub(crate) struct Flat {
    /// The identity of the flat union, `None` with fewer than two members.
    pub(crate) key: Option<String>,
    /// The members (fewer than two: the type is that member, or `null`).
    pub(crate) members: Vec<Ty>,
    /// Whether `null` was a member.
    pub(crate) nullable: bool,
}

/// One union enum.
pub(crate) struct UnionEnum {
    /// The enum's Rust name (already de-collided within its module).
    pub(crate) rust_name: String,
    /// The members, in the name's order, with their variant names.
    pub(crate) arms: Vec<UnionArm>,
    /// `TypeVar` names appearing in the arms, first-appearance order — the
    /// enum's own Rust generic parameters (`StringOrT<T>`). Empty for a
    /// fully concrete union. A `TypeVar` arm is bound by each use site,
    /// which supplies these as the reference's `<…>` arguments.
    pub(crate) generic_params: Vec<String>,
    /// The arms, by index, in the order the union is first written: a value
    /// that fits several arms is matched to the first of them in this order
    /// (rule 9), while the variants follow the name's order.
    pub(crate) trial_order: Vec<usize>,
    /// The recursive alias whose body this union is: in its codecs the
    /// alias's own references cross self-describing, as the library
    /// describes them (`unknown`).
    pub(crate) recursive_alias: Option<baml_sdkgen_types::Name>,
    shape: UnionShape,
}

pub(crate) struct UnionArm {
    pub(crate) variant: String,
    pub(crate) kind: UnionArmKind,
    /// The member with aliases expanded: the same member of another union
    /// has the same canonical type.
    pub(crate) canonical: Ty,
}

pub(crate) enum UnionArmKind {
    /// A payload-carrying arm (`Int(i64)`, `Resume(crate::…::Resume)`).
    Payload(Ty),
    /// A literal arm: a unit variant carrying its wire value.
    Literal(baml_base::Literal),
}

/// A `From` from an alias's union into a wider union it was spliced into.
pub(crate) struct Conversion<'r> {
    pub(crate) from_leaf: &'r [String],
    pub(crate) from: &'r UnionEnum,
    pub(crate) into: &'r UnionEnum,
}

impl UnionRegistry {
    /// The enum for a written union in a module (`items` as written, `null`
    /// included or not).
    pub(crate) fn lookup(&self, leaf: &[String], items: &[Ty]) -> Option<&UnionEnum> {
        let key = match self.flat(items) {
            Some(flat) => flat.key.as_ref()?,
            None => self.stripped.get(&written_key(&strip_null(items).0))?,
        };
        self.by_leaf.get(leaf)?.get(key)
    }

    /// What a written union flattens to, when the program writes it.
    pub(crate) fn flat(&self, items: &[Ty]) -> Option<&Flat> {
        self.written.get(&written_key(items))
    }

    /// Every (module, enum) pair, in deterministic (module, key) order.
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Vec<String>, &UnionEnum)> {
        self.by_leaf
            .iter()
            .flat_map(|(leaf, shapes)| shapes.values().map(move |e| (leaf, e)))
    }

    /// The rule 6 conversions into the enums of `leaf`.
    pub(crate) fn conversions_into(&self, leaf: &[String]) -> Vec<Conversion<'_>> {
        self.conversions
            .iter()
            .filter(|(into_leaf, ..)| into_leaf.as_slice() == leaf)
            .filter_map(|(into_leaf, into_key, from_leaf, from_key)| {
                let into = self.by_leaf.get(into_leaf)?.get(into_key)?;
                let from = self.by_leaf.get(from_leaf)?.get(from_key)?;
                Some(Conversion {
                    from_leaf,
                    from,
                    into,
                })
            })
            .collect()
    }
}

/// Stable identity of a written union (its items as written).
fn written_key(items: &[Ty]) -> String {
    items
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>()
        .join("\0")
}

/// Strip the optionality arm from a union: `(arms-without-null, had_null)`.
pub(crate) fn strip_null(items: &[Ty]) -> (Vec<Ty>, bool) {
    let non_null: Vec<Ty> = items
        .iter()
        .filter(|t| !matches!(t, Ty::Null))
        .cloned()
        .collect();
    let had_null = non_null.len() != items.len();
    (non_null, had_null)
}

/// Collect every representable union in the pool into its module.
///
/// Unions with unsupported or non-discriminable members are simply not
/// registered — the symbols using them fail translation with a reason at
/// their own emission site, so no separate warning is recorded here.
pub(crate) fn collect(pool: &SymbolPool, analysis: &Analysis) -> UnionRegistry {
    let namer = UnionNamer::new(pool);
    let mut registry = UnionRegistry::default();

    let mut symbols: Vec<_> = pool.iter().collect();
    symbols.sort_by_key(|(name, _)| *name);
    for (name, symbol) in symbols {
        let leaf = analysis.names.module_path(name).to_vec();
        let mut tys: Vec<&Ty> = Vec::new();
        let mut throws_tys: Vec<&Ty> = Vec::new();
        match symbol {
            Symbol::Function(function) => {
                tys.extend(function.arguments.iter().map(|a| &a.ty));
                tys.push(&function.return_type);
                if let Some(throws) = &function.throws {
                    throws_tys.push(throws);
                }
            }
            Symbol::Class(class) => {
                if !analysis.is_emitted(name) {
                    continue;
                }
                tys.extend(ClassShape::of(class).properties().iter().map(|p| &p.ty));
                // Method signatures surface unions too: the bindings in
                // the class's `impl` block translate against this same
                // module's registry.
                for method in class.static_methods.iter().chain(&class.instance_methods) {
                    tys.extend(method.arguments.iter().map(|a| &a.ty));
                    tys.push(&method.return_type);
                    if let Some(throws) = &method.throws {
                        throws_tys.push(throws);
                    }
                }
            }
            Symbol::Enum(_) => {}
            Symbol::TypeAlias(alias) => {
                // `json` is `baml_bridge::Json`, not an enum of its members.
                if !analysis.is_emitted(name) || crate::translate_ty::is_canonical_json(name) {
                    continue;
                }
                // An alias of a union is a `pub type` of the union's enum.
                tys.push(&alias.resolves_to);
            }
            Symbol::Interface(_) => {}
        }
        for ty in tys {
            register_unions_in(ty, &leaf, &namer, analysis, &mut registry);
        }
        for ty in throws_tys {
            if let Some(filtered) = filter_throws_type(ty, analysis) {
                register_unions_in(&filtered, &leaf, &namer, analysis, &mut registry);
            }
        }
    }

    for (alias, body) in analysis.recursive_aliases() {
        let shape = namer.shape(body);
        if shape.members.len() >= 2
            && let Some(union_enum) = registry
                .by_leaf
                .get_mut(analysis.names.module_path(alias))
                .and_then(|shapes| shapes.get_mut(&shape.key()))
        {
            union_enum.recursive_alias = Some(alias.clone());
        }
    }

    // Rule 4's names per module, then `_` for a name a user type holds.
    for (leaf, shapes) in &mut registry.by_leaf {
        let mut enums: Vec<&mut UnionEnum> = shapes.values_mut().collect();
        let union_shapes: Vec<UnionShape> = enums.iter().map(|e| e.shape.clone()).collect();
        let names = name_unions(&union_shapes);
        let mut taken: HashSet<String> = analysis.type_names_in(leaf);
        for (union_enum, name) in enums.iter_mut().zip(names) {
            union_enum.rust_name = name.pascal();
            while taken.contains(&union_enum.rust_name) {
                union_enum.rust_name.push('_');
            }
            taken.insert(union_enum.rust_name.clone());
        }
    }

    registry
}

/// Project a throws contract onto Rust's typed error surface. Open interfaces
/// are omitted recursively; values selecting those arms remain available as
/// `baml_bridge::Error::Runtime` instead of entering a misleading typed arm.
pub(crate) fn filter_throws_type(ty: &Ty, analysis: &Analysis) -> Option<Ty> {
    match ty {
        Ty::Interface(..) => None,
        Ty::Union(items) => {
            let representable = items
                .iter()
                .filter_map(|item| filter_throws_type(item, analysis))
                .filter(|item| arm_is_representable(item, analysis))
                .collect::<Vec<_>>();
            if representable.is_empty() {
                None
            } else {
                Some(Ty::Union(representable.into()))
            }
        }
        Ty::List(inner) => Some(Ty::List(Box::new(filter_throws_type(inner, analysis)?))),
        Ty::Map { key, value } => Some(Ty::Map {
            key: key.clone(),
            value: Box::new(filter_throws_type(value, analysis)?),
        }),
        Ty::Class(name, args) => {
            if !analysis.is_emitted(name) {
                return None;
            }
            let args = args
                .iter()
                .map(|arg| filter_throws_type(arg, analysis))
                .collect::<Option<Box<[_]>>>()?;
            Some(Ty::Class(name.clone(), args))
        }
        Ty::Tuple(items) => Some(Ty::Tuple(
            items
                .iter()
                .map(|item| filter_throws_type(item, analysis))
                .collect::<Option<Box<[_]>>>()?,
        )),
        Ty::TypeAlias(name)
            if !crate::translate_ty::is_canonical_json(name) && !analysis.is_emitted(name) =>
        {
            None
        }
        _ => Some(ty.clone()),
    }
}

/// Walk a type and register every representable union of two or more flat
/// members in it, and what every written union flattens to.
fn register_unions_in(
    ty: &Ty,
    leaf: &[String],
    namer: &UnionNamer<'_>,
    analysis: &Analysis,
    registry: &mut UnionRegistry,
) {
    match ty {
        // `json` is `baml_bridge::Json`, one member however its alias
        // flattens: `json?` is `Option<Json>`, and `json` beside other
        // members is unsupported.
        Ty::Union(items) if has_json_member(items, analysis) => {
            let (members, nullable) = strip_null(items);
            let flat = Flat {
                key: None,
                members,
                nullable,
            };
            registry.written.entry(written_key(items)).or_insert(flat);
            for item in items {
                register_unions_in(item, leaf, namer, analysis, registry);
            }
        }
        Ty::Union(items) => {
            let shape = namer.shape(ty);
            let members: Vec<Ty> = shape.members.iter().map(|m| m.ty.clone()).collect();
            let key = (members.len() >= 2).then(|| shape.key());
            let flat = Flat {
                key: key.clone(),
                members,
                nullable: shape.nullable,
            };
            registry
                .written
                .entry(written_key(items))
                .or_insert_with(|| flat.clone());
            // Some callers look the enum up with `null` taken out.
            if let Some(key) = &flat.key {
                registry
                    .stripped
                    .entry(written_key(&strip_null(items).0))
                    .or_insert_with(|| key.clone());
            }
            if let Some(key) = key
                && let Some(union_enum) = synthesize(&shape, analysis)
            {
                let entry = registry
                    .by_leaf
                    .entry(leaf.to_vec())
                    .or_default()
                    .entry(key.clone())
                    .or_insert(union_enum);
                if entry.trial_order.is_empty() {
                    let mut order: Vec<usize> = namer
                        .written_order(ty)
                        .iter()
                        .filter_map(|member| {
                            entry.arms.iter().position(|arm| arm.canonical == *member)
                        })
                        .collect();
                    for index in 0..entry.arms.len() {
                        if !order.contains(&index) {
                            order.push(index);
                        }
                    }
                    entry.trial_order = order;
                }
                // Rule 6: an alias of a union spliced into this one
                // converts into it.
                for item in items {
                    if let Ty::TypeAlias(alias) = item
                        && analysis.is_emitted(alias)
                    {
                        let from = namer.shape(item);
                        if from.members.len() >= 2 && from.key() != key {
                            registry.conversions.insert((
                                leaf.to_vec(),
                                key.clone(),
                                analysis.names.module_path(alias).to_vec(),
                                from.key(),
                            ));
                        }
                    }
                }
            }
            for item in items {
                register_unions_in(item, leaf, namer, analysis, registry);
            }
        }
        Ty::List(inner) => register_unions_in(inner, leaf, namer, analysis, registry),
        Ty::Map { key: _, value, .. } => register_unions_in(value, leaf, namer, analysis, registry),
        // A union nested inside a generic instantiation (`GenericBox<int |
        // string>`) or a tuple.
        Ty::Class(_, args) | Ty::Tuple(args) => {
            for arg in args {
                register_unions_in(arg, leaf, namer, analysis, registry);
            }
        }
        // A union nested inside a function-typed field, parameter, return, or
        // throws clause.
        Ty::Function {
            params,
            ret,
            throws,
        } => {
            for param in params {
                register_unions_in(&param.ty, leaf, namer, analysis, registry);
            }
            register_unions_in(ret, leaf, namer, analysis, registry);
            if !matches!(throws.as_ref(), Ty::Never) {
                register_unions_in(throws, leaf, namer, analysis, registry);
            }
        }
        _ => {}
    }
}

/// Whether a written union has `json` among its members (directly, behind
/// an alias, or in a nested union): `json` is `baml_bridge::Json`, which
/// spans the other members on the wire, so such a union is unsupported.
fn has_json_member(items: &[Ty], analysis: &Analysis) -> bool {
    items.iter().any(|item| match item {
        Ty::TypeAlias(name) => {
            crate::translate_ty::is_canonical_json(name) || analysis.is_json_alias(name)
        }
        Ty::Union(inner) => has_json_member(inner, analysis),
        _ => false,
    })
}

/// The reasons a flat member list cannot become a Rust enum: a member the
/// SDK cannot read on its own (`json` beside others, a bigint literal).
/// Members that one value can fit (a `string` member beside a string
/// literal) are fine: the wire names the member where it can, and where it
/// cannot the value is matched to the first member in the order the union
/// is written, as BAML matches it (rule 9). Shared by the class-fixpoint
/// checks in `analyze` and [`collect`] so the two can never disagree.
pub(crate) fn shape_error(members: &[Ty]) -> Option<String> {
    for member in members {
        match member {
            // `json` already spans null, bool, numbers, strings, lists and
            // maps, so beside any other member the wire value alone cannot
            // pick the member — fail closed.
            Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => {
                return Some(format!(
                    "unsupported union member: {member} alongside other members (it overlaps \
                     them on the wire)"
                ));
            }
            Ty::Literal(baml_base::Literal::Bigint(_), ..) => {
                return Some(format!("unsupported union member: bigint literal {member}"));
            }
            _ => {}
        }
    }
    None
}

/// Build the enum for a flat union, or `None` when it is unsupported
/// ([`shape_error`]) or a member references a type that is not emitted
/// (the using symbol then fails translation with its own reason).
fn synthesize(shape: &UnionShape, analysis: &Analysis) -> Option<UnionEnum> {
    let members: Vec<Ty> = shape.members.iter().map(|m| m.ty.clone()).collect();
    if shape_error(&members).is_some() {
        return None;
    }
    let mut built = Vec::new();
    for member in &shape.members {
        let kind = match &member.ty {
            Ty::Literal(value, ..) => UnionArmKind::Literal(value.clone()),
            ty if arm_is_representable(ty, analysis) => UnionArmKind::Payload(ty.clone()),
            _ => return None,
        };
        let mut variant = member.component.pascal();
        // The one PascalCase word Rust reserves.
        if variant == "Self" {
            variant.push('_');
        }
        built.push(UnionArm {
            variant,
            kind,
            canonical: member.canonical.clone(),
        });
    }
    Some(UnionEnum {
        rust_name: shape.name().pascal(),
        arms: built,
        generic_params: union_generic_params(&members),
        trial_order: Vec::new(),
        recursive_alias: None,
        shape: shape.clone(),
    })
}

/// The `TypeVar` names appearing anywhere in the arms, in first-appearance
/// order — the synthesized enum's own generic parameters.
fn union_generic_params(arms: &[Ty]) -> Vec<String> {
    let mut params = Vec::new();
    let mut seen = HashSet::new();
    for arm in arms {
        collect_arm_type_vars(arm, &mut params, &mut seen);
    }
    params
}

fn collect_arm_type_vars(ty: &Ty, out: &mut Vec<String>, seen: &mut HashSet<String>) {
    match ty {
        Ty::TypeVar(var) => {
            let name = var.as_str().to_string();
            if seen.insert(name.clone()) {
                out.push(name);
            }
        }
        Ty::List(inner) => collect_arm_type_vars(inner, out, seen),
        Ty::Map { key, value, .. } => {
            collect_arm_type_vars(key, out, seen);
            collect_arm_type_vars(value, out, seen);
        }
        Ty::Union(items) | Ty::Tuple(items) => items
            .iter()
            .for_each(|item| collect_arm_type_vars(item, out, seen)),
        Ty::Class(_, args) => args
            .iter()
            .for_each(|arg| collect_arm_type_vars(arg, out, seen)),
        _ => {}
    }
}

/// Whether a payload arm's type is representable given the emitted set
/// (the structural checks live in [`shape_error`]).
pub(crate) fn arm_is_representable(ty: &Ty, analysis: &Analysis) -> bool {
    match ty {
        Ty::Int | Ty::Bigint | Ty::Float | Ty::String | Ty::Bool | Ty::Uint8Array => true,
        // A `TypeVar` arm makes the enum generic over that param: the
        // variant holds a bare `T`. Whether `T` is actually in scope at the
        // use site is enforced when the reference is translated.
        Ty::TypeVar(..) => true,
        Ty::Class(name, args) => args.is_empty() && analysis.is_emitted(name),
        Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => true,
        Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::TypeAlias(name) => {
            analysis.is_emitted(name)
        }
        Ty::List(inner) => arm_is_representable(inner, analysis),
        Ty::Tuple(items) => {
            crate::translate_ty::tuple_arity_is_supported(items.len())
                && items
                    .iter()
                    .all(|item| matches!(item, Ty::Null) || arm_is_representable(item, analysis))
        }
        Ty::Map { key, value, .. } => {
            matches!(key.as_ref(), Ty::String) && arm_is_representable(value, analysis)
        }
        // A nested union arm inside a list/map arm collapses to its only
        // non-null member here; real multi-arm nesting is rejected
        // upstream by `Ty::validate`.
        Ty::Union(items) => {
            let (arms, _) = strip_null(items);
            arms.len() == 1 && arm_is_representable(&arms[0], analysis)
        }
        Ty::Null
        | Ty::Literal(..)
        | Ty::Media(..)
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Interface(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Never => false,
    }
}
