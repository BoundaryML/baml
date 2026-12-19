pub(crate) mod class;
pub(crate) mod enum_;
pub(crate) mod function;
pub(crate) mod method;
pub(crate) mod type_alias;
pub(crate) mod typemap_file;

use std::collections::{HashMap, HashSet};

use baml_sdkgen_types::{
    ClassCrossing, FunctionArgument, Name, Symbol, SymbolPool, Ty, allocate_one, is_nullable,
};

use crate::{
    emit::{
        class::{TypeScriptClass, TypeScriptClassProperty},
        enum_::{TypeScriptEnum, TypeScriptEnumVariant},
        function::{SyncAsync, TypeScriptFunction},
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

pub(crate) fn build_emitted(pool: &SymbolPool) -> Vec<(LeafPath, EmittedSymbol, SortKey)> {
    let mut entries: Vec<(&Name, &Symbol)> = pool.iter().collect();
    entries.sort_by_key(|e| e.0);

    let free_names = allocate_free_callable_names(&entries);
    let mut out: Vec<(LeafPath, EmittedSymbol, SortKey)> = Vec::new();

    for (key, symbol) in entries {
        let leaf = route(key);
        let bare = key.name().as_str().to_string();

        match symbol {
            Symbol::Class(c) if c.crossing == ClassCrossing::HostValue => {}
            Symbol::Class(c) => {
                let sort_key = origin_key(&c.origin);
                let properties = c
                    .properties
                    .iter()
                    .map(|p| TypeScriptClassProperty {
                        name: p.name.as_str().to_string(),
                        ty: p.ty.clone(),
                        nullable: is_nullable(&p.ty, pool),
                        docstring: p.docstring.clone(),
                    })
                    .collect();
                let class_fqn_root = key.to_string();
                let static_methods =
                    expand_methods(&c.static_methods, &class_fqn_root, MethodKind::Static, &[]);
                let property_names: Vec<String> = c
                    .properties
                    .iter()
                    .map(|p| p.name.as_str().to_string())
                    .collect();
                let instance_methods = expand_methods(
                    &c.instance_methods,
                    &class_fqn_root,
                    MethodKind::Instance,
                    &property_names,
                );
                let generic_params = c
                    .generic_params
                    .iter()
                    .map(|n| n.as_str().to_string())
                    .collect();
                out.push((
                    leaf,
                    EmittedSymbol::Class(TypeScriptClass {
                        name: bare,
                        source: key.clone(),
                        generic_params,
                        docstring: c.docstring.clone(),
                        crossing: c.crossing,
                        properties,
                        static_methods,
                        instance_methods,
                    }),
                    sort_key,
                ));
            }
            Symbol::Enum(e) => {
                let sort_key = origin_key(&e.origin);
                let variants = e
                    .variants
                    .iter()
                    .map(|v| TypeScriptEnumVariant {
                        ident: v.name.as_str().to_string(),
                        value: v.value.clone(),
                        docstring: v.docstring.clone(),
                    })
                    .collect();
                out.push((
                    leaf,
                    EmittedSymbol::Enum(TypeScriptEnum {
                        name: bare,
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
                        source: key.clone(),
                        resolves_to: t.resolves_to.clone(),
                        recursive: t.recursive,
                    }),
                    sort_key,
                ));
            }
            Symbol::Function(f) => {
                let sort_key = origin_key(&f.origin);
                let (name, sync_name) = &free_names[&key.to_string()];
                expand_function(&leaf, key, f, &sort_key, name, sync_name, &mut out);
            }
        }
    }

    out
}

fn expand_function(
    leaf: &LeafPath,
    key: &Name,
    f: &baml_sdkgen_types::Function,
    sort_key: &SortKey,
    name: &str,
    sync_name: &str,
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
                }),
                sort_key.clone(),
            ));
        },
    );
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

fn expand_methods(
    methods: &[baml_sdkgen_types::Function],
    class_fqn_root: &str,
    kind: MethodKind,
    reserved: &[String],
) -> Vec<TypeScriptMethodBinding> {
    let mut sorted: Vec<&baml_sdkgen_types::Function> = methods.iter().collect();
    sorted.sort_by_key(|m| (origin_key(&m.origin), m.name.as_str()));
    let names = allocate_callable_pairs(
        methods.iter().map(|m| m.name.as_str()),
        reserved.iter().cloned(),
    );

    let mut out: Vec<TypeScriptMethodBinding> = Vec::new();
    for m in sorted {
        let m_name = m.name.as_str();
        let (name, sync_name) = &names[m_name];
        let fqn_root = format!("{class_fqn_root}.{m_name}");
        let method_generic_params: Vec<String> = m
            .generic_params
            .iter()
            .map(|n| n.as_str().to_string())
            .collect();
        let method_docstring = m.docstring.clone();
        let raises_names = collect_raises_names(m.throws.as_ref());
        let (required_args, optional_args) = split_arguments(&m.arguments);
        for (name, mode) in [
            (name.clone(), SyncAsync::Async),
            (sync_name.clone(), SyncAsync::Sync),
        ] {
            out.push(TypeScriptMethodBinding {
                name,
                baml_fqn: fqn_root.clone(),
                mode,
                kind,
                required_args: required_args.clone(),
                optional_args: optional_args.clone(),
                return_ty: m.return_type.clone(),
                generic_params: method_generic_params.clone(),
                docstring: method_docstring.clone(),
                raises_names: raises_names.clone(),
            });
        }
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
    "_BamlReference",
    "_currentTraceContext",
    "_currentTraceContextAsync",
    "_inlinedbaml",
    "_TYPE_MAP",
    "initializeRuntimeFromBlob",
    "setTypeMap",
];

fn allocate_free_callable_names(entries: &[(&Name, &Symbol)]) -> HashMap<String, (String, String)> {
    let mut functions: HashMap<LeafPath, Vec<&Name>> = HashMap::new();
    let mut exports: HashMap<LeafPath, Vec<String>> = HashMap::new();
    for (key, symbol) in entries {
        let leaf = route(key);
        if matches!(symbol, Symbol::Function(_)) {
            functions.entry(leaf).or_default().push(key);
        } else {
            exports
                .entry(leaf)
                .or_default()
                .push(key.name().as_str().to_string());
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
        let pairs = allocate_callable_pairs(keys.iter().map(|key| key.name().as_str()), reserved);
        for key in keys {
            out.insert(key.to_string(), pairs[key.name().as_str()].clone());
        }
    }
    out
}

pub(crate) fn allocate_callable_pairs<'a>(
    raw_names: impl IntoIterator<Item = &'a str>,
    reserved: impl IntoIterator<Item = String>,
) -> HashMap<String, (String, String)> {
    let mut raw_names: Vec<&str> = raw_names.into_iter().collect();
    raw_names.sort_by_key(|raw| (raw.contains('@'), *raw));
    raw_names.dedup();
    let mut used: HashSet<String> = reserved.into_iter().collect();
    for raw in raw_names.iter().filter(|raw| !raw.contains('@')) {
        used.insert(bare_callable_name(raw));
    }
    let plain: Vec<(&str, String)> = raw_names
        .iter()
        .map(|raw| {
            let bare = bare_callable_name(raw);
            let name = if raw.contains('@') {
                allocate_one(&bare, &mut used)
            } else {
                bare
            };
            (*raw, name)
        })
        .collect();
    plain
        .into_iter()
        .map(|(raw, name)| {
            let sync = allocate_one(&format!("{name}_sync"), &mut used);
            (raw.to_string(), (name, sync))
        })
        .collect()
}

fn bare_callable_name(name: &str) -> String {
    if let Some(base) = name.strip_suffix("@stream") {
        format!("{base}$stream")
    } else {
        name.replace('@', "_")
    }
}

#[allow(clippy::type_complexity)]
fn expand_callable<F>(
    name: &str,
    sync_name: &str,
    fqn_root: &str,
    arguments: &[baml_sdkgen_types::FunctionArgument],
    return_type: &Ty,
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
        SyncAsync::Async,
        params.clone(),
        arg_types.clone(),
        arg_defaults.clone(),
        return_type.clone(),
    );
    emit(
        sync_name.to_string(),
        fqn_root.to_string(),
        SyncAsync::Sync,
        params,
        arg_types,
        arg_defaults,
        return_type.clone(),
    );
}

fn origin_key(origin: &baml_sdkgen_types::Origin) -> SortKey {
    (origin.source_file_path.clone(), origin.span_start)
}

#[cfg(test)]
mod tests {
    use super::bare_callable_name;

    #[test]
    fn bare_callable_name_maps_companion_suffixes() {
        assert_eq!(bare_callable_name("foo"), "foo");
        assert_eq!(bare_callable_name("foo@stream"), "foo$stream");
        assert_eq!(bare_callable_name("foo@spec"), "foo_spec");
    }
}
