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

#[derive(Default)]
pub(crate) struct UnionRegistry {
    by_leaf: BTreeMap<Vec<String>, BTreeMap<String, UnionEnum>>,
    written: HashMap<String, Flat>,
    stripped: HashMap<String, String>,
    conversions: BTreeSet<(Vec<String>, String, Vec<String>, String)>,
}

#[derive(Clone)]
pub(crate) struct Flat {
    pub(crate) key: Option<String>,
    pub(crate) members: Vec<Ty>,
    pub(crate) nullable: bool,
}

pub(crate) struct UnionEnum {
    pub(crate) rust_name: String,
    pub(crate) arms: Vec<UnionArm>,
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
    pub(crate) canonical: Ty,
}

pub(crate) enum UnionArmKind {
    Payload(Ty),
    Literal(baml_base::Literal),
}

pub(crate) struct Conversion<'r> {
    pub(crate) from_leaf: &'r [String],
    pub(crate) from: &'r UnionEnum,
    pub(crate) into: &'r UnionEnum,
}

impl UnionRegistry {
    pub(crate) fn lookup(&self, leaf: &[String], items: &[Ty]) -> Option<&UnionEnum> {
        let key = match self.flat(items) {
            Some(flat) => flat.key.as_ref()?,
            None => self.stripped.get(&written_key(&strip_null(items).0))?,
        };
        self.by_leaf.get(leaf)?.get(key)
    }

    pub(crate) fn flat(&self, items: &[Ty]) -> Option<&Flat> {
        self.written.get(&written_key(items))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Vec<String>, &UnionEnum)> {
        self.by_leaf
            .iter()
            .flat_map(|(leaf, shapes)| shapes.values().map(move |e| (leaf, e)))
    }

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

fn written_key(items: &[Ty]) -> String {
    items
        .iter()
        .map(std::string::ToString::to_string)
        .collect::<Vec<_>>()
        .join("\0")
}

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
                if !analysis.is_emitted(name) || crate::translate_ty::is_canonical_json(name) {
                    continue;
                }
                tys.push(&alias.resolves_to);
            }
            Symbol::Interface(interface) if analysis.backend == crate::Backend::Native => {
                if !analysis.is_emitted(name) {
                    continue;
                }
                for prop in &interface.fields {
                    tys.push(&prop.ty);
                }
                if name.is_local() {
                    for method in &interface.methods {
                        if !method.is_instance {
                            continue;
                        }
                        for arg in &method.function.arguments {
                            tys.push(&arg.ty);
                        }
                        tys.push(&method.function.return_type);
                        if let Some(throws) = &method.function.throws {
                            throws_tys.push(throws);
                        }
                    }
                }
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

fn register_unions_in(
    ty: &Ty,
    leaf: &[String],
    namer: &UnionNamer<'_>,
    analysis: &Analysis,
    registry: &mut UnionRegistry,
) {
    match ty {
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
        Ty::Class(_, args) | Ty::Tuple(args) => {
            for arg in args {
                register_unions_in(arg, leaf, namer, analysis, registry);
            }
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                register_unions_in(&param.ty, leaf, namer, analysis, registry);
            }
            register_unions_in(ret, leaf, namer, analysis, registry);
            if !matches!(throws.as_ref(), Ty::Never) {
                register_unions_in(throws, leaf, namer, analysis, registry);
            }
        }
        Ty::Future(val, throws) => {
            register_unions_in(val, leaf, namer, analysis, registry);
            if !matches!(throws.as_ref(), Ty::Never) {
                register_unions_in(throws, leaf, namer, analysis, registry);
            }
        }
        _ => {}
    }
}

fn has_json_member(items: &[Ty], analysis: &Analysis) -> bool {
    items.iter().any(|item| match item {
        Ty::TypeAlias(name) => {
            crate::translate_ty::is_canonical_json(name) || analysis.is_json_alias(name)
        }
        Ty::Union(inner) => has_json_member(inner, analysis),
        _ => false,
    })
}

pub(crate) fn shape_error(members: &[Ty]) -> Option<String> {
    for member in members {
        match member {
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
        generic_params: union_generic_params(&members, analysis),
        trial_order: Vec::new(),
        recursive_alias: None,
        shape: shape.clone(),
    })
}

fn union_generic_params(arms: &[Ty], analysis: &Analysis) -> Vec<String> {
    let mut params = Vec::new();
    let mut seen = HashSet::new();
    for arm in arms {
        collect_arm_type_vars(arm, analysis, &mut params, &mut seen);
    }
    params
}

fn collect_arm_type_vars(
    ty: &Ty,
    analysis: &Analysis,
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
) {
    match ty {
        Ty::TypeVar(var) => {
            let name = var.as_str().to_string();
            if seen.insert(name.clone()) {
                out.push(name);
            }
        }
        Ty::List(inner) => collect_arm_type_vars(inner, analysis, out, seen),
        Ty::Map { key, value, .. } => {
            collect_arm_type_vars(key, analysis, out, seen);
            collect_arm_type_vars(value, analysis, out, seen);
        }
        Ty::Union(items) | Ty::Tuple(items) => items
            .iter()
            .for_each(|item| collect_arm_type_vars(item, analysis, out, seen)),
        Ty::Class(_, args) | Ty::Interface(_, args, _) => args
            .iter()
            .for_each(|arg| collect_arm_type_vars(arg, analysis, out, seen)),
        Ty::Future(val, throws) => {
            collect_arm_type_vars(val, analysis, out, seen);
            if !matches!(throws.as_ref(), Ty::Never)
                && let Some(filtered) = filter_throws_type(throws, analysis)
            {
                collect_arm_type_vars(&filtered, analysis, out, seen);
            }
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                collect_arm_type_vars(&param.ty, analysis, out, seen);
            }
            collect_arm_type_vars(ret, analysis, out, seen);
            if !matches!(throws.as_ref(), Ty::Never)
                && let Some(filtered) = filter_throws_type(throws, analysis)
            {
                collect_arm_type_vars(&filtered, analysis, out, seen);
            }
        }
        _ => {}
    }
}

pub(crate) fn arm_is_representable(ty: &Ty, analysis: &Analysis) -> bool {
    let native = analysis.backend == crate::Backend::Native;
    match ty {
        Ty::Int | Ty::Bigint | Ty::Float | Ty::String | Ty::Bool | Ty::Uint8Array => true,
        Ty::TypeVar(..) => true,
        Ty::Class(name, args) => {
            analysis.is_emitted(name)
                && (args.is_empty()
                    || (native
                        && args.iter().all(|arg| {
                            matches!(arg, Ty::Null) || arm_is_representable(arg, analysis)
                        })))
        }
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
        Ty::Future(val, throws) if native => {
            (matches!(val.as_ref(), Ty::Null) || arm_is_representable(val, analysis))
                && (matches!(throws.as_ref(), Ty::Never | Ty::Unknown)
                    || arm_is_representable(throws, analysis))
        }
        Ty::Function { .. } if native => crate::native::check(ty, analysis).is_ok(),
        // A nested union arm inside a list/map arm collapses to its only
        // non-null member here; real multi-arm nesting is rejected
        // upstream by `Ty::validate`.
        Ty::Union(items) => {
            let (arms, _) = strip_null(items);
            arms.len() == 1 && arm_is_representable(&arms[0], analysis)
        }
        Ty::Interface(name, args, _) if native => {
            analysis.is_emitted(name) && args.iter().all(|a| arm_is_representable(a, analysis))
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
