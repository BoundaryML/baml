use std::collections::{BTreeMap, HashMap, HashSet};

use baml_sdkgen_types::{Symbol, SymbolPool, Ty};

use crate::{
    analyze::{Analysis, ClassShape},
    idents,
};

#[derive(Default)]
pub(crate) struct UnionRegistry {
    by_leaf: BTreeMap<Vec<String>, BTreeMap<String, UnionEnum>>,
}

pub(crate) struct UnionEnum {
    pub(crate) rust_name: String,
    pub(crate) arms: Vec<UnionArm>,
    pub(crate) generic_params: Vec<String>,
}

pub(crate) struct UnionArm {
    pub(crate) variant: String,
    pub(crate) kind: UnionArmKind,
}

pub(crate) enum UnionArmKind {
    Payload(Ty),
    StringLiteral(String),
}

impl UnionRegistry {
    pub(crate) fn lookup(&self, leaf: &[String], arms: &[Ty]) -> Option<&UnionEnum> {
        self.by_leaf.get(leaf)?.get(&shape_key(arms))
    }

    pub(crate) fn iter(&self) -> impl Iterator<Item = (&Vec<String>, &UnionEnum)> {
        self.by_leaf
            .iter()
            .flat_map(|(leaf, shapes)| shapes.values().map(move |e| (leaf, e)))
    }
}

fn shape_key(arms: &[Ty]) -> String {
    arms.iter()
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

pub(crate) fn collect(pool: &SymbolPool, analysis: &Analysis) -> UnionRegistry {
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
                if !analysis.is_emitted(name) {
                    continue;
                }
                tys.push(&alias.resolves_to);
            }
        }
        for ty in tys {
            register_unions_in(ty, &leaf, analysis, &mut registry);
        }
        for ty in throws_tys {
            if let Some(filtered) = filter_throws_type(ty, analysis) {
                register_unions_in(&filtered, &leaf, analysis, &mut registry);
            }
        }
    }

    for (leaf, shapes) in &mut registry.by_leaf {
        let mut taken: HashSet<String> = analysis.type_names_in(leaf);
        for union_enum in shapes.values_mut() {
            while taken.contains(&union_enum.rust_name) {
                union_enum.rust_name.push('_');
            }
            taken.insert(union_enum.rust_name.clone());
        }
    }

    registry
}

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

fn register_unions_in(ty: &Ty, leaf: &[String], analysis: &Analysis, registry: &mut UnionRegistry) {
    match ty {
        Ty::Union(items) => {
            let (arms, _) = strip_null(items);
            if arms.len() >= 2
                && let Some(union_enum) = synthesize(&arms, analysis)
            {
                registry
                    .by_leaf
                    .entry(leaf.to_vec())
                    .or_default()
                    .entry(shape_key(&arms))
                    .or_insert(union_enum);
            }
            for item in items {
                register_unions_in(item, leaf, analysis, registry);
            }
        }
        Ty::List(inner) => register_unions_in(inner, leaf, analysis, registry),
        Ty::Map { key: _, value, .. } => register_unions_in(value, leaf, analysis, registry),
        Ty::Class(_, args) | Ty::Tuple(args) => {
            for arg in args {
                register_unions_in(arg, leaf, analysis, registry);
            }
        }
        _ => {}
    }
}

pub(crate) fn shape_error(arms: &[Ty]) -> Option<String> {
    let mut has_bare_string_arm = false;
    let mut has_string_literal_arm = false;
    for arm in arms {
        match arm {
            Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => {
                return Some(format!(
                    "unsupported union arm: {arm} alongside other arms (it overlaps them on \
                     the wire)"
                ));
            }
            Ty::Literal(baml_base::Literal::String(_), ..) => has_string_literal_arm = true,
            Ty::Literal(lit, ..) => {
                return Some(format!(
                    "unsupported union arm: non-string literal ({lit:?})"
                ));
            }
            Ty::String => has_bare_string_arm = true,
            _ => {}
        }
    }
    if let Err(reason) = variant_names(arms) {
        return Some(reason);
    }
    if has_bare_string_arm && has_string_literal_arm {
        return Some(
            "union mixes a `string` arm with string-literal arms, which are \
             indistinguishable on the wire"
                .to_string(),
        );
    }
    None
}

fn synthesize(arms: &[Ty], analysis: &Analysis) -> Option<UnionEnum> {
    if shape_error(arms).is_some() {
        return None;
    }
    let variants = variant_names(arms).ok()?;
    let mut built = Vec::new();
    for (arm, variant) in arms.iter().zip(variants) {
        let kind = match arm {
            Ty::Literal(baml_base::Literal::String(value), ..) => {
                UnionArmKind::StringLiteral(value.clone())
            }
            supported if arm_is_representable(supported, analysis) => {
                UnionArmKind::Payload(arm.clone())
            }
            _ => return None,
        };
        built.push(UnionArm { variant, kind });
    }
    let rust_name = built
        .iter()
        .map(|arm| arm.variant.as_str())
        .collect::<Vec<_>>()
        .join("Or");
    Some(UnionEnum {
        rust_name,
        arms: built,
        generic_params: union_generic_params(arms),
    })
}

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

pub(crate) fn arm_is_representable(ty: &Ty, analysis: &Analysis) -> bool {
    match ty {
        Ty::Int | Ty::Bigint | Ty::Float | Ty::String | Ty::Bool | Ty::Uint8Array => true,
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
        Ty::Union(items) => {
            let (arms, _) = strip_null(items);
            arms.len() == 1 && arm_is_representable(&arms[0], analysis)
        }
        Ty::Null
        | Ty::Literal(..)
        | Ty::Media(..)
        | Ty::Unknown
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Interface(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Never => false,
    }
}

fn variant_names(arms: &[Ty]) -> Result<Vec<String>, String> {
    let mut depths = vec![0; arms.len()];
    loop {
        let names = arms
            .iter()
            .zip(&depths)
            .map(|(arm, &depth)| {
                variant_name(arm, depth).ok_or_else(|| format!("unsupported union arm: {arm}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut indices_by_name: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, name) in names.iter().enumerate() {
            indices_by_name.entry(name).or_default().push(index);
        }
        let clashing: Vec<usize> = indices_by_name
            .values()
            .filter(|indices| indices.len() > 1)
            .flatten()
            .copied()
            .collect();
        if clashing.is_empty() {
            return Ok(names);
        }
        let mut qualified_further = false;
        for index in clashing {
            if depths[index] < namespace_depth(&arms[index]) {
                depths[index] += 1;
                qualified_further = true;
            }
        }
        if !qualified_further {
            let mut seen = HashSet::new();
            let duplicate = names
                .iter()
                .find(|name| !seen.insert(name.as_str()))
                .expect("a clash has a repeated name");
            return Err(format!(
                "union arms produce a duplicate variant name `{duplicate}`, even \
                 when qualified by namespace"
            ));
        }
    }
}

fn namespace_depth(arm: &Ty) -> usize {
    match arm {
        Ty::Class(name, _) | Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::TypeAlias(name) => {
            baml_sdkgen_types::namespace_segments(name).len()
        }
        Ty::List(inner) | Ty::Map { value: inner, .. } => namespace_depth(inner),
        Ty::Union(items) => match strip_null(items).0.as_slice() {
            [only] => namespace_depth(only),
            _ => 0,
        },
        _ => 0,
    }
}

fn variant_name(arm: &Ty, qualify: usize) -> Option<String> {
    match arm {
        Ty::Int => Some("Int".to_string()),
        Ty::Bigint => Some("Bigint".to_string()),
        Ty::Float => Some("Float".to_string()),
        Ty::String => Some("String".to_string()),
        Ty::Bool => Some("Bool".to_string()),
        Ty::Uint8Array => Some("Uint8Array".to_string()),
        Ty::Class(name, _) | Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::TypeAlias(name) => {
            let segments = baml_sdkgen_types::namespace_segments(name);
            let prefix: String = segments[segments.len().saturating_sub(qualify)..]
                .iter()
                .map(|segment| idents::pascal_case(segment))
                .collect();
            Some(format!("{prefix}{}", name.name()))
        }
        Ty::TypeVar(var) => Some(var.as_str().to_string()),
        Ty::List(inner) => Some(format!("{}List", variant_name(inner, qualify)?)),
        Ty::Tuple(items) => {
            let mut name = String::new();
            for item in items {
                match item {
                    Ty::Null => name.push_str("Null"),
                    item => name.push_str(&variant_name(item, qualify)?),
                }
            }
            name.push_str("Tuple");
            Some(name)
        }
        Ty::Map { key: _, value, .. } => Some(format!("{}Map", variant_name(value, qualify)?)),
        Ty::Literal(baml_base::Literal::String(value), ..) => {
            let mut chars = value.chars();
            let first = chars.next()?;
            if !first.is_ascii_alphabetic() {
                return None;
            }
            let rest: String = chars.collect();
            if !rest.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return None;
            }
            Some(format!("{}{rest}", first.to_ascii_uppercase()))
        }
        Ty::Union(items) => {
            let (arms, _) = strip_null(items);
            match arms.as_slice() {
                [only] => variant_name(only, qualify),
                _ => None,
            }
        }
        Ty::Null
        | Ty::Literal(..)
        | Ty::Media(..)
        | Ty::Unknown
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Interface(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Never => None,
    }
}
