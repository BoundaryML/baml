use std::collections::{BTreeMap, HashMap, HashSet};

use baml_sdkgen_types::{
    Class, ClassCrossing, ClassProperty, Name, NamingConvention, Symbol, SymbolPool, Ty,
};

use crate::{SkipWarning, names::RustNames};

pub(crate) struct Analysis {
    pub(crate) emitted: HashSet<Name>,
    scc: HashMap<Name, usize>,
    pub(crate) names: RustNames,
    type_names_by_leaf: HashMap<Vec<String>, HashSet<String>>,
    alias_bodies: HashMap<Name, Ty>,
    serde: HashSet<Name>,
    json_tags: HashMap<Name, JsonTag>,
    lacks_std_traits: HashSet<Name>,
    bridged: HashSet<Name>,
    crossings: HashMap<Name, ClassCrossing>,
    json_aliases: HashSet<Name>,
}

impl Analysis {
    pub(crate) fn is_emitted(&self, name: &Name) -> bool {
        self.emitted.contains(name)
    }

    pub(crate) fn is_json_alias(&self, name: &Name) -> bool {
        self.json_aliases.contains(name)
    }

    pub(crate) fn needs_box(&self, owner: &Name, target: &Name) -> bool {
        match (self.scc.get(owner), self.scc.get(target)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    pub(crate) fn alias_body(&self, name: &Name) -> Option<&Ty> {
        self.alias_bodies.get(name)
    }

    pub(crate) fn type_names_in(&self, leaf: &[String]) -> HashSet<String> {
        self.type_names_by_leaf
            .get(leaf)
            .cloned()
            .unwrap_or_default()
    }

    pub(crate) fn crossing(&self, name: &Name) -> Option<ClassCrossing> {
        self.crossings.get(name).copied()
    }

    pub(crate) fn derives_serde(&self, name: &Name) -> bool {
        self.serde.contains(name)
    }

    pub(crate) fn json_tags_in<'a>(&'a self, ty: &'a Ty) -> Vec<&'a JsonTag> {
        fn walk<'a>(
            analysis: &'a Analysis,
            ty: &'a Ty,
            seen: &mut HashSet<&'a Name>,
            out: &mut Vec<&'a JsonTag>,
        ) {
            match ty {
                Ty::Class(name, _) => out.extend(analysis.json_tags.get(name)),
                Ty::Union(items) => {
                    for item in items {
                        walk(analysis, item, seen, out);
                    }
                }
                Ty::TypeAlias(alias) if seen.insert(alias) => {
                    if let Some(body) = analysis.alias_body(alias) {
                        walk(analysis, body, seen, out);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        walk(self, ty, &mut HashSet::new(), &mut out);
        out
    }

    pub(crate) fn literal_of<'a>(&'a self, ty: &'a Ty) -> Option<&'a baml_base::Literal> {
        literal_through_aliases(ty, &self.alias_bodies)
    }

    pub(crate) fn has_serde(&self, ty: &Ty) -> bool {
        has_serde(ty, &self.serde)
    }

    pub(crate) fn has_std_traits(&self, ty: &Ty) -> bool {
        has_std_traits(ty, &self.lacks_std_traits, &self.bridged)
    }
}

pub(crate) enum ClassShape<'a> {
    Fields(&'a [ClassProperty]),
    Opaque,
    Bridged,
    Media,
}

impl<'a> ClassShape<'a> {
    pub(crate) fn properties(&self) -> &'a [ClassProperty] {
        match self {
            Self::Fields(properties) => properties,
            Self::Opaque | Self::Bridged | Self::Media => &[],
        }
    }

    pub(crate) fn of(class: &'a Class) -> Self {
        match class.crossing {
            ClassCrossing::Fields => Self::Fields(&class.properties),
            ClassCrossing::Opaque => Self::Opaque,
            ClassCrossing::Stream
            | ClassCrossing::FunctionSpec
            | ClassCrossing::Prompt
            | ClassCrossing::HostValue => Self::Bridged,
            ClassCrossing::Media(_) => Self::Media,
        }
    }
}

pub(crate) fn analyze(
    pool: &SymbolPool,
    convention: NamingConvention,
) -> (Analysis, Vec<SkipWarning>) {
    let mut warnings = Vec::new();

    let mut classes: Vec<(&Name, &baml_sdkgen_types::Class)> = Vec::new();
    let mut aliases: Vec<(&Name, &baml_sdkgen_types::TypeAlias)> = Vec::new();
    let mut enums: HashSet<Name> = HashSet::new();
    for (name, symbol) in pool {
        match symbol {
            Symbol::Class(class) => classes.push((name, class)),
            Symbol::Enum(_) => {
                if name.name().as_str().contains('$') {
                    warnings.push(SkipWarning::new(
                        name,
                        "`$`-named types are not representable as Rust identifiers",
                    ));
                } else {
                    enums.insert(name.clone());
                }
            }
            Symbol::TypeAlias(alias) => aliases.push((name, alias)),
            Symbol::Function(_) => {}
        }
    }
    classes.sort_by_key(|(name, _)| *name);
    aliases.sort_by_key(|(name, _)| *name);

    let mut deps: BTreeMap<&Name, Vec<Name>> = BTreeMap::new();
    let mut alive: HashSet<Name> = HashSet::new();
    let mut bridged: HashSet<Name> = HashSet::new();
    for (name, class) in &classes {
        if name.name().as_str().contains('$') {
            warnings.push(SkipWarning::new(
                name,
                "`$`-named types are not representable as Rust identifiers",
            ));
            continue;
        }
        let class_params: Vec<&str> = class
            .generic_params
            .iter()
            .map(baml_base::Name::as_str)
            .collect();
        let shape = ClassShape::of(class);
        let properties = match shape {
            ClassShape::Fields(properties) => properties,
            ClassShape::Opaque => &[],
            ClassShape::Bridged => {
                bridged.insert((*name).clone());
                continue;
            }
            ClassShape::Media => {
                warnings.push(SkipWarning::new(
                    name,
                    "media values have no Rust representation yet",
                ));
                continue;
            }
        };
        let mut class_deps = Vec::new();
        let unsupported = properties.iter().find_map(|prop| {
            field_deps(&prop.ty, &class_params, &mut class_deps)
                .err()
                .map(|reason| (prop.name.as_str(), reason))
        });
        match unsupported {
            Some((field, reason)) => {
                warnings.push(SkipWarning::new(name, format!("field `{field}`: {reason}")));
            }
            None => {
                let mut used = HashSet::new();
                for prop in properties {
                    collect_non_recursive_type_vars(&prop.ty, name, &mut used);
                }
                if let ClassShape::Fields(_) = shape
                    && let Some(unused) = class_params.iter().find(|param| !used.contains(**param))
                {
                    warnings.push(SkipWarning::new(
                        name,
                        format!(
                            "generic type parameter `{unused}` is not used in a non-recursive \
                             field position (not representable as a Rust struct)"
                        ),
                    ));
                    continue;
                }
                deps.insert(name, class_deps);
                alive.insert((*name).clone());
            }
        }
    }

    for (name, alias) in &aliases {
        if name.name().as_str().contains('$') {
            warnings.push(SkipWarning::new(
                name,
                "`$`-named types are not representable as Rust identifiers",
            ));
            continue;
        }
        if crate::translate_ty::is_canonical_json(name) {
            deps.insert(name, Vec::new());
            alive.insert((*name).clone());
            continue;
        }
        if alias.recursive {
            warnings.push(SkipWarning::new(
                name,
                "recursive type aliases are not representable as a plain Rust `type` yet",
            ));
            continue;
        }
        let mut alias_deps = Vec::new();
        match field_deps(&alias.resolves_to, &[], &mut alias_deps) {
            Err(reason) => warnings.push(SkipWarning::new(name, reason)),
            Ok(()) => {
                deps.insert(name, alias_deps);
                alive.insert((*name).clone());
            }
        }
    }

    loop {
        let mut removed = Vec::new();
        for (name, class_deps) in &deps {
            if !alive.contains(*name) {
                continue;
            }
            if let Some(dead) = class_deps
                .iter()
                .find(|dep| !alive.contains(dep) && !enums.contains(dep) && !bridged.contains(dep))
            {
                warnings.push(SkipWarning::new(
                    name,
                    format!("references skipped or unknown type `{dead}`"),
                ));
                removed.push((*name).clone());
            }
        }
        if removed.is_empty() {
            break;
        }
        for name in removed {
            alive.remove(&name);
        }
    }

    let mut emitted = alive;
    emitted.extend(enums.iter().cloned());

    let serde_candidates: Vec<(&Name, Vec<&Ty>)> = classes
        .iter()
        .filter(|(name, _)| !baml_base::LangPackage::is_manifest_name(name.package().as_str()))
        .map(|(name, class)| (*name, class.properties.iter().map(|p| &p.ty).collect()))
        .chain(
            aliases
                .iter()
                .map(|(name, alias)| (*name, vec![&alias.resolves_to])),
        )
        .filter(|(name, _)| emitted.contains(*name))
        .collect();
    let mut serde: HashSet<Name> = serde_candidates
        .iter()
        .map(|(name, _)| (*name).clone())
        .collect();
    loop {
        let lacking: Vec<&Name> = serde_candidates
            .iter()
            .filter(|(name, tys)| {
                serde.contains(*name) && !tys.iter().all(|ty| has_serde(ty, &serde))
            })
            .map(|(name, _)| *name)
            .collect();
        if lacking.is_empty() {
            break;
        }
        for name in lacking {
            serde.remove(name);
        }
    }

    let std_candidates: Vec<(&Name, Vec<&Ty>)> = classes
        .iter()
        .map(|(name, class)| {
            (
                *name,
                ClassShape::of(class)
                    .properties()
                    .iter()
                    .map(|p| &p.ty)
                    .collect(),
            )
        })
        .chain(
            aliases
                .iter()
                .map(|(name, alias)| (*name, vec![&alias.resolves_to])),
        )
        .filter(|(name, _)| emitted.contains(*name))
        .collect();
    let mut lacks_std_traits: HashSet<Name> = HashSet::new();
    loop {
        let lacking: Vec<&Name> = std_candidates
            .iter()
            .filter(|(name, tys)| {
                !lacks_std_traits.contains(*name)
                    && !tys
                        .iter()
                        .all(|ty| has_std_traits(ty, &lacks_std_traits, &bridged))
            })
            .map(|(name, _)| *name)
            .collect();
        if lacking.is_empty() {
            break;
        }
        lacks_std_traits.extend(lacking.into_iter().cloned());
    }

    let class_edges: BTreeMap<&Name, Vec<&Name>> = classes
        .iter()
        .filter(|(name, _)| emitted.contains(*name))
        .map(|(name, class)| {
            let mut targets = Vec::new();
            for prop in ClassShape::of(class).properties() {
                non_heap_class_refs(&prop.ty, &emitted, &enums, &mut targets);
            }
            (*name, targets)
        })
        .chain(
            aliases
                .iter()
                .filter(|(name, _)| emitted.contains(*name))
                .map(|(name, alias)| {
                    let mut targets = Vec::new();
                    non_heap_class_refs(&alias.resolves_to, &emitted, &enums, &mut targets);
                    (*name, targets)
                }),
        )
        .collect();
    let scc = compute_sccs(&class_edges);

    let names = RustNames::build(pool, &emitted, convention);

    let mut type_names_by_leaf: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    for (name, symbol) in pool {
        if matches!(
            symbol,
            Symbol::Class(_) | Symbol::Enum(_) | Symbol::TypeAlias(_)
        ) && emitted.contains(name)
        {
            type_names_by_leaf
                .entry(names.module_path(name).to_vec())
                .or_default()
                .insert(names.type_name(name).to_string());
        }
    }

    let alias_bodies = aliases
        .iter()
        .filter(|(name, _)| {
            emitted.contains(*name) && !crate::translate_ty::is_canonical_json(name)
        })
        .map(|(name, alias)| ((*name).clone(), alias.resolves_to.clone()))
        .collect();
    let mut json_aliases: HashSet<Name> = HashSet::from([Name::from_dotted_path(
        baml_base::qualified_name::BAML_JSON_JSON,
    )]);
    loop {
        let before = json_aliases.len();
        for (name, alias) in &aliases {
            if let Ty::TypeAlias(target) = &alias.resolves_to
                && json_aliases.contains(target)
            {
                json_aliases.insert((*name).clone());
            }
        }
        if json_aliases.len() == before {
            break;
        }
    }

    let json_tags = classes
        .iter()
        .map(|(name, class)| ((*name).clone(), JsonTag::of(class, &alias_bodies)))
        .collect();
    (
        Analysis {
            emitted,
            scc,
            names,
            type_names_by_leaf,
            alias_bodies,
            serde,
            json_tags,
            lacks_std_traits,
            bridged,
            crossings: classes
                .iter()
                .map(|(name, class)| ((*name).clone(), class.crossing))
                .collect(),
            json_aliases,
        },
        warnings,
    )
}

fn field_deps(ty: &Ty, generic_params: &[&str], deps: &mut Vec<Name>) -> Result<(), String> {
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Uint8Array => Ok(()),
        Ty::List(inner) => field_deps(inner, generic_params, deps),
        Ty::Map { key, value, .. } => {
            match key.as_ref() {
                Ty::String => {}
                other => return Err(format!("unsupported map key type: {other}")),
            }
            field_deps(value, generic_params, deps)
        }
        Ty::Union(items) => {
            let (arms, _) = crate::unions::strip_null(items);
            match arms.as_slice() {
                [] => Ok(()),
                [only] => field_deps(only, generic_params, deps),
                arms => {
                    if let Some(reason) = crate::unions::shape_error(arms) {
                        return Err(reason);
                    }
                    for arm in arms {
                        field_deps(arm, generic_params, deps)?;
                    }
                    Ok(())
                }
            }
        }
        Ty::Tuple(items) => {
            if let Some(reason) = crate::translate_ty::unsupported_tuple_arity(items.len()) {
                return Err(reason);
            }
            for item in items {
                field_deps(item, generic_params, deps)?;
            }
            Ok(())
        }
        Ty::Class(name, args) => {
            deps.push(name.clone());
            for arg in args {
                field_deps(arg, generic_params, deps)?;
            }
            Ok(())
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            deps.push(name.clone());
            Ok(())
        }
        Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => Ok(()),
        Ty::TypeAlias(name) => {
            deps.push(name.clone());
            Ok(())
        }
        Ty::TypeVar(var) => {
            if generic_params.contains(&var.as_str()) {
                Ok(())
            } else {
                Err(format!(
                    "unsupported type: type variable `{}` (not a class type parameter)",
                    var.as_str()
                ))
            }
        }
        Ty::Media(kind) => Err(format!("unsupported type: media ({kind})")),
        Ty::Unknown => Err("unsupported type: unknown".to_string()),
        Ty::Function { .. } => Err("unsupported type: function".to_string()),
        Ty::Future(..) => Err("unsupported type: future handle".to_string()),
        Ty::Interface(..) => Err("unsupported type: interface".to_string()),
        Ty::Type => Err("unsupported type: reflect.Type metatype".to_string()),
        Ty::Resource => Err("unsupported type: resource handle".to_string()),
        Ty::PromptAst => Err("unsupported type: prompt AST".to_string()),
        Ty::Never => Err("unsupported type: never".to_string()),
    }
}

#[derive(Clone)]
pub(crate) struct JsonTag {
    pub(crate) literals: Vec<(String, baml_base::Literal)>,
    pub(crate) fallback: bool,
}

impl JsonTag {
    fn of(class: &baml_sdkgen_types::Class, aliases: &HashMap<Name, Ty>) -> Self {
        Self {
            literals: class
                .properties
                .iter()
                .filter_map(|prop| {
                    let literal = literal_through_aliases(&prop.ty, aliases)?;
                    Some((json_key(prop).to_string(), literal.clone()))
                })
                .collect(),
            fallback: class.properties.iter().any(|prop| prop.json_fallback),
        }
    }
}

fn literal_through_aliases<'a>(
    ty: &'a Ty,
    aliases: &'a HashMap<Name, Ty>,
) -> Option<&'a baml_base::Literal> {
    let mut seen = HashSet::new();
    let mut current = ty;
    loop {
        match current {
            Ty::Literal(literal, ..) => return Some(literal),
            Ty::TypeAlias(alias) if seen.insert(alias) => current = aliases.get(alias)?,
            _ => return None,
        }
    }
}

pub(crate) fn json_key(prop: &ClassProperty) -> &str {
    prop.json_rename.as_deref().unwrap_or(prop.name.as_str())
}

pub(crate) const STD_MAX_TUPLE_ARITY: usize = 12;

const SERDE_MAX_TUPLE_ARITY: usize = 16;

fn has_std_traits(ty: &Ty, lacking: &HashSet<Name>, bridged: &HashSet<Name>) -> bool {
    let all = |items: &[Ty]| {
        items
            .iter()
            .all(|item| has_std_traits(item, lacking, bridged))
    };
    match ty {
        Ty::Tuple(items) => items.len() <= STD_MAX_TUPLE_ARITY && all(items),
        Ty::List(inner) => has_std_traits(inner, lacking, bridged),
        Ty::Map { value, .. } => has_std_traits(value, lacking, bridged),
        Ty::Union(items) => all(items),
        Ty::Class(name, _) if bridged.contains(name) => true,
        Ty::Class(name, args) => !lacking.contains(name) && all(args),
        Ty::TypeAlias(name) => !lacking.contains(name),
        Ty::Function { .. } => false,
        _ => true,
    }
}

fn has_serde(ty: &Ty, serde: &HashSet<Name>) -> bool {
    match ty {
        Ty::Int | Ty::Float | Ty::String | Ty::Bool | Ty::Null | Ty::TypeVar(_) => true,
        Ty::Enum(_) | Ty::EnumVariant(..) => true,
        Ty::Literal(literal, ..) => !matches!(literal, baml_base::Literal::Bigint(_)),
        Ty::Bigint | Ty::Uint8Array => false,
        Ty::List(inner) => has_serde(inner, serde),
        Ty::Map { value, .. } => has_serde(value, serde),
        Ty::Tuple(items) if items.len() > SERDE_MAX_TUPLE_ARITY => false,
        Ty::Union(items) | Ty::Tuple(items) => items.iter().all(|item| has_serde(item, serde)),
        Ty::Class(name, args) => {
            serde.contains(name) && args.iter().all(|arg| has_serde(arg, serde))
        }
        Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => true,
        Ty::TypeAlias(name) => serde.contains(name),
        Ty::Media(_)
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

fn collect_non_recursive_type_vars<'a>(ty: &'a Ty, self_name: &Name, used: &mut HashSet<&'a str>) {
    match ty {
        Ty::TypeVar(var) => {
            used.insert(var.as_str());
        }
        Ty::List(inner) => collect_non_recursive_type_vars(inner, self_name, used),
        Ty::Map { key, value, .. } => {
            collect_non_recursive_type_vars(key, self_name, used);
            collect_non_recursive_type_vars(value, self_name, used);
        }
        Ty::Union(items) | Ty::Tuple(items) => items
            .iter()
            .for_each(|item| collect_non_recursive_type_vars(item, self_name, used)),
        Ty::Class(name, args) if name != self_name => args
            .iter()
            .for_each(|arg| collect_non_recursive_type_vars(arg, self_name, used)),
        _ => {}
    }
}

fn non_heap_class_refs<'a>(
    ty: &'a Ty,
    emitted: &HashSet<Name>,
    enums: &HashSet<Name>,
    out: &mut Vec<&'a Name>,
) {
    match ty {
        Ty::Class(name, args) => {
            if emitted.contains(name) && !enums.contains(name) {
                out.push(name);
            }
            for arg in args {
                non_heap_class_refs(arg, emitted, enums, out);
            }
        }
        Ty::Union(items) | Ty::Tuple(items) => {
            for item in items {
                non_heap_class_refs(item, emitted, enums, out);
            }
        }
        Ty::List(..) | Ty::Map { .. } => {}
        Ty::TypeAlias(name) if emitted.contains(name) => out.push(name),
        _ => {}
    }
}

fn compute_sccs(edges: &BTreeMap<&Name, Vec<&Name>>) -> HashMap<Name, usize> {
    struct NodeState {
        index: usize,
        lowlink: usize,
        on_stack: bool,
    }

    let mut states: HashMap<&Name, NodeState> = HashMap::new();
    let mut stack: Vec<&Name> = Vec::new();
    let mut next_index = 0;
    let mut next_scc = 0;
    let mut sccs: HashMap<Name, usize> = HashMap::new();
    let mut self_loops: HashSet<&Name> = HashSet::new();
    for (name, targets) in edges {
        if targets.contains(name) {
            self_loops.insert(name);
        }
    }

    for root in edges.keys() {
        if states.contains_key(*root) {
            continue;
        }
        let mut dfs: Vec<(&Name, usize)> = vec![(*root, 0)];
        while let Some((node, child_idx)) = dfs.pop() {
            if child_idx == 0 {
                states.insert(
                    node,
                    NodeState {
                        index: next_index,
                        lowlink: next_index,
                        on_stack: true,
                    },
                );
                next_index += 1;
                stack.push(node);
            }
            let children = edges.get(node).map(Vec::as_slice).unwrap_or_default();
            if let Some(child) = children.get(child_idx) {
                dfs.push((node, child_idx + 1));
                match states.get(*child) {
                    None => dfs.push((child, 0)),
                    Some(child_state) if child_state.on_stack => {
                        let child_index = child_state.index;
                        let state = states.get_mut(node).unwrap();
                        state.lowlink = state.lowlink.min(child_index);
                    }
                    Some(_) => {}
                }
            } else {
                let state = &states[node];
                let (index, lowlink) = (state.index, state.lowlink);
                if let Some((parent, _)) = dfs.last() {
                    let parent_state = states.get_mut(*parent).unwrap();
                    parent_state.lowlink = parent_state.lowlink.min(lowlink);
                }
                if index == lowlink {
                    let mut members = Vec::new();
                    while let Some(member) = stack.pop() {
                        states.get_mut(member).unwrap().on_stack = false;
                        members.push(member);
                        if member == node {
                            break;
                        }
                    }
                    if members.len() > 1 || self_loops.contains(node) {
                        for member in members {
                            sccs.insert(member.clone(), next_scc);
                        }
                        next_scc += 1;
                    }
                }
            }
        }
    }
    sccs
}
