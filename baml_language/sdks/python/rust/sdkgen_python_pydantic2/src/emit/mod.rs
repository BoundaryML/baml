pub(crate) mod class;
pub(crate) mod enum_;
pub(crate) mod function;
pub(crate) mod method;
pub(crate) mod type_alias;
pub(crate) mod typemap_file;

use std::collections::BTreeMap;

use baml_sdkgen_types::{
    ClassCrossing, ClientMode, FunctionArgumentDefault, Name, Symbol, SymbolPool, Ty, is_nullable,
};

use crate::{
    emit::{
        class::{PyClass, PyClassBody, PyClassProperty, PyView, PyViewField},
        enum_::{PyEnum, PyEnumVariant},
        function::{PyFunction, PyOverload, SyncAsync},
        method::{MethodKind, OptionalArg, PyMethodBinding, RequiredArg},
        type_alias::PyTypeAlias,
    },
    names::{BindingRole, PythonNames},
    routing::LeafPath,
};

pub(crate) enum EmittedSymbol {
    Class(PyClass),
    Enum(PyEnum),
    TypeAlias(PyTypeAlias),
    Function(PyFunction),
}

impl EmittedSymbol {
    pub(crate) fn py_name(&self) -> &str {
        match self {
            EmittedSymbol::Class(c) => &c.py_name,
            EmittedSymbol::Enum(e) => &e.py_name,
            EmittedSymbol::TypeAlias(a) => &a.py_name,
            EmittedSymbol::Function(f) => &f.py_name,
        }
    }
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
/// Each concrete callable symbol gets one binding in `client_mode`.
pub(crate) fn build_emitted(
    pool: &SymbolPool,
    projected: &SymbolPool,
    names: &PythonNames,
    client_mode: ClientMode,
) -> Vec<(LeafPath, EmittedSymbol, SortKey)> {
    // Determinism: SymbolPool is a HashMap, so iteration order is
    // nondeterministic. Sort pool entries by Name before the walk so
    // triples with identical sort keys (shouldn't happen in practice,
    // but if they do) stay in a stable order across runs.
    let mut entries: Vec<(&Name, &Symbol)> = pool.iter().collect();
    entries.sort_by_key(|e| e.0);

    let mut out: Vec<(LeafPath, EmittedSymbol, SortKey)> = Vec::new();

    for (key, symbol) in entries {
        let leaf = names.route(key);
        let bare = names.symbol(key).into_owned();

        match symbol {
            Symbol::Class(c) => {
                let sort_key = origin_key(&c.origin);
                let body = match c.crossing {
                    ClassCrossing::Opaque => PyClassBody::Opaque,
                    // A host's own value crosses as the runtime's handle type
                    // (`_BamlPyHandle`), so it has no definition of its own.
                    ClassCrossing::HostValue => continue,
                    ClassCrossing::Fields
                    | ClassCrossing::Stream
                    | ClassCrossing::FunctionSpec
                    | ClassCrossing::Media(_)
                    | ClassCrossing::Prompt => PyClassBody::Fields(
                        c.properties
                            .iter()
                            .map(|p| {
                                let wire_name = p.name.as_str().to_string();
                                PyClassProperty {
                                    name: names.field(key, &wire_name).into_owned(),
                                    wire_name,
                                    ty: p.ty.clone(),
                                    nullable: is_nullable(&p.ty, pool),
                                    docstring: p.docstring.clone(),
                                }
                            })
                            .collect(),
                    ),
                };
                let class_fqn_root = key.to_string();
                let static_methods = expand_methods(
                    &c.static_methods,
                    &class_fqn_root,
                    MethodKind::Static,
                    names,
                    client_mode,
                );
                let instance_methods = expand_methods(
                    &c.instance_methods,
                    &class_fqn_root,
                    MethodKind::Instance,
                    names,
                    client_mode,
                );
                let generic_params = c
                    .generic_params
                    .iter()
                    .map(|n| names.generic(&class_fqn_root, n.as_str()).into_owned())
                    .collect();
                let wire_generic_params = c
                    .generic_params
                    .iter()
                    .map(|n| n.as_str().to_string())
                    .collect();
                let type_var_names = c
                    .generic_params
                    .iter()
                    .map(|n| {
                        (
                            n.as_str().to_string(),
                            names.generic(&class_fqn_root, n.as_str()).into_owned(),
                        )
                    })
                    .collect();
                let views = expand_views(key, projected, names, client_mode);
                out.push((
                    leaf,
                    EmittedSymbol::Class(PyClass {
                        py_name: bare,
                        source: key.clone(),
                        generic_params,
                        wire_generic_params,
                        type_var_names,
                        docstring: c.docstring.clone(),
                        body,
                        constructible: c.constructible,
                        static_methods,
                        instance_methods,
                        views,
                    }),
                    sort_key,
                ));
            }
            Symbol::Enum(e) => {
                let sort_key = origin_key(&e.origin);
                let variants = e
                    .variants
                    .iter()
                    .map(|v| PyEnumVariant {
                        ident: names.enum_variant(key, v.name.as_str()).into_owned(),
                        value: v.value.clone(),
                        docstring: v.docstring.clone(),
                    })
                    .collect();
                out.push((
                    leaf,
                    EmittedSymbol::Enum(PyEnum {
                        py_name: bare,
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
                    EmittedSymbol::TypeAlias(PyTypeAlias {
                        py_name: bare,
                        source: key.clone(),
                        resolves_to: t.resolves_to.clone(),
                        recursive: t.recursive,
                    }),
                    sort_key,
                ));
            }
            Symbol::Function(f) => {
                let sort_key = origin_key(&f.origin);
                expand_function(&leaf, key, f, &sort_key, names, client_mode, &mut out);
            }
            Symbol::Interface(_) => {}
        }
    }

    out
}

/// Emit a Python binding for one exact BAML callable FQN in `client_mode`.
fn expand_function(
    leaf: &LeafPath,
    key: &Name,
    f: &baml_sdkgen_types::Function,
    sort_key: &SortKey,
    names: &PythonNames,
    client_mode: ClientMode,
    out: &mut Vec<(LeafPath, EmittedSymbol, SortKey)>,
) {
    let fqn_root = key.to_string();
    let func_generic_params: Vec<String> = f
        .generic_params
        .iter()
        .map(|n| names.generic(&fqn_root, n.as_str()).into_owned())
        .collect();
    let wire_generic_params: Vec<String> = f
        .generic_params
        .iter()
        .map(|n| n.as_str().to_string())
        .collect();
    let type_var_names: BTreeMap<String, String> = f
        .generic_params
        .iter()
        .map(|n| {
            (
                n.as_str().to_string(),
                names.generic(&fqn_root, n.as_str()).into_owned(),
            )
        })
        .collect();
    let func_docstring = f.docstring.clone();
    let raises_names = collect_raises_names(f.throws.as_ref(), names);
    // A function value in an overload would need its own callback
    // protocol; such a signature keeps `typing.Any` for `T.Item`.
    let instances = names.projection_instances(key);
    let names_a_function = instances.iter().any(|instance| {
        let mut found = false;
        for ty in instance
            .arg_tys
            .iter()
            .chain(std::iter::once(&instance.return_ty))
        {
            baml_sdkgen_types::visit_type(ty, &mut |node| {
                found |= matches!(node, Ty::Function { .. });
            });
        }
        found
    });
    let instances = if names_a_function { &[][..] } else { instances };
    let overloads: Vec<PyOverload> = instances
        .iter()
        .map(|instance| {
            let mut type_var_names = BTreeMap::new();
            let generic_params = instance
                .generic_params
                .iter()
                .map(|n| {
                    let py = names.generic(&fqn_root, n.as_str()).into_owned();
                    type_var_names.insert(n.as_str().to_string(), py.clone());
                    py
                })
                .collect();
            PyOverload {
                arg_tys: instance.arg_tys.clone(),
                return_ty: instance.return_ty.clone(),
                generic_params,
                type_var_names,
            }
        })
        .collect();
    let arguments: Vec<_> = f.arguments.iter().collect();
    let wire_params: Vec<String> = arguments
        .iter()
        .map(|argument| argument.name.as_str().to_string())
        .collect();
    let params: Vec<String> = wire_params
        .iter()
        .map(|param| names.param(&fqn_root, param).into_owned())
        .collect();
    let arg_tys: Vec<Ty> = arguments
        .iter()
        .map(|argument| argument.ty.clone())
        .collect();
    let arg_defaults: Vec<Option<FunctionArgumentDefault>> = arguments
        .iter()
        .map(|argument| argument.default.clone())
        .collect();
    out.push((
        leaf.clone(),
        EmittedSymbol::Function(PyFunction {
            py_name: names.callable(&fqn_root, BindingRole::Direct).into_owned(),
            baml_fqn: fqn_root,
            mode: sync_async(client_mode),
            param_names: params,
            wire_param_names: wire_params,
            arg_defaults,
            arg_tys,
            return_ty: f.return_type.clone(),
            generic_params: func_generic_params,
            wire_generic_params,
            type_var_names,
            docstring: func_docstring,
            raises_names,
            overloads,
        }),
        sort_key.clone(),
    ));
}

fn collect_raises_names(
    throws: Option<&baml_sdkgen_types::Ty>,
    names: &PythonNames,
) -> Vec<String> {
    use baml_sdkgen_types::Ty;

    fn walk(ty: &Ty, names: &PythonNames, out: &mut Vec<String>) {
        match ty {
            Ty::Class(name, _) | Ty::Enum(name) | Ty::TypeAlias(name) => {
                let n = names.symbol(name).into_owned();
                if !out.contains(&n) {
                    out.push(n);
                }
            }
            Ty::Union(members) => members.iter().for_each(|m| walk(m, names, out)),
            _ => {}
        }
    }

    let mut out = Vec::new();
    if let Some(ty) = throws {
        walk(ty, names, &mut out);
    }
    out
}

fn collect_view_fields(
    class_key: &Name,
    class_generic_params: &[baml_base::Name],
    iface_name: &Name,
    iface_args: &[Ty],
    pool: &SymbolPool,
    names: &PythonNames,
) -> Vec<PyViewField> {
    let self_ty = Ty::Class(
        class_key.clone(),
        class_generic_params
            .iter()
            .enumerate()
            .map(|(i, p)| {
                Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                    u32::try_from(i).unwrap_or(u32::MAX),
                    p.clone(),
                ))
            })
            .collect(),
    );
    // If the matching `Implementation` named the class's generic parameters
    // differently from the class declaration itself (e.g. `impl<U> Cell<U> for
    // Box<U>` on `class Box<T>`), remap `impl.generic_params[i]` ->
    // `class_generic_params[i]` so view field annotations match the view class's
    // `Generic[T]` TypeVars.
    let initial_args = match pool.get(iface_name) {
        Some(Symbol::Interface(iface)) => iface
            .implementations
            .iter()
            .find(|imp| {
                matches!(&imp.for_ty, Ty::Class(c, _) if c == class_key)
                    && imp.interface_args == iface_args
                    && imp.generic_params.len() == class_generic_params.len()
            })
            .map(|imp| {
                let impl_to_class: BTreeMap<String, Ty> = imp
                    .generic_params
                    .iter()
                    .zip(class_generic_params.iter().enumerate())
                    .map(|(from, (i, to))| {
                        (
                            from.as_str().to_string(),
                            Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                                u32::try_from(i).unwrap_or(u32::MAX),
                                to.clone(),
                            )),
                        )
                    })
                    .collect();
                iface_args
                    .iter()
                    .map(|a| crate::substitute_ty(a, &impl_to_class))
                    .collect()
            })
            .unwrap_or_else(|| iface_args.to_vec()),
        _ => iface_args.to_vec(),
    };
    let mut visited = std::collections::HashSet::new();
    let mut seen_fields = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((iface_name.clone(), initial_args));
    while let Some((cur, cur_args)) = queue.pop_front() {
        if !visited.insert(cur.clone()) {
            continue;
        }
        let Some(Symbol::Interface(iface)) = pool.get(&cur) else {
            continue;
        };
        let mut subst = BTreeMap::new();
        subst.insert(iface.self_param.as_str().to_string(), self_ty.clone());
        subst
            .entry("Self".to_string())
            .or_insert_with(|| self_ty.clone());
        for (param, arg) in iface.generic_params.iter().zip(&cur_args) {
            subst.insert(param.as_str().to_string(), arg.clone());
        }
        let iface_qn = baml_sdkgen_types::describe_name(&cur);
        for f in &iface.fields {
            let wire_name = f.name.as_str().to_string();
            if seen_fields.insert(wire_name.clone()) {
                let py_name = names.field(&cur, &wire_name).into_owned();
                out.push(PyViewField {
                    name: py_name,
                    wire_name,
                    iface_qn: iface_qn.clone(),
                    ty: crate::substitute_ty(&f.ty, &subst).projections_unknown(),
                });
            }
        }
        for req in &iface.requires {
            let req_args = req
                .args
                .iter()
                .map(|a| crate::substitute_ty(a, &subst))
                .collect();
            queue.push_back((req.name.clone(), req_args));
        }
    }
    out
}

/// The class `key` through each interface it implements (native back end
/// only: `names` carries the implementations then), one view per
/// implementation, in the order of their export keys.
fn expand_views(
    key: &Name,
    pool: &SymbolPool,
    names: &PythonNames,
    client_mode: ClientMode,
) -> Vec<PyView> {
    let class_generic_params: &[baml_base::Name] = match pool.get(key) {
        Some(Symbol::Class(c)) => &c.generic_params,
        _ => &[],
    };
    let mut groups: Vec<(String, Vec<&baml_sdkgen_types::ExportedMethod>)> = Vec::new();
    for method in names.interface_methods(key) {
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
            let root = format!("{key}.<as {text}>");
            let (instance, statics): (Vec<_>, Vec<_>) = methods.iter().partition(|m| m.is_instance);
            let functions = |list: &[&&baml_sdkgen_types::ExportedMethod]| -> Vec<_> {
                list.iter()
                    .map(|m| m.function.projections_unknown())
                    .collect()
            };
            let fields = collect_view_fields(
                key,
                class_generic_params,
                &first.interface,
                &first.interface_args,
                pool,
                names,
            );
            PyView {
                py_name: names.view_name(key, &text),
                interface: first.interface.clone(),
                interface_key: first.interface.render_dotted(false),
                args: first.interface_arg_texts(),
                interface_text: text,
                fields,
                static_methods: expand_methods(
                    &functions(&statics),
                    &root,
                    MethodKind::Static,
                    names,
                    client_mode,
                ),
                instance_methods: expand_methods(
                    &functions(&instance),
                    &root,
                    MethodKind::Instance,
                    names,
                    client_mode,
                ),
            }
        })
        .collect()
}

/// Emit bindings for source-declared methods in `client_mode`.
fn expand_methods(
    methods: &[baml_sdkgen_types::Function],
    class_fqn_root: &str,
    kind: MethodKind,
    names: &PythonNames,
    client_mode: ClientMode,
) -> Vec<PyMethodBinding> {
    let mut sorted: Vec<&baml_sdkgen_types::Function> = methods.iter().collect();
    sorted.sort_by_key(|m| (origin_key(&m.origin), m.name.as_str()));

    let mode = sync_async(client_mode);
    let mut out: Vec<PyMethodBinding> = Vec::new();
    for m in sorted {
        let m_name = m.name.as_str();
        let fqn_root = format!("{class_fqn_root}.{m_name}");
        let method_generic_params: Vec<String> = m
            .generic_params
            .iter()
            .map(|n| names.generic(&fqn_root, n.as_str()).into_owned())
            .collect();
        let wire_generic_params: Vec<String> = m
            .generic_params
            .iter()
            .map(|n| n.as_str().to_string())
            .collect();
        let type_var_names: BTreeMap<String, String> = m
            .generic_params
            .iter()
            .map(|n| {
                (
                    n.as_str().to_string(),
                    names.generic(&fqn_root, n.as_str()).into_owned(),
                )
            })
            .collect();
        let method_docstring = m.docstring.clone();
        let raises_names = collect_raises_names(m.throws.as_ref(), names);
        let arguments: Vec<_> = m.arguments.iter().collect();
        let (required_args, optional_args) = split_arguments(&arguments, &fqn_root, names);
        out.push(PyMethodBinding {
            py_name: names.callable(&fqn_root, BindingRole::Direct).into_owned(),
            baml_fqn: fqn_root,
            mode,
            required_args,
            optional_args,
            kind,
            return_ty: m.return_type.clone(),
            generic_params: method_generic_params,
            wire_generic_params,
            type_var_names,
            docstring: method_docstring,
            raises_names,
        });
    }
    out
}

fn split_arguments(
    arguments: &[&baml_sdkgen_types::FunctionArgument],
    fqn: &str,
    names: &PythonNames,
) -> (Vec<RequiredArg>, Vec<OptionalArg>) {
    let first_optional = arguments
        .iter()
        .position(|arg| arg.default.is_some())
        .unwrap_or(arguments.len());
    (
        arguments[..first_optional]
            .iter()
            .map(|arg| {
                let wire_name = arg.name.as_str().to_string();
                RequiredArg {
                    name: names.param(fqn, &wire_name).into_owned(),
                    wire_name,
                    ty: arg.ty.clone(),
                }
            })
            .collect(),
        arguments[first_optional..]
            .iter()
            .map(|arg| {
                let wire_name = arg.name.as_str().to_string();
                OptionalArg {
                    name: names.param(fqn, &wire_name).into_owned(),
                    wire_name,
                    ty: arg.ty.clone(),
                    default: arg.default.clone().expect(
                        "arguments after the first defaulted method arg must have defaults",
                    ),
                }
            })
            .collect(),
    )
}

fn origin_key(origin: &baml_sdkgen_types::Origin) -> SortKey {
    (origin.source_file_path.clone(), origin.span_start)
}
