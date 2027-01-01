pub(crate) mod class;
pub(crate) mod enum_;
pub(crate) mod function;
pub(crate) mod method;
pub(crate) mod type_alias;

use std::collections::{HashMap, HashSet};

use baml_sdkgen_types::{
    ClassCrossing, ClientMode, FunctionArgument, Name, Symbol, SymbolPool, Ty, is_nullable,
};

use crate::{
    emit::{
        class::{TsView, TsViewField, TypeScriptClass, TypeScriptClassProperty},
        enum_::{TypeScriptEnum, TypeScriptEnumVariant},
        function::{SyncAsync, TsProjection, TsProjectionBranch, TypeScriptFunction},
        method::{MethodKind, OptionalArg, RequiredArg, TypeScriptMethodBinding},
        type_alias::TypeScriptTypeAlias,
    },
    routing::{LeafPath, route},
};

pub(crate) enum EmittedSymbol {
    Class(TypeScriptClass),
    Enum(TypeScriptEnum),
    TypeAlias(TypeScriptTypeAlias),
    Function(TypeScriptFunction),
}

pub(crate) type SortKey = (String, u32);

fn sync_async(client_mode: ClientMode) -> SyncAsync {
    match client_mode {
        ClientMode::Async => SyncAsync::Async,
        ClientMode::Sync => SyncAsync::Sync,
    }
}

/// Walk every `(Name, Symbol)` in the pool and build the
/// `(LeafPath, EmittedSymbol, SortKey)` triples that drive emission.
/// Each callable gets one binding in `client_mode`; all other variants are 1:1.
///
/// `projected` is the pool as it was before `without_projections`, so a
/// signature that reads `T.Item` gets its conditional type.
pub(crate) fn build_emitted(
    pool: &SymbolPool,
    projected: Option<&SymbolPool>,
    exported: &[baml_sdkgen_types::ExportedMethod],
    client_mode: ClientMode,
) -> Vec<(LeafPath, EmittedSymbol, SortKey)> {
    let mut entries: Vec<(&Name, &Symbol)> = pool.iter().collect();
    entries.sort_by_key(|e| e.0);

    let free_names = allocate_free_callable_names(pool, &entries);
    let symbol_names = allocate_ts_symbol_names(pool);
    let mut out: Vec<(LeafPath, EmittedSymbol, SortKey)> = Vec::new();

    for (key, symbol) in entries {
        let leaf = route(key);
        let bare = key.name().as_str().to_string();

        match symbol {
            Symbol::Class(c) if c.crossing == ClassCrossing::HostValue => {}
            Symbol::Class(c) => {
                let sort_key = origin_key(&c.origin);
                let ts_name = symbol_names
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| ts_symbol_name(key, c.explicit_name.as_deref()));
                let properties: Vec<TypeScriptClassProperty> = c
                    .properties
                    .iter()
                    .map(|p| TypeScriptClassProperty {
                        name: p
                            .explicit_name
                            .clone()
                            .unwrap_or_else(|| p.name.as_str().to_string()),
                        wire_name: p.name.as_str().to_string(),
                        ty: p.ty.clone(),
                        nullable: is_nullable(&p.ty, pool),
                        docstring: p.docstring.clone(),
                    })
                    .collect();
                let class_fqn_root = key.to_string();
                let static_methods = expand_methods(
                    &c.static_methods,
                    &class_fqn_root,
                    MethodKind::Static,
                    &[],
                    client_mode,
                );
                // Instance methods are class fields, so they share the
                // property namespace.
                let property_names: Vec<String> =
                    properties.iter().map(|p| p.name.clone()).collect();
                let instance_methods = expand_methods(
                    &c.instance_methods,
                    &class_fqn_root,
                    MethodKind::Instance,
                    &property_names,
                    client_mode,
                );
                let generic_params = c
                    .generic_params
                    .iter()
                    .map(|n| n.as_str().to_string())
                    .collect();
                out.push((
                    leaf,
                    EmittedSymbol::Class(TypeScriptClass {
                        name: ts_name,
                        source: key.clone(),
                        generic_params,
                        docstring: c.docstring.clone(),
                        crossing: c.crossing,
                        constructible: c.constructible,
                        properties,
                        static_methods,
                        instance_methods,
                        views: expand_views(key, projected.unwrap_or(pool), exported, client_mode),
                    }),
                    sort_key,
                ));
            }
            Symbol::Enum(e) => {
                let sort_key = origin_key(&e.origin);
                let ts_name = symbol_names
                    .get(key)
                    .cloned()
                    .unwrap_or_else(|| ts_symbol_name(key, e.explicit_name.as_deref()));
                let variants = e
                    .variants
                    .iter()
                    .map(|v| TypeScriptEnumVariant {
                        ident: v
                            .explicit_name
                            .clone()
                            .unwrap_or_else(|| v.name.as_str().to_string()),
                        value: v.value.clone(),
                        docstring: v.docstring.clone(),
                    })
                    .collect();
                out.push((
                    leaf,
                    EmittedSymbol::Enum(TypeScriptEnum {
                        name: ts_name,
                        source: key.clone(),
                        variants,
                        docstring: e.docstring.clone(),
                    }),
                    sort_key,
                ));
            }
            Symbol::TypeAlias(t) => {
                let sort_key = origin_key(&t.origin);
                out.push((
                    leaf,
                    EmittedSymbol::TypeAlias(TypeScriptTypeAlias {
                        name: bare,
                        resolves_to: t.resolves_to.clone(),
                        recursive: t.recursive,
                    }),
                    sort_key,
                ));
            }
            Symbol::Function(f) => {
                let sort_key = origin_key(&f.origin);
                let (name, sync_name) = &free_names[&key.to_string()];
                let projection = projected
                    .and_then(|projected| ts_projection(projected, pool, key))
                    .map(std::rc::Rc::new);
                expand_function(
                    &leaf,
                    key,
                    f,
                    &sort_key,
                    (name, sync_name),
                    projection.as_ref(),
                    client_mode,
                    &mut out,
                );
            }
            Symbol::Interface(_) => {}
        }
    }

    out
}

/// Emit a `Symbol::Function` binding in `client_mode`.
#[allow(clippy::too_many_arguments)]
fn expand_function(
    leaf: &LeafPath,
    key: &Name,
    f: &baml_sdkgen_types::Function,
    sort_key: &SortKey,
    (name, sync_name): (&str, &str),
    projection: Option<&std::rc::Rc<TsProjection>>,
    client_mode: ClientMode,
    out: &mut Vec<(LeafPath, EmittedSymbol, SortKey)>,
) {
    let fqn_root = key.to_string();
    let func_generic_params: Vec<String> = f
        .generic_params
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let func_docstring = f.docstring.clone();
    let raises_names = collect_raises_names(f.throws.as_ref());
    expand_callable(
        name,
        sync_name,
        &fqn_root,
        &f.arguments,
        &f.return_type,
        sync_async(client_mode),
        |name, fqn, mode, params, arg_tys, arg_defaults, return_ty| {
            out.push((
                leaf.clone(),
                EmittedSymbol::Function(TypeScriptFunction {
                    name,
                    baml_fqn: fqn,
                    mode,
                    param_names: params,
                    arg_tys,
                    arg_defaults,
                    return_ty,
                    generic_params: func_generic_params.clone(),
                    docstring: func_docstring.clone(),
                    raises_names: raises_names.clone(),
                    projection: projection.cloned(),
                }),
                sort_key.clone(),
            ));
        },
    );
}

fn replace_all_words(text: &str, word: &str, with: &str) -> String {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
    let mut out = String::with_capacity(text.len());
    let mut start = 0;
    while let Some(found) = text[start..].find(word) {
        let at = start + found;
        let end = at + word.len();
        let before = text[..at].chars().next_back();
        let after = text[end..].chars().next();
        if !before.is_some_and(is_ident) && !after.is_some_and(is_ident) {
            out.push_str(&text[start..at]);
            out.push_str(with);
        } else {
            out.push_str(&text[start..end]);
        }
        start = end;
    }
    out.push_str(&text[start..]);
    out
}

/// The conditional type of each `T.Item` in `key`'s signature, read from
/// the pool before its projections were erased. TypeScript compares
/// classes by shape, so branches test the most specific shape first:
/// non-class implementors, then classes with more fields before fewer.
/// `None` (the signature keeps `unknown`) when two implementing classes
/// have the same field names, when distinct implementations translate to
/// indistinguishable TypeScript patterns (such as `int` and `float`, which
/// both translate to `number`), or when an implementation's type parameter
/// shares a name with the function's.
fn ts_projection(projected: &SymbolPool, pool: &SymbolPool, key: &Name) -> Option<TsProjection> {
    let Some(Symbol::Function(f)) = projected.get(key) else {
        return None;
    };
    let params = baml_sdkgen_types::projected_params(projected, f)?;
    let translate_ctx = crate::translate_ty::TranslateCtx {
        current_leaf: route(key),
        pool,
    };
    let mut branches = std::collections::BTreeMap::new();
    for (param, (table, members)) in &params {
        let mut ordered = Vec::new();
        let mut shapes: HashSet<Vec<String>> = HashSet::new();
        let mut ts_patterns: HashSet<String> = HashSet::new();
        for implementation in &table.implementations {
            if implementation
                .generic_params
                .iter()
                .any(|p| f.generic_params.contains(p))
            {
                return None;
            }
            let pattern_ty = implementation.for_ty.projections_unknown();
            let mut pattern_expr =
                crate::translate_ty::translate_ty(&pattern_ty, &translate_ctx).expr;
            for (idx, p) in implementation.generic_params.iter().enumerate() {
                pattern_expr = replace_all_words(&pattern_expr, p.as_str(), &format!("__P{idx}__"));
            }
            if !ts_patterns.insert(pattern_expr) {
                return None;
            }
            let rank = match &implementation.for_ty {
                Ty::Class(name, _) => {
                    let Some(Symbol::Class(class)) = pool.get(name) else {
                        return None;
                    };
                    let mut fields: Vec<String> = class
                        .properties
                        .iter()
                        .map(|p| p.name.as_str().to_string())
                        .collect();
                    fields.sort();
                    let count = fields.len();
                    if !shapes.insert(fields) {
                        return None;
                    }
                    (1, usize::MAX - count)
                }
                _ => (0, 0),
            };
            ordered.push((rank, implementation));
        }
        ordered.sort_by_key(|(rank, _)| *rank);
        for member in members {
            let mut list = Vec::new();
            for (_, implementation) in &ordered {
                let binding = baml_sdkgen_types::binding_of(table, implementation, member)?;
                list.push(TsProjectionBranch {
                    pattern: implementation.for_ty.projections_unknown(),
                    params: implementation
                        .generic_params
                        .iter()
                        .map(|p| p.as_str().to_string())
                        .collect(),
                    binding: binding.projections_unknown(),
                });
            }
            branches.insert(
                (param.as_str().to_string(), member.as_str().to_string()),
                list,
            );
        }
    }
    Some(TsProjection {
        arg_tys: f.arguments.iter().map(|a| a.ty.clone()).collect(),
        return_ty: f.return_type.clone(),
        branches,
    })
}

fn collect_raises_names(throws: Option<&baml_sdkgen_types::Ty>) -> Vec<String> {
    use baml_sdkgen_types::Ty;

    fn walk(ty: &Ty, out: &mut Vec<String>) {
        match ty {
            Ty::Class(name, _) | Ty::Enum(name) | Ty::TypeAlias(name) => {
                let n = name.name().as_str().to_string();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            Ty::Union(members) => members.iter().for_each(|m| walk(m, out)),
            _ => {}
        }
    }

    let mut out = Vec::new();
    if let Some(ty) = throws {
        walk(ty, &mut out);
    }
    out
}

/// Fan out source-declared methods into one
/// `TypeScriptMethodBinding` per emitted line. Methods are sorted by `(file,
/// span, name)`.
/// The class `key` through each interface it implements, one view per
/// implementation, in the order of their export keys. Static methods of an
/// implementation are left out of the view (an instance's view has no use
/// for them).
fn collect_ts_view_fields(
    iface_name: &Name,
    interface_args: &[Ty],
    projected: &SymbolPool,
) -> Vec<TsViewField> {
    let mut visited = HashSet::new();
    let mut seen_fields = HashSet::new();
    let mut out = Vec::new();
    let mut queue: std::collections::VecDeque<(Name, HashMap<String, Ty>)> =
        std::collections::VecDeque::new();
    let mut initial_subst = HashMap::new();
    if let Some(Symbol::Interface(root_iface)) = projected.get(iface_name) {
        for (param, arg) in root_iface.generic_params.iter().zip(interface_args.iter()) {
            initial_subst.insert(param.as_str().to_string(), arg.clone());
        }
    }
    queue.push_back((iface_name.clone(), initial_subst));
    while let Some((cur, cur_subst)) = queue.pop_front() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        let Some(Symbol::Interface(iface)) = projected.get(&cur) else {
            continue;
        };
        let iface_qn = baml_sdkgen_types::describe_name(&cur);
        for f in &iface.fields {
            let name = f.name.as_str().to_string();
            if seen_fields.insert(name.clone()) {
                out.push(TsViewField {
                    name,
                    iface_qn: iface_qn.clone(),
                    ty: crate::substitute_ty(&f.ty, &cur_subst).projections_unknown(),
                });
            }
        }
        for req in &iface.requires {
            let mut next_subst = HashMap::new();
            if let Some(Symbol::Interface(req_iface)) = projected.get(&req.name) {
                for (param, arg) in req_iface.generic_params.iter().zip(req.args.iter()) {
                    next_subst.insert(
                        param.as_str().to_string(),
                        crate::substitute_ty(arg, &cur_subst),
                    );
                }
            }
            queue.push_back((req.name.clone(), next_subst));
        }
    }
    out
}

fn remap_impl_args_to_class_params(
    class_name: &Name,
    iface_name: &Name,
    interface_args: &[Ty],
    projected: &SymbolPool,
) -> Vec<Ty> {
    let Some(Symbol::Class(class_sym)) = projected.get(class_name) else {
        return interface_args.to_vec();
    };
    if class_sym.generic_params.is_empty() {
        return interface_args.to_vec();
    }
    let Some(Symbol::Interface(iface_sym)) = projected.get(iface_name) else {
        return interface_args.to_vec();
    };
    let mut param_map = HashMap::new();
    for imp in &iface_sym.implementations {
        if imp.interface_args != interface_args {
            continue;
        }
        let Ty::Class(for_cls, for_args) = &imp.for_ty else {
            continue;
        };
        if for_cls != class_name || for_args.len() != class_sym.generic_params.len() {
            continue;
        }
        for (i, (for_arg, cls_param)) in for_args
            .iter()
            .zip(class_sym.generic_params.iter())
            .enumerate()
        {
            if let Ty::TypeVar(v) = for_arg
                && v.name() != cls_param
            {
                param_map.insert(
                    v.name().as_str().to_string(),
                    Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                        u32::try_from(i).expect("class generic index fits in u32"),
                        cls_param.clone(),
                    )),
                );
            }
        }
        break;
    }
    if param_map.is_empty() {
        interface_args.to_vec()
    } else {
        interface_args
            .iter()
            .map(|a| crate::substitute_ty(a, &param_map))
            .collect()
    }
}

fn expand_views(
    key: &Name,
    projected: &SymbolPool,
    exported: &[baml_sdkgen_types::ExportedMethod],
    client_mode: ClientMode,
) -> Vec<TsView> {
    let mut groups: Vec<(String, Vec<&baml_sdkgen_types::ExportedMethod>)> = Vec::new();
    for method in exported.iter().filter(|m| &m.class == key && m.is_instance) {
        let text = method.interface_text();
        match groups.iter_mut().find(|(t, _)| *t == text) {
            Some((_, list)) => list.push(method),
            None => groups.push((text, vec![method])),
        }
    }
    groups
        .into_iter()
        .map(|(text, methods)| {
            let first = methods[0];
            let functions: Vec<_> = methods
                .iter()
                .map(|m| m.function.projections_unknown())
                .collect();
            let view_iface_args = remap_impl_args_to_class_params(
                key,
                &first.interface,
                &first.interface_args,
                projected,
            );
            TsView {
                interface: first.interface.clone(),
                interface_key: first.interface.render_dotted(false),
                args: first.interface_arg_texts(),
                fields: collect_ts_view_fields(&first.interface, &view_iface_args, projected),
                instance_methods: expand_methods(
                    &functions,
                    &format!("{key}.<as {text}>"),
                    MethodKind::Instance,
                    &[],
                    client_mode,
                ),
                interface_text: text,
            }
        })
        .collect()
}

fn expand_methods(
    methods: &[baml_sdkgen_types::Function],
    class_fqn_root: &str,
    kind: MethodKind,
    reserved: &[String],
    client_mode: ClientMode,
) -> Vec<TypeScriptMethodBinding> {
    let mut sorted: Vec<&baml_sdkgen_types::Function> = methods.iter().collect();
    sorted.sort_by_key(|m| (origin_key(&m.origin), m.name.as_str()));
    let names = allocate_callable_pairs(
        methods
            .iter()
            .map(|m| m.explicit_name.as_deref().unwrap_or(m.name.as_str())),
        reserved.iter().cloned(),
    );
    let mode = sync_async(client_mode);

    let mut out: Vec<TypeScriptMethodBinding> = Vec::new();
    for m in sorted {
        let m_name = m.name.as_str();
        let display_name = m.explicit_name.as_deref().unwrap_or(m_name);
        let (name, _) = &names[display_name];
        let fqn_root = format!("{class_fqn_root}.{m_name}");
        let method_generic_params: Vec<String> = m
            .generic_params
            .iter()
            .map(|n| n.as_str().to_string())
            .collect();
        let method_docstring = m.docstring.clone();
        let raises_names = collect_raises_names(m.throws.as_ref());
        let (required_args, optional_args) = split_arguments(&m.arguments);
        out.push(TypeScriptMethodBinding {
            name: name.clone(),
            baml_fqn: fqn_root,
            mode,
            kind,
            required_args,
            optional_args,
            return_ty: m.return_type.clone(),
            generic_params: method_generic_params,
            docstring: method_docstring,
            raises_names,
        });
    }
    out
}

fn split_arguments(arguments: &[FunctionArgument]) -> (Vec<RequiredArg>, Vec<OptionalArg>) {
    let first_optional = arguments
        .iter()
        .position(|arg| arg.default.is_some())
        .unwrap_or(arguments.len());
    (
        arguments[..first_optional]
            .iter()
            .map(|arg| RequiredArg {
                name: arg.name.as_str().to_string(),
                ty: arg.ty.clone(),
            })
            .collect(),
        arguments[first_optional..]
            .iter()
            .map(|arg| OptionalArg {
                name: arg.name.as_str().to_string(),
                ty: arg.ty.clone(),
                default: arg
                    .default
                    .clone()
                    .expect("arguments after the first defaulted method arg must have defaults"),
            })
            .collect(),
    )
}

const LEAF_HELPER_NAMES: &[&str] = &[
    "defineFunction",
    "defineInstanceFunction",
    "BamlType",
    "BamlTypeToken",
    "BamlOptions",
    "BamlError",
    "BamlPanic",
    "UNSET",
    "_BamlRef",
    "_BamlReference",
    "_BamlHandle",
    "_BamlInterface",
    "_BamlFuture",
    "_BamlMedia",
    "_BamlValue",
    "_currentTraceContext",
    "_currentTraceContextAsync",
    "_inlinedbaml",
    "_TYPE_MAP",
    "$c",
    "$rt",
    "initNative",
    "initializeRuntimeFromBlob",
    "setTypeMap",
];

/// Resolve a top-level TypeScript symbol name (class, enum, or function)
/// before leaf-level collision resolution.
pub(crate) fn ts_symbol_name(name: &Name, explicit: Option<&str>) -> String {
    match explicit {
        Some(s) => {
            if crate::leaf::is_js_reserved(s) || LEAF_HELPER_NAMES.contains(&s) {
                format!("{s}_")
            } else {
                s.to_string()
            }
        }
        None => name.name().as_str().to_string(),
    }
}

/// Allocate distinct top-level TypeScript symbol names per leaf so explicit
/// `@baml.bridge.Export(name = ...)` values that escape reserved names (e.g.
/// `UNSET` -> `UNSET_`) never collide with sibling declarations (e.g. `UNSET_`).
pub(crate) fn allocate_ts_symbol_names(pool: &SymbolPool) -> HashMap<Name, String> {
    let mut by_leaf: HashMap<LeafPath, Vec<(&Name, &Symbol)>> = HashMap::new();
    for (key, sym) in pool {
        by_leaf.entry(route(key)).or_default().push((key, sym));
    }
    let mut out = HashMap::new();
    for mut syms in by_leaf.into_values() {
        syms.sort_by_key(|(k, _)| *k);
        allocate_leaf_ts_symbol_names(&syms, &mut out);
    }
    out
}

pub(crate) fn ts_allocated_symbol_name(name: &Name, pool: &SymbolPool) -> String {
    let target_leaf = route(name);
    let mut syms: Vec<(&Name, &Symbol)> = pool
        .iter()
        .filter(|(k, _)| route(k) == target_leaf)
        .collect();
    syms.sort_by_key(|(k, _)| *k);
    let mut out = HashMap::new();
    allocate_leaf_ts_symbol_names(&syms, &mut out);
    out.remove(name)
        .unwrap_or_else(|| name.name().as_str().to_string())
}

fn allocate_leaf_ts_symbol_names(syms: &[(&Name, &Symbol)], out: &mut HashMap<Name, String>) {
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut escaped_pending: Vec<(&Name, String)> = Vec::new();
    for &(key, sym) in syms {
        let explicit = match sym {
            Symbol::Class(c) => c.explicit_name.as_deref(),
            Symbol::Enum(e) => e.explicit_name.as_deref(),
            Symbol::Function(f) => f.explicit_name.as_deref(),
            Symbol::TypeAlias(_) => None,
            Symbol::Interface(_) => continue,
        };
        let is_escaped = explicit
            .is_some_and(|s| crate::leaf::is_js_reserved(s) || LEAF_HELPER_NAMES.contains(&s));
        let candidate = ts_symbol_name(key, explicit);
        if is_escaped {
            escaped_pending.push((key, candidate));
        } else {
            used.insert(candidate.clone());
            out.insert(key.clone(), candidate);
        }
    }
    for (key, mut candidate) in escaped_pending {
        while used.contains(&candidate)
            || crate::leaf::is_js_reserved(&candidate)
            || LEAF_HELPER_NAMES.contains(&candidate.as_str())
        {
            candidate.push('_');
        }
        used.insert(candidate.clone());
        out.insert(key.clone(), candidate);
    }
}

fn allocate_free_callable_names(
    pool: &SymbolPool,
    entries: &[(&Name, &Symbol)],
) -> HashMap<String, (String, String)> {
    let symbol_names = allocate_ts_symbol_names(pool);
    let mut functions: HashMap<LeafPath, Vec<(&Name, String)>> = HashMap::new();
    let mut exports: HashMap<LeafPath, Vec<String>> = HashMap::new();
    for (key, symbol) in entries {
        let leaf = route(key);
        let display = symbol_names
            .get(*key)
            .cloned()
            .unwrap_or_else(|| key.name().as_str().to_string());
        match symbol {
            Symbol::Function(_) => {
                functions.entry(leaf).or_default().push((key, display));
            }
            _ => {
                exports.entry(leaf).or_default().push(display);
            }
        }
    }
    let mut kids: HashMap<Vec<String>, Vec<String>> = HashMap::new();
    for (key, _) in entries {
        let segments = route(key).segments;
        for depth in 0..segments.len() {
            kids.entry(segments[..depth].to_vec())
                .or_default()
                .push(format!("__ns_{}", segments[depth]));
        }
    }
    let mut out = HashMap::new();
    for (leaf, keys) in functions {
        let reserved = exports
            .remove(&leaf)
            .unwrap_or_default()
            .into_iter()
            .chain(kids.remove(&leaf.segments).unwrap_or_default())
            .chain(LEAF_HELPER_NAMES.iter().map(|name| (*name).to_string()));
        let pairs =
            allocate_callable_pairs(keys.iter().map(|(_, display)| display.as_str()), reserved);
        for (key, display) in keys {
            out.insert(key.to_string(), pairs[display.as_str()].clone());
        }
    }
    out
}

/// Allocate one scope's callables in a single pass, keyed by BAML name:
/// `(async name, blocking name)`. Authored names keep their spelling;
/// each `_sync` twin takes trailing underscores when it would collide with an
/// authored name, another twin, or a `reserved` name. Without this, sibling `foo` and `foo_sync` would both export `foo_sync`.
pub(crate) fn allocate_callable_pairs<'a>(
    raw_names: impl IntoIterator<Item = &'a str>,
    _reserved: impl IntoIterator<Item = String>,
) -> HashMap<String, (String, String)> {
    let mut raw_names: Vec<&str> = raw_names.into_iter().collect();
    raw_names.sort_unstable();
    raw_names.dedup();
    raw_names
        .into_iter()
        .map(|raw| (raw.to_string(), (raw.to_string(), raw.to_string())))
        .collect()
}

/// Emit the binding for a free function in `mode`.
#[allow(clippy::type_complexity)]
fn expand_callable<F>(
    name: &str,
    _sync_name: &str,
    fqn_root: &str,
    arguments: &[baml_sdkgen_types::FunctionArgument],
    return_type: &Ty,
    mode: SyncAsync,
    mut emit: F,
) where
    F: FnMut(
        String,
        String,
        SyncAsync,
        Vec<String>,
        Vec<Ty>,
        Vec<Option<baml_sdkgen_types::FunctionArgumentDefault>>,
        Ty,
    ),
{
    let params: Vec<String> = arguments
        .iter()
        .map(|a| a.name.as_str().to_string())
        .collect();
    let arg_types: Vec<Ty> = arguments.iter().map(|a| a.ty.clone()).collect();
    let arg_defaults: Vec<Option<baml_sdkgen_types::FunctionArgumentDefault>> =
        arguments.iter().map(|a| a.default.clone()).collect();
    emit(
        name.to_string(),
        fqn_root.to_string(),
        mode,
        params,
        arg_types,
        arg_defaults,
        return_type.clone(),
    );
}

fn origin_key(origin: &baml_sdkgen_types::Origin) -> SortKey {
    (origin.source_file_path.clone(), origin.span_start)
}
