mod diagnostics;
mod emit;
mod translate_ty;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    path::PathBuf,
};

use baml_sdkgen_types::{
    Class, ClassCrossing, ClassProperty, Name, ParamTy, Symbol, SymbolPool, Ty, TypeAlias,
};
pub use baml_sdkgen_types::{NamingConvention, OutputType};
use emit::{
    FnKind, RenderedField, indent_lines, render_callable, render_class, render_enum,
    render_opaque_class, render_type_alias, sort_key,
};
use translate_ty::{TranslateCtx, holds_native_tuple, normalize_union, slot_expr, translate_ty};

pub fn to_source_code_with_bytecode(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    _naming_convention: NamingConvention,
) -> HashMap<PathBuf, String> {
    to_source_code_with_optional_metadata(pool, baml_bytecode, None)
}

pub fn to_source_code_with_bytecode_and_metadata(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    embedded_baml_toml: &str,
    _naming_convention: NamingConvention,
) -> HashMap<PathBuf, String> {
    to_source_code_with_optional_metadata(pool, baml_bytecode, Some(embedded_baml_toml))
}

fn to_source_code_with_optional_metadata(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    embedded_baml_toml: Option<&str>,
) -> HashMap<PathBuf, String> {
    let mut out: HashMap<PathBuf, String> = HashMap::new();

    out.insert(
        PathBuf::from("_InlinedBaml.swift"),
        render_inlined_baml(baml_bytecode, embedded_baml_toml),
    );

    out.insert(
        PathBuf::from("_Invocation.swift"),
        include_str!("invocation_facade.swift").to_string(),
    );
    let ctx = build_translate_ctx(pool);
    let boxed_fields = compute_boxed_fields(pool, &ctx);

    let mut sorted_pool: Vec<(&Name, &Symbol)> = pool.iter().collect();
    sorted_pool.sort_by_key(|(key, _)| *key);

    let mut skips: Vec<diagnostics::Skip> = Vec::new();
    let free_callable_names = allocate_free_callable_names(pool);

    let mut namespaces: BTreeMap<Vec<String>, BTreeMap<String, String>> = BTreeMap::new();
    for (key, symbol) in sorted_pool {
        let fqn = key.to_string();
        if let Symbol::Class(class) = symbol
            && runtime_owned(class.crossing)
        {
            continue;
        }
        let ns = translate_ty::namespace_for(key);
        let rendered = match symbol {
            Symbol::Function(function) => {
                let (binding_name, sync_name) = &free_callable_names[&fqn];
                let rendered = render_callable(
                    &key.to_string(),
                    binding_name,
                    sync_name,
                    function,
                    FnKind::Free,
                    &ctx,
                );
                if rendered.is_none() {
                    skips.push(diagnostics::Skip {
                        fqn: fqn.clone(),
                        kind: "function",
                        reason: diagnostics::callable_skip_reason(function, &ctx),
                        is_user: key.package().as_str() == "user",
                    });
                }
                rendered
            }
            Symbol::Class(class) => {
                if !ctx.supported_classes.contains(&fqn) {
                    skips.push(diagnostics::Skip {
                        fqn,
                        kind: "class",
                        reason: diagnostics::class_skip_reason(class, &ctx),
                        is_user: key.package().as_str() == "user",
                    });
                    None
                } else {
                    match render_supported_class(class, key, &ctx, &boxed_fields, &mut skips) {
                        Ok(rendered) => Some(rendered),
                        Err(reason) => {
                            skips.push(diagnostics::Skip {
                                fqn,
                                kind: "class",
                                reason,
                                is_user: key.package().as_str() == "user",
                            });
                            None
                        }
                    }
                }
            }
            Symbol::Enum(enum_) => Some(render_enum(enum_, key)),
            Symbol::TypeAlias(alias) => {
                if ctx.supported_aliases.contains(&fqn) {
                    render_alias(alias, key, &ctx)
                } else {
                    skips.push(diagnostics::Skip {
                        fqn,
                        kind: "type alias",
                        reason: diagnostics::alias_skip_reason(alias, &ctx),
                        is_user: key.package().as_str() == "user",
                    });
                    None
                }
            }
        };
        let Some(rendered) = rendered else { continue };
        let bare = key.name().as_str().to_string();
        namespaces
            .entry(ns)
            .or_default()
            .insert(sort_key(symbol, &bare), rendered);
    }

    let paths: Vec<Vec<String>> = namespaces.keys().cloned().collect();
    for path in paths {
        for depth in 1..path.len() {
            namespaces.entry(path[..depth].to_vec()).or_default();
        }
    }

    let all_paths: Vec<Vec<String>> = namespaces.keys().cloned().collect();
    for path in &all_paths {
        if path.is_empty() {
            continue;
        }
        let (parent, seg) = (path[..path.len() - 1].to_vec(), &path[path.len() - 1]);
        if let Some(decls) = namespaces.get_mut(&parent) {
            if decls.remove(&format!("3:{seg}")).is_some() {
                skips.push(diagnostics::Skip {
                    fqn: path.join("."),
                    kind: "function",
                    is_user: !matches!(path[0].as_str(), "baml" | "vendor"),
                    reason: format!(
                        "name collides with the `{}` child namespace — in Swift \
                         both occupy one scope, and the namespace wins",
                        path.join(".")
                    ),
                });
            }
        }
    }

    skips.sort_by(|a, b| a.fqn.cmp(&b.fqn));
    out.insert(
        PathBuf::from("_BamlSkipped.swift"),
        diagnostics::render_manifest(&skips),
    );

    let root_decls = namespaces.remove(&Vec::new()).unwrap_or_default();
    out.insert(PathBuf::from("BamlRoot.swift"), render_root(&root_decls));

    let mut by_top: BTreeMap<String, BTreeMap<Vec<String>, BTreeMap<String, String>>> =
        BTreeMap::new();
    for (ns, decls) in namespaces {
        by_top.entry(ns[0].clone()).or_default().insert(ns, decls);
    }
    for (top, ns_map) in by_top {
        out.insert(
            PathBuf::from(format!("{top}.swift")),
            render_namespace_file(&top, &ns_map),
        );
    }

    out
}

fn build_translate_ctx(pool: &SymbolPool) -> TranslateCtx {
    let mut supported_classes: BTreeSet<String> = BTreeSet::new();
    let mut supported_aliases: BTreeSet<String> = BTreeSet::new();
    let mut supported_enums: BTreeSet<String> = BTreeSet::new();

    for (key, symbol) in pool {
        match symbol {
            Symbol::Class(_) => {
                supported_classes.insert(key.to_string());
            }
            Symbol::Enum(_) => {
                supported_enums.insert(key.to_string());
            }
            Symbol::TypeAlias(alias)
                if !alias.recursive || recursive_union_alias_arms(alias).is_some() =>
            {
                supported_aliases.insert(key.to_string());
            }
            _ => {}
        }
    }

    let mut crossings = BTreeMap::new();
    let mut class_names = BTreeMap::new();
    for (key, symbol) in pool {
        if let Symbol::Class(class) = symbol {
            crossings.insert(key.to_string(), class.crossing);
            class_names.insert(key.to_string(), key.clone());
        }
    }

    loop {
        let ctx = TranslateCtx {
            supported_classes: supported_classes.clone(),
            supported_enums: supported_enums.clone(),
            supported_aliases: supported_aliases.clone(),
            nullable_aliases: nullable_aliases_for(pool, &supported_aliases),
            alias_bodies: alias_bodies_for(pool, &supported_aliases),
            crossings: crossings.clone(),
            class_names: class_names.clone(),
        };
        let mut changed = false;
        for (key, symbol) in pool {
            let fqn = key.to_string();
            match symbol {
                Symbol::Class(class) => {
                    if supported_classes.contains(&fqn)
                        && stored_fields(class)
                            .iter()
                            .any(|p| translate_ty(&p.ty, &ctx).is_none())
                    {
                        supported_classes.remove(&fqn);
                        changed = true;
                    }
                }
                Symbol::TypeAlias(alias)
                    if supported_aliases.contains(&fqn) && !alias_definition_ok(alias, &ctx) =>
                {
                    supported_aliases.remove(&fqn);
                    changed = true;
                }
                _ => {}
            }
        }
        if !changed {
            let nullable_aliases = nullable_aliases_for(pool, &supported_aliases);
            let alias_bodies = alias_bodies_for(pool, &supported_aliases);
            return TranslateCtx {
                supported_classes,
                supported_enums,
                supported_aliases,
                nullable_aliases,
                alias_bodies,
                crossings,
                class_names,
            };
        }
    }
}

fn direct_class_targets(ty: &Ty, pool: &SymbolPool, out: &mut Vec<String>) {
    match ty {
        Ty::Class(name, _) => out.push(name.to_string()),
        Ty::Union(members) => {
            let (non_null, _) = normalize_union(members);
            if non_null.len() == 1 {
                direct_class_targets(&non_null[0], pool, out);
            }
        }
        Ty::Tuple(items) => {
            for item in items {
                direct_class_targets(item, pool, out);
            }
        }
        Ty::TypeAlias(name) => {
            if let Some(Symbol::TypeAlias(alias)) = pool.get(name) {
                if !alias.recursive {
                    direct_class_targets(&alias.resolves_to, pool, out);
                }
            }
        }
        _ => {}
    }
}

fn compute_boxed_fields(pool: &SymbolPool, ctx: &TranslateCtx) -> BTreeSet<(String, String)> {
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut field_targets: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (key, symbol) in pool {
        let Symbol::Class(class) = symbol else {
            continue;
        };
        let fqn = key.to_string();
        if !ctx.supported_classes.contains(&fqn) {
            continue;
        }
        for prop in stored_fields(class) {
            let mut targets = Vec::new();
            direct_class_targets(&prop.ty, pool, &mut targets);
            targets.retain(|t| ctx.supported_classes.contains(t));
            if !targets.is_empty() {
                edges
                    .entry(fqn.clone())
                    .or_default()
                    .extend(targets.iter().cloned());
                field_targets.insert((fqn.clone(), prop.name.as_str().to_string()), targets);
            }
        }
    }

    let reaches = |from: &str, to: &str| -> bool {
        let mut stack = vec![from.to_string()];
        let mut seen: BTreeSet<String> = BTreeSet::new();
        while let Some(node) = stack.pop() {
            if node == to {
                return true;
            }
            if !seen.insert(node.clone()) {
                continue;
            }
            if let Some(next) = edges.get(&node) {
                stack.extend(next.iter().cloned());
            }
        }
        false
    };

    let mut boxed = BTreeSet::new();
    for ((class_fqn, field), targets) in &field_targets {
        if targets.iter().any(|t| reaches(t, class_fqn)) {
            boxed.insert((class_fqn.clone(), field.clone()));
        }
    }
    boxed
}

fn runtime_owned(crossing: ClassCrossing) -> bool {
    match crossing {
        ClassCrossing::Stream
        | ClassCrossing::FunctionSpec
        | ClassCrossing::Prompt
        | ClassCrossing::HostValue => true,
        ClassCrossing::Fields | ClassCrossing::Opaque | ClassCrossing::Media(_) => false,
    }
}

fn type_vars_in(ty: &Ty, out: &mut Vec<String>) {
    if let Ty::TypeVar(param) = ty {
        out.push(param.as_str().to_string());
    }
    baml_sdkgen_types::any_type_child(ty, |child| {
        type_vars_in(child, out);
        false
    });
}

fn render_supported_class(
    class: &Class,
    key: &Name,
    ctx: &TranslateCtx,
    boxed_fields: &BTreeSet<(String, String)>,
    skips: &mut Vec<diagnostics::Skip>,
) -> Result<String, String> {
    let fqn = key.to_string();
    for prop in stored_fields(class) {
        let mut vars = Vec::new();
        type_vars_in(&prop.ty, &mut vars);
        if let Some(unbound) = vars.iter().find(|var| {
            !class
                .generic_params
                .iter()
                .any(|p| p.as_str() == var.as_str())
        }) {
            return Err(format!(
                "field `{}` names `{unbound}`, which the class does not bind",
                prop.name.as_str()
            ));
        }
    }
    let class_argument = |param: &ParamTy| {
        class
            .generic_params
            .iter()
            .position(|p| p.as_str() == param.as_str())
            .map(emit::class_argument_local)
            .unwrap_or_else(|| unreachable!("every field's type variable is the class's own"))
    };
    let mut fields = Vec::new();
    for prop in stored_fields(class) {
        let unrepresentable = || {
            format!(
                "field `{}`: type `{}` is not representable in Swift",
                prop.name.as_str(),
                prop.ty
            )
        };
        fields.push(RenderedField {
            name: escape_ident(prop.name.as_str()),
            ty: translate_ty(&prop.ty, ctx).ok_or_else(unrepresentable)?,
            boxed: boxed_fields.contains(&(fqn.clone(), prop.name.as_str().to_string())),
            doc: prop.docstring.clone(),
            is_handle: translate_ty::is_handle(&prop.ty, ctx),
            slot: slot_expr(&prop.ty, ctx, &class_argument).ok_or_else(unrepresentable)?,
            equal_slot: if holds_native_tuple(&prop.ty, ctx) {
                Some(
                    slot_expr(&prop.ty, ctx, &translate_ty::generic_param_slot)
                        .ok_or_else(unrepresentable)?,
                )
            } else {
                None
            },
        });
    }

    let mut methods = Vec::new();
    let field_names: BTreeSet<String> = class
        .properties
        .iter()
        .map(|prop| prop.name.as_str().to_string())
        .collect();
    let method_names = allocate_callable_names(
        class
            .static_methods
            .iter()
            .chain(&class.instance_methods)
            .map(|method| method.name.as_str()),
        &field_names,
    );
    for method in &class.static_methods {
        let method_fqn = format!("{fqn}.{}", method.name.as_str());
        if let Some(rendered) = render_callable(
            &method_fqn,
            &method_names[method.name.as_str()].0,
            &method_names[method.name.as_str()].1,
            method,
            FnKind::Static {
                class_params: &class.generic_params,
            },
            ctx,
        ) {
            methods.push(rendered);
        } else {
            skips.push(diagnostics::Skip {
                fqn: method_fqn,
                kind: "static method",
                reason: diagnostics::callable_skip_reason(method, ctx),
                is_user: key.package().as_str() == "user",
            });
        }
    }
    for method in &class.instance_methods {
        let method_fqn = format!("{fqn}.{}", method.name.as_str());
        if let Some(rendered) = render_callable(
            &method_fqn,
            &method_names[method.name.as_str()].0,
            &method_names[method.name.as_str()].1,
            method,
            FnKind::Instance {
                class_params: &class.generic_params,
            },
            ctx,
        ) {
            methods.push(rendered);
        } else {
            skips.push(diagnostics::Skip {
                fqn: method_fqn,
                kind: "instance method",
                reason: diagnostics::callable_skip_reason(method, ctx),
                is_user: key.package().as_str() == "user",
            });
        }
    }

    match class.crossing {
        ClassCrossing::Opaque => Ok(render_opaque_class(class, key, &methods)),
        ClassCrossing::Fields => Ok(render_class(class, key, &fields, &methods, None)),
        ClassCrossing::Media(kind) => {
            let data = media_handle_field();
            for (method, accessor, doc) in [
                (
                    "url",
                    "url",
                    "The URL this value refers to, if it was built from one.",
                ),
                (
                    "name",
                    "name",
                    "The base name of the file the content was read from, if any.",
                ),
                ("mime_type", "mimeType", "The MIME type, if set."),
            ] {
                for (suffix, effects) in [("_sync", "throws"), ("", "async throws")] {
                    methods.push(format!(
                        "/// {doc}\npublic func {method}{suffix}(baml: Baml.BamlOptions = .init()) {effects} -> Swift.String? {{\n\ttry BamlMedia.{accessor}(of: _data)\n}}\n"
                    ));
                }
            }
            Ok(render_class(
                class,
                key,
                std::slice::from_ref(&data),
                &methods,
                Some((kind, &data)),
            ))
        }
        ClassCrossing::Stream
        | ClassCrossing::FunctionSpec
        | ClassCrossing::Prompt
        | ClassCrossing::HostValue => {
            unreachable!("a runtime-owned class is never rendered")
        }
    }
}

fn media_handle_field() -> RenderedField {
    RenderedField {
        name: "_data".to_string(),
        ty: translate_ty::HANDLE.to_string(),
        boxed: false,
        doc: Some("The engine's handle to the media.".to_string()),
        is_handle: true,
        slot: translate_ty::engine_handle_slot(),
        equal_slot: None,
    }
}

fn stored_fields(class: &Class) -> &[ClassProperty] {
    match class.crossing {
        ClassCrossing::Opaque | ClassCrossing::Media(_) => &[],
        ClassCrossing::Fields
        | ClassCrossing::Stream
        | ClassCrossing::FunctionSpec
        | ClassCrossing::Prompt
        | ClassCrossing::HostValue => &class.properties,
    }
}

fn allocate_free_callable_names(pool: &SymbolPool) -> HashMap<String, (String, String)> {
    let mut scopes: BTreeMap<Vec<String>, Vec<(String, String)>> = BTreeMap::new();
    let mut children: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();
    for (name, symbol) in pool {
        let ns = translate_ty::namespace_for(name);
        for depth in 0..ns.len() {
            children
                .entry(ns[..depth].to_vec())
                .or_default()
                .insert(ns[depth].clone());
        }
        if !matches!(symbol, Symbol::Function(_)) {
            continue;
        }
        scopes
            .entry(ns)
            .or_default()
            .push((name.to_string(), name.name().as_str().to_string()));
    }

    let mut allocated = HashMap::new();
    for (scope, callables) in &scopes {
        let reserved = children.get(scope).cloned().unwrap_or_default();
        let names =
            allocate_callable_names(callables.iter().map(|(_, raw)| raw.as_str()), &reserved);
        for (fqn, raw) in callables {
            allocated.insert(fqn.clone(), names[raw].clone());
        }
    }
    allocated
}

fn allocate_callable_names<'a>(
    raw_names: impl IntoIterator<Item = &'a str>,
    reserved: &BTreeSet<String>,
) -> HashMap<String, (String, String)> {
    let mut raw_names: Vec<&str> = raw_names.into_iter().collect();
    raw_names.sort_by_key(|name| (name.contains(['@', '$']), *name));

    let mut used = reserved.clone();
    let allocate = |base: String, used: &mut BTreeSet<String>| {
        let mut candidate = base.clone();
        let mut suffix = 2;
        while used.contains(&candidate) {
            candidate = format!("{base}_{suffix}");
            suffix += 1;
        }
        used.insert(candidate.clone());
        candidate
    };
    let mut plain: Vec<(&str, String)> = Vec::new();
    for raw in raw_names.iter().filter(|raw| !raw.contains(['@', '$'])) {
        used.insert((*raw).to_string());
        plain.push((raw, (*raw).to_string()));
    }
    for raw in raw_names.iter().filter(|raw| raw.contains(['@', '$'])) {
        let name = allocate(raw.replace(['@', '$'], "_"), &mut used);
        plain.push((raw, name));
    }
    plain
        .into_iter()
        .map(|(raw, name)| {
            let sync = allocate(format!("{name}_sync"), &mut used);
            (raw.to_string(), (name, sync))
        })
        .collect()
}

pub(crate) fn recursive_union_alias_arms(alias: &TypeAlias) -> Option<(Vec<Ty>, bool)> {
    if !alias.recursive {
        return None;
    }
    let Ty::Union(members) = &alias.resolves_to else {
        return None;
    };
    let (non_null, nullable) = normalize_union(members);
    (non_null.len() >= 2 && non_null.len() <= translate_ty::MAX_UNION_ARITY)
        .then_some((non_null, nullable))
}

fn nullable_aliases_for(
    pool: &SymbolPool,
    supported_aliases: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (key, symbol) in pool {
        let Symbol::TypeAlias(alias) = symbol else {
            continue;
        };
        let fqn = key.to_string();
        if supported_aliases.contains(&fqn)
            && matches!(recursive_union_alias_arms(alias), Some((_, true)))
        {
            out.insert(fqn);
        }
    }
    out
}

fn alias_bodies_for(
    pool: &SymbolPool,
    supported_aliases: &BTreeSet<String>,
) -> BTreeMap<String, Ty> {
    pool.iter()
        .filter_map(|(key, symbol)| match symbol {
            Symbol::TypeAlias(alias)
                if !alias.recursive && supported_aliases.contains(&key.to_string()) =>
            {
                Some((key.to_string(), alias.resolves_to.clone()))
            }
            _ => None,
        })
        .collect()
}

fn alias_definition_ok(alias: &TypeAlias, ctx: &TranslateCtx) -> bool {
    if let Some((arms, _)) = recursive_union_alias_arms(alias) {
        return arms.iter().all(|m| translate_ty(m, ctx).is_some());
    }
    !alias.recursive && translate_ty(&alias.resolves_to, ctx).is_some()
}

fn render_alias(alias: &TypeAlias, key: &Name, ctx: &TranslateCtx) -> Option<String> {
    if let Some((arms, nullable)) = recursive_union_alias_arms(alias) {
        return emit::render_recursive_union_alias(key, &arms, nullable, ctx);
    }
    render_type_alias(alias, key, ctx)
}

pub(crate) fn escape_ident(name: &str) -> String {
    const KEYWORDS: &[&str] = &[
        "associatedtype",
        "class",
        "deinit",
        "enum",
        "extension",
        "func",
        "import",
        "init",
        "inout",
        "internal",
        "let",
        "operator",
        "private",
        "protocol",
        "public",
        "static",
        "struct",
        "subscript",
        "typealias",
        "var",
        "break",
        "case",
        "continue",
        "default",
        "defer",
        "do",
        "else",
        "fallthrough",
        "for",
        "guard",
        "if",
        "in",
        "repeat",
        "return",
        "switch",
        "where",
        "while",
        "as",
        "catch",
        "false",
        "is",
        "nil",
        "rethrows",
        "self",
        "Self",
        "super",
        "throw",
        "throws",
        "true",
        "try",
        "Type",
        "Protocol",
        "Any",
    ];
    if KEYWORDS.contains(&name) {
        format!("`{name}`")
    } else {
        name.to_string()
    }
}

fn render_root(root_decls: &BTreeMap<String, String>) -> String {
    let mut out = format!(
        "// Generated by BAML. DO NOT EDIT.\n\
         import BamlBridge\nimport Foundation\n\n\
         /// Root namespace of the generated BAML SDK. Touching\n\
         /// `_initialized` (every generated entry point does) loads the\n\
         /// inlined bytecode into the native runtime exactly once.\n\
         public enum Baml {{\n\
         \t/// Canonical BAML product version this SDK was generated by.\n\
         \t/// `register_bridge` requires it to exactly match the linked\n\
         \t/// native library's version.\n\
         \tpublic static let sdkVersion = \"{version}\"\n\n\
         \tstatic let _initialized: Bool = {{\n\
         \t\tBamlRuntime.shared.initialize(\n\
         \t\t\tbytecode: _BamlInlined.bytecode,\n\
         \t\t\tsdkVersion: sdkVersion,\n\
         \t\t\tembeddedBamlToml: _BamlInlined.embeddedBamlToml\n\
         \t\t)\n\
         \t\treturn true\n\
         \t}}()\n",
        version = baml_version::CANONICAL_VERSION,
    );
    for rendered in root_decls.values() {
        out.push('\n');
        out.push_str(&indent_lines(rendered, 1));
    }
    out.push_str("}\n");
    out
}

fn render_namespace_file(
    top: &str,
    ns_map: &BTreeMap<Vec<String>, BTreeMap<String, String>>,
) -> String {
    let mut out = String::from(
        "// Generated by BAML. DO NOT EDIT.\nimport BamlBridge\nimport Foundation\n\nextension Baml {\n",
    );
    out.push_str(&render_ns_enum(top, &[top.to_string()], ns_map, 1));
    out.push_str("}\n");
    out
}

fn render_ns_enum(
    seg: &str,
    path: &[String],
    ns_map: &BTreeMap<Vec<String>, BTreeMap<String, String>>,
    depth: usize,
) -> String {
    let tab = "\t".repeat(depth);
    let mut out = format!("{tab}public enum {} {{\n", escape_ident(seg));
    if let Some(decls) = ns_map.get(path) {
        for rendered in decls.values() {
            out.push('\n');
            out.push_str(&indent_lines(rendered, depth + 1));
        }
    }
    let mut children: Vec<String> = Vec::new();
    for ns in ns_map.keys() {
        if ns.len() == path.len() + 1 && ns.starts_with(path) {
            children.push(ns[path.len()].clone());
        }
    }
    children.dedup();
    for child in children {
        let mut child_path = path.to_vec();
        child_path.push(child.clone());
        out.push('\n');
        out.push_str(&render_ns_enum(&child, &child_path, ns_map, depth + 1));
    }
    let _ = writeln!(out, "{tab}}}");
    out
}

fn render_inlined_baml(baml_bytecode: &[u8], embedded_baml_toml: Option<&str>) -> String {
    let mut out = String::from(
        "// Generated by BAML. DO NOT EDIT.\n\
         import Foundation\n\n\
         enum _BamlInlined {\n",
    );
    let _ = writeln!(
        out,
        "    static let bytecodeBase64: String = \"{}\"",
        baml_sdkgen_types::embedded_bytecode_base64(baml_bytecode)
    );
    let manifest = embedded_baml_toml
        .map(|manifest| format!("Optional.some({manifest:?})"))
        .unwrap_or_else(|| "Optional.none".to_string());
    let _ = writeln!(out, "    static let embeddedBamlToml: String? = {manifest}");
    out.push_str(
        "\n    static var bytecode: Data {\n        Data(bytecodeBase64.utf8)\n    }\n}\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytecode_payload_round_trips_through_embedded_encoding() {
        let pool = SymbolPool::default();
        let bytecode = vec![0u8, 1, 2, 250, 251, 252];
        let files = to_source_code_with_bytecode(&pool, &bytecode, NamingConvention::PreserveCase);

        let inlined = &files[&PathBuf::from("_InlinedBaml.swift")];
        let encoded = inlined
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("static let bytecodeBase64: String = \"")
            })
            .and_then(|l| l.strip_suffix('"'))
            .expect("single-line bytecode literal");
        let decoded = baml_artifact::decode_embedded(
            baml_artifact::ArtifactKind::Program,
            encoded.as_bytes(),
        )
        .expect("valid embedded bytecode");
        assert_eq!(decoded, bytecode);

        assert!(files[&PathBuf::from("BamlRoot.swift")].contains("public enum Baml"));
    }

    #[test]
    fn companion_bindings_do_not_collide_with_authored_swift_names() {
        let allocated = allocate_callable_names(
            [
                "extract_spec",
                "extract@spec",
                "extract_stream_sync",
                "extract@stream",
            ],
            &BTreeSet::new(),
        );

        assert_eq!(allocated["extract_spec"].0, "extract_spec");
        assert_eq!(allocated["extract_stream_sync"].0, "extract_stream_sync");
        assert_eq!(allocated["extract@spec"].0, "extract_spec_2");
        assert_eq!(allocated["extract@stream"].0, "extract_stream");
        assert_eq!(allocated["extract@stream"].1, "extract_stream_sync_2");
    }

    #[test]
    fn sync_twins_never_displace_authored_names() {
        let allocated = allocate_callable_names(["foo", "foo_sync"], &BTreeSet::new());
        assert_eq!(
            allocated["foo"],
            ("foo".to_string(), "foo_sync_2".to_string())
        );
        assert_eq!(
            allocated["foo_sync"],
            ("foo_sync".to_string(), "foo_sync_sync".to_string())
        );
        let reserved = BTreeSet::from(["bar_sync".to_string()]);
        let allocated = allocate_callable_names(["bar"], &reserved);
        assert_eq!(
            allocated["bar"],
            ("bar".to_string(), "bar_sync_2".to_string())
        );
    }

    fn int() -> Ty {
        Ty::Int
    }
    fn bigint() -> Ty {
        Ty::Bigint
    }
    fn float() -> Ty {
        Ty::Float
    }
    fn string() -> Ty {
        Ty::String
    }
    fn null() -> Ty {
        Ty::Null
    }
    fn list(inner: Ty) -> Ty {
        Ty::List(Box::new(inner))
    }
    fn map(key: Ty, value: Ty) -> Ty {
        Ty::Map {
            key: Box::new(key),
            value: Box::new(value),
        }
    }
    fn union(members: Vec<Ty>) -> Ty {
        Ty::Union(members.into())
    }
    fn literal(value: baml_base::Literal) -> Ty {
        Ty::Literal(value, baml_sdkgen_types::Freshness::Regular)
    }

    fn origin() -> baml_sdkgen_types::Origin {
        baml_sdkgen_types::Origin {
            source_file_path: "slots.baml".to_string(),
            span_start: 0,
        }
    }

    fn function(name: &str, arguments: Vec<(&str, Ty)>, return_type: Ty) -> Symbol {
        Symbol::Function(baml_sdkgen_types::Function {
            name: name.into(),
            generic_params: Vec::new(),
            docstring: None,
            arguments: arguments
                .into_iter()
                .map(|(name, ty)| baml_sdkgen_types::FunctionArgument {
                    name: name.into(),
                    docstring: None,
                    ty,
                    default: None,
                    injected: false,
                })
                .collect(),
            return_type,
            throws: None,
            watchers: Vec::new(),
            origin: origin(),
        })
    }

    fn user(name: &str) -> Name {
        Name::new("user".into(), Vec::new(), name.into())
    }

    fn emit(pool: &SymbolPool) -> String {
        to_source_code_with_bytecode(pool, &[], NamingConvention::PreserveCase)
            .into_values()
            .collect()
    }

    fn string_literal(value: &str) -> Ty {
        literal(baml_base::Literal::String(value.into()))
    }

    fn callback(ret: Ty, throws: Ty) -> Ty {
        Ty::Function {
            params: Box::new([]),
            ret: Box::new(ret),
            throws: Box::new(throws),
        }
    }

    #[test]
    fn literal_types_are_stated_as_declared() {
        let box_class = Symbol::Class(baml_sdkgen_types::Class {
            crossing: baml_sdkgen_types::ClassCrossing::Fields,
            name: user("Box"),
            generic_params: vec!["T".into()],
            docstring: None,
            properties: vec![baml_sdkgen_types::ClassProperty {
                name: "items".into(),
                docstring: None,
                ty: list(Ty::TypeVar(ParamTy::new(0, "T".into()))),
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: origin(),
            json_omit_nulls: false,
        });
        let pool = SymbolPool::from([
            (user("Box"), box_class),
            (
                user("send"),
                function(
                    "send",
                    vec![
                        (
                            "statuses",
                            list(union(vec![string_literal("draft"), string_literal("sent")])),
                        ),
                        (
                            "boxed",
                            Ty::Class(user("Box"), Box::new([string_literal("a")])),
                        ),
                    ],
                    int(),
                ),
            ),
        ]);
        let emitted = emit(&pool);
        assert!(
            emitted.contains(
                "BamlArgument(\"statuses\", statuses, as: BamlSlots.list(BamlSlot<Swift.String>.oneOf(\
                 BamlSlot<Swift.String>.literal(\"draft\"), BamlSlot<Swift.String>.literal(\"sent\"))))"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "BamlArgument(\"boxed\", boxed, as: BamlSlot<Baml.Box<Swift.String>>._classType(\
                 \"user.Box\", BamlSlot<Swift.String>.literal(\"a\")))"
            ),
            "{emitted}"
        );
        assert!(
            emitted
                .contains("BamlField(\"items\", self.items, as: BamlSlots.list(_bamlArgument0))"),
            "{emitted}"
        );
    }

    #[test]
    fn opaque_classes_are_engine_handles() {
        let package = || Name::new("reflect".into(), Vec::new(), "Package".into());
        let package_ty = || Ty::Class(package(), Box::new([]));
        let Symbol::Function(current) = function("current", Vec::new(), package_ty()) else {
            unreachable!("`function` builds a function symbol");
        };
        let Symbol::Function(name) = function("name", Vec::new(), string()) else {
            unreachable!("`function` builds a function symbol");
        };
        let class = Symbol::Class(baml_sdkgen_types::Class {
            crossing: ClassCrossing::Opaque,
            name: package(),
            generic_params: Vec::new(),
            docstring: None,
            properties: vec![baml_sdkgen_types::ClassProperty {
                name: "_inner".into(),
                docstring: None,
                ty: Ty::Unknown,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: vec![current],
            instance_methods: vec![name],
            origin: origin(),
            json_omit_nulls: false,
        });
        let pool = SymbolPool::from([
            (package(), class),
            (
                user("reload"),
                function("reload", vec![("package", package_ty())], package_ty()),
            ),
        ]);
        let emitted = emit(&pool);
        let opaque = emitted
            .split_once("public struct Package: ")
            .and_then(|(_, rest)| rest.split_once("\n\t\t}\n\t}\n"))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("`reflect.Package` is emitted\n{emitted}"));
        assert!(
            opaque
                .starts_with("Equatable, Sendable, BamlTyped, BamlLeafEncodable, BamlDecodable {"),
            "{opaque}"
        );
        assert!(
            opaque.contains("\tinternal let _bamlHandle: BamlHandle"),
            "{opaque}"
        );
        assert!(!opaque.contains("_inner"), "{opaque}");
        assert!(!opaque.contains("public var"), "{opaque}");
        assert!(!opaque.contains("public nonisolated init"), "{opaque}");
        assert!(!opaque.contains("public init"), "{opaque}");
        assert!(
            opaque.contains(
                "Self(_bamlHandle: try BamlHandle._bamlDecodeOpaque(v, of: \"reflect.Package\"))"
            ),
            "{opaque}"
        );
        assert!(
            opaque.contains("_bamlHandle._bamlEncode(as: ._leaf(slot.type))"),
            "{opaque}"
        );
        assert!(
            opaque.contains("._leaf(.classType(\"reflect.Package\"))"),
            "{opaque}"
        );
        assert!(
            emitted.contains(
                "callSync(\"reflect.Package.name\", args: [BamlArgument(\"self\", self, as: BamlSlot<Self>.own)]"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "public static func current(baml: Baml.BamlOptions = .init()) async throws -> Baml.vendor.reflect.Package"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "public static func reload(package: Baml.vendor.reflect.Package, baml: Baml.BamlOptions = .init()) async throws -> Baml.vendor.reflect.Package"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "BamlArgument(\"package\", package, as: BamlSlot<Baml.vendor.reflect.Package>.own)"
            ),
            "{emitted}"
        );
    }

    #[test]
    fn generic_opaque_classes_state_their_type_arguments() {
        let cache = || user("Cache");
        let t = || Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, "T".into()));
        let Symbol::Function(get) = function("get", Vec::new(), t()) else {
            unreachable!("`function` builds a function symbol");
        };
        let class = Symbol::Class(baml_sdkgen_types::Class {
            crossing: ClassCrossing::Opaque,
            name: cache(),
            generic_params: vec!["T".into()],
            docstring: None,
            properties: Vec::new(),
            static_methods: Vec::new(),
            instance_methods: vec![get],
            origin: origin(),
            json_omit_nulls: false,
        });
        let pool = SymbolPool::from([(cache(), class)]);
        let emitted = emit(&pool);
        for expected in [
            "public struct Cache<T: BamlCodableValue>: Equatable, Sendable, BamlTyped, BamlLeafEncodable, BamlDecodable {",
            "._leaf(.classType(\"user.Cache\", typeArguments: [BamlSlot<T>.own.type]))",
            "BamlHandle._bamlDecodeOpaque(v, of: \"user.Cache\")",
            "typeArgs: [BamlTypeArgument(\"T\", BamlSlot<T>.own.type)]",
        ] {
            assert!(
                emitted.contains(expected),
                "missing {expected} in\n{emitted}"
            );
        }
    }

    #[test]
    fn generic_calls_name_every_type_parameter() {
        let t = || Ty::TypeVar(ParamTy::new(0, "T".into()));
        let generic = |name: &str, arguments: Vec<(&str, Ty)>, return_type: Ty| {
            let Symbol::Function(mut function) = function(name, arguments, return_type) else {
                unreachable!("`function` builds a function symbol");
            };
            function.generic_params = vec!["T".into()];
            Symbol::Function(function)
        };
        let pool = SymbolPool::from([
            (
                user("first_or"),
                generic(
                    "first_or",
                    vec![("xs", list(t()))],
                    union(vec![t(), null()]),
                ),
            ),
            (
                user("parse_as"),
                generic("parse_as", vec![("source", string())], t()),
            ),
        ]);
        let emitted = emit(&pool);
        let type_args = "typeArgs: [BamlTypeArgument(\"T\", BamlSlot<T>.own.type)]";
        assert!(
            emitted.contains(
                "public static func first_or<T: BamlCodableValue>(xs: [T], baml: Baml.BamlOptions = .init())"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "public static func parse_as<T: BamlCodableValue>(source: Swift.String, T _: T.Type, baml: Baml.BamlOptions = .init())"
            ),
            "{emitted}"
        );
        assert_eq!(emitted.matches(type_args).count(), 4, "{emitted}");
    }

    #[test]
    fn callback_types_are_stated_exactly() {
        let effect_param = ParamTy::new(1, "__effect_param_0".into());
        assert!(baml_sdkgen_types::is_synthetic_effect_param(
            effect_param.name()
        ));
        let effect = Ty::TypeVar(effect_param);
        let pool = SymbolPool::from([(
            user("call"),
            function(
                "call",
                vec![
                    ("diverge", callback(Ty::Never, Ty::Never)),
                    (
                        "pick",
                        callback(
                            union(vec![string_literal("a"), string_literal("b")]),
                            effect,
                        ),
                    ),
                ],
                int(),
            ),
        )]);
        let emitted = emit(&pool);
        assert!(
            emitted.contains("diverge: @escaping @Sendable () async throws -> Swift.Never"),
            "{emitted}"
        );
        let wrapper = emitted
            .split_once("returns: .never, throws: .never), thrown: []) { _bamlArgs in\n")
            .map(|(_, rest)| rest.lines().next().unwrap_or_default().trim())
            .unwrap_or_default();
        assert_eq!(wrapper, "try await diverge()", "{emitted}");
        assert!(
            emitted.contains(
                "let _baml_p1_returns = BamlSlot<Swift.String>.oneOf(\
                 BamlSlot<Swift.String>.literal(\"a\"), BamlSlot<Swift.String>.literal(\"b\"))"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains("returns: _baml_p1_returns.type, throws: .unknown)"),
            "{emitted}"
        );
        assert!(!emitted.contains("?? .unknown"), "{emitted}");
    }

    #[test]
    fn callable_parameter_locals_never_collide() {
        let pool = SymbolPool::from([(
            user("two"),
            function(
                "two",
                vec![
                    ("f", callback(int(), Ty::Never)),
                    ("f_returns", callback(int(), Ty::Never)),
                    ("_baml_p2", int()),
                    ("g", callback(int(), Ty::Never)),
                ],
                int(),
            ),
        )]);
        let emitted = emit(&pool);
        for local in [
            "_baml_p_0",
            "_baml_p_0_returns",
            "_baml_p_1",
            "_baml_p_1_returns",
            "_baml_p_3",
            "_baml_p_3_returns",
        ] {
            assert_eq!(
                emitted.matches(&format!("let {local} = ")).count(),
                2,
                "{local}: {emitted}"
            );
        }
        assert!(
            emitted.contains(
                "args: [BamlArgument(\"f\", _baml_p_0), BamlArgument(\"f_returns\", _baml_p_1), \
                 BamlArgument(\"_baml_p2\", _baml_arg__baml_p2, as: BamlSlot<Swift.Int>.own), \
                 BamlArgument(\"g\", _baml_p_3)]"
            ),
            "{emitted}"
        );
    }

    #[test]
    fn parameters_spelled_like_the_bodys_names_keep_their_label() {
        let pool = SymbolPool::from([(
            user("shadow"),
            function(
                "shadow",
                vec![
                    ("Baml", int()),
                    ("BamlRuntime", int()),
                    ("_bamlArgs", callback(int(), Ty::Never)),
                ],
                int(),
            ),
        )]);
        let emitted = emit(&pool);
        assert!(
            emitted.contains(
                "shadow(Baml _baml_arg_Baml: Swift.Int, BamlRuntime _baml_arg_BamlRuntime: Swift.Int, \
                 _bamlArgs _baml_arg__bamlArgs: @escaping"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains("BamlArgument(\"Baml\", _baml_arg_Baml, as: BamlSlot<Swift.Int>.own)"),
            "{emitted}"
        );
        assert!(
            emitted.contains("try await _baml_arg__bamlArgs("),
            "{emitted}"
        );
    }

    #[test]
    fn a_received_closures_nameless_parameters_are_bound_by_position() {
        let received = Ty::Function {
            params: Box::new([baml_sdkgen_types::CallableParam {
                name: None,
                ty: int(),
                mode: baml_sdkgen_types::CodegenFunctionParamMode::Required,
            }]),
            ret: Box::new(int()),
            throws: Box::new(Ty::Never),
        };
        let cb = Ty::Function {
            params: Box::new([baml_sdkgen_types::CallableParam {
                name: Some("f".into()),
                ty: received,
                mode: baml_sdkgen_types::CodegenFunctionParamMode::Required,
            }]),
            ret: Box::new(int()),
            throws: Box::new(Ty::Never),
        };
        let pool = SymbolPool::from([(user("hof"), function("hof", vec![("cb", cb)], int()))]);
        let emitted = emit(&pool);
        assert!(
            emitted.contains("BamlArgument(\"arg0\", _arg0, as: BamlSlot<Swift.Int>.own)"),
            "{emitted}"
        );
        assert!(emitted.contains("public static func hof("), "{emitted}");
    }

    #[test]
    fn a_skip_names_the_parameter_that_fails() {
        let pool = SymbolPool::from([(
            user("mixed"),
            function(
                "mixed",
                vec![("cb", callback(int(), Ty::Never)), ("x", Ty::Unknown)],
                int(),
            ),
        )]);
        let files = to_source_code_with_bytecode(&pool, &[], NamingConvention::PreserveCase);
        let manifest = &files[&PathBuf::from("_BamlSkipped.swift")];
        assert!(
            manifest.contains("parameter `x`: type `unknown` is not representable in Swift"),
            "{manifest}"
        );
    }

    #[test]
    fn a_sync_twin_never_collides_with_a_child_namespace() {
        let pool = SymbolPool::from([
            (user("foo"), function("foo", Vec::new(), int())),
            (
                Name::new("user".into(), vec!["foo_sync".into()], "bar".into()),
                function("bar", Vec::new(), int()),
            ),
        ]);
        let files = to_source_code_with_bytecode(&pool, &[], NamingConvention::PreserveCase);
        let emitted: String = files.values().map(String::as_str).collect();
        assert!(emitted.contains("func foo("), "{emitted}");
        assert!(emitted.contains("func foo_sync_2("), "{emitted}");
        assert!(!emitted.contains("func foo_sync("), "{emitted}");
        assert!(emitted.contains("func bar("), "{emitted}");
    }

    #[test]
    fn method_sync_twins_avoid_sibling_methods_and_fields() {
        let Symbol::Function(foo) = function("foo", Vec::new(), int()) else {
            unreachable!("`function` builds a function symbol");
        };
        let Symbol::Function(foo_sync) = function("foo_sync", Vec::new(), int()) else {
            unreachable!("`function` builds a function symbol");
        };
        let Symbol::Function(bar) = function("bar", Vec::new(), int()) else {
            unreachable!("`function` builds a function symbol");
        };
        let thing = Name::new("user".into(), Vec::new(), "Thing".into());
        let class = Symbol::Class(baml_sdkgen_types::Class {
            crossing: ClassCrossing::Fields,
            name: thing.clone(),
            generic_params: Vec::new(),
            docstring: None,
            properties: vec![baml_sdkgen_types::ClassProperty {
                name: "bar_sync".into(),
                docstring: None,
                ty: Ty::Int,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: vec![foo, foo_sync],
            instance_methods: vec![bar],
            origin: origin(),
            json_omit_nulls: false,
        });
        let emitted = emit(&SymbolPool::from([(thing, class)]));
        for decl in [
            "func foo(",
            "func foo_sync(",
            "func foo_sync_2(",
            "func foo_sync_sync(",
            "func bar(",
            "func bar_sync_2(",
        ] {
            assert!(emitted.contains(decl), "missing `{decl}`:\n{emitted}");
        }
        assert!(!emitted.contains("func bar_sync("), "{emitted}");
    }

    #[test]
    fn closure_struct_names_are_fixed_by_their_site() {
        assert_eq!(
            emit::closure_type_name("user.hof(0).0"),
            emit::closure_type_name("user.hof(0).0")
        );
        assert_eq!(emit::closure_type_name(""), "_BamlClosure_cbf29ce484222325");
    }

    #[test]
    fn runtime_owned_classes_are_decided_by_their_crossing() {
        let prompt = || Name::new("user".into(), Vec::new(), "Rendered".into());
        let class = Symbol::Class(baml_sdkgen_types::Class {
            crossing: ClassCrossing::Prompt,
            name: prompt(),
            generic_params: Vec::new(),
            docstring: None,
            properties: Vec::new(),
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: origin(),
            json_omit_nulls: false,
        });
        let pool = SymbolPool::from([
            (prompt(), class),
            (
                user("render"),
                function("render", Vec::new(), Ty::Class(prompt(), Box::new([]))),
            ),
        ]);
        let emitted = emit(&pool);
        assert!(emitted.contains("throws -> BamlPrompt {"), "{emitted}");
        assert!(!emitted.contains("struct Rendered"), "{emitted}");
        assert!(
            !emitted.contains("SKIPPED class `user.Rendered`"),
            "{emitted}"
        );
    }

    #[test]
    fn host_value_class_is_the_host_handle() {
        let host_value = Name::new("baml".into(), vec!["host".into()], "Value".into());
        let class = |name: Name, crossing, properties: Vec<(&str, Ty)>| {
            Symbol::Class(baml_sdkgen_types::Class {
                crossing,
                name,
                generic_params: Vec::new(),
                docstring: None,
                properties: properties
                    .into_iter()
                    .map(|(name, ty)| baml_sdkgen_types::ClassProperty {
                        name: name.into(),
                        docstring: None,
                        ty,
                        json_fallback: false,
                        json_flatten: false,
                        json_rename: None,
                    })
                    .collect(),
                static_methods: Vec::new(),
                instance_methods: Vec::new(),
                origin: origin(),
                json_omit_nulls: false,
            })
        };
        let pool_with = |handle: Ty| {
            let mut optional = function("optional", vec![("value", handle.clone())], int());
            if let Symbol::Function(function) = &mut optional {
                function.arguments[0].default =
                    Some(baml_sdkgen_types::FunctionArgumentDefault::Null);
            }
            SymbolPool::from([
                (
                    user("Holder"),
                    class(
                        user("Holder"),
                        ClassCrossing::Fields,
                        vec![
                            ("handle", handle.clone()),
                            ("maybe", Ty::Union(Box::new([handle.clone(), null()]))),
                            ("many", Ty::List(Box::new(handle.clone()))),
                            ("either", Ty::Union(Box::new([handle.clone(), int()]))),
                        ],
                    ),
                ),
                (
                    user("Only"),
                    class(
                        user("Only"),
                        ClassCrossing::Fields,
                        vec![("handle", handle.clone())],
                    ),
                ),
                (
                    user("echo"),
                    function("echo", vec![("value", handle.clone())], handle),
                ),
                (user("optional"), optional),
            ])
        };
        let generate = |pool: &SymbolPool| {
            to_source_code_with_bytecode(pool, &[], NamingConvention::PreserveCase)
        };
        let mut pool = pool_with(Ty::Class(host_value.clone(), Box::new([])));
        pool.insert(
            host_value.clone(),
            class(host_value, ClassCrossing::HostValue, Vec::new()),
        );
        let host_value = generate(&pool);

        let all: String = host_value.values().cloned().collect();
        assert!(all.contains("BamlHandle?"), "{all}");
        assert!(all.contains("BamlHandle._bamlDecode(v)"), "{all}");
        assert!(!all.contains("struct Value"), "{all}");
    }

    #[test]
    fn a_parameter_named_args_keeps_its_value() {
        let mut symbol = function("cache", vec![("args", int())], int());
        if let Symbol::Function(function) = &mut symbol {
            function.arguments[0].default = Some(baml_sdkgen_types::FunctionArgumentDefault::Null);
        }
        let emitted = emit(&SymbolPool::from([(user("cache"), symbol)]));
        assert!(
            emitted
                .contains("args._appendIfSet(\"args\", as: BamlSlot<Swift.Int>.own, to: &args_)"),
            "{emitted}"
        );
    }

    #[test]
    fn unit_return_has_no_result() {
        let unit = null();
        let function = baml_sdkgen_types::Function {
            name: "settle".into(),
            generic_params: Vec::new(),
            docstring: None,
            arguments: Vec::new(),
            return_type: unit,
            throws: None,
            watchers: Vec::new(),
            origin: baml_sdkgen_types::Origin {
                source_file_path: "unit.baml".to_string(),
                span_start: 0,
            },
        };
        let pool = SymbolPool::from([(
            Name::new("user".into(), Vec::new(), "settle".into()),
            Symbol::Function(function),
        )]);
        let files = to_source_code_with_bytecode(&pool, &[], NamingConvention::PreserveCase);
        let emitted: String = files.values().map(String::as_str).collect();
        assert!(
            emitted.contains("callSyncVoid(\"user.settle\""),
            "{emitted}"
        );
        assert!(!emitted.contains("-> BamlNull"), "{emitted}");
    }

    #[test]
    fn translate_ty_primitive_subset() {
        let ctx = TranslateCtx {
            supported_classes: BTreeSet::new(),
            supported_enums: BTreeSet::new(),
            supported_aliases: BTreeSet::new(),
            nullable_aliases: BTreeSet::new(),
            alias_bodies: BTreeMap::new(),
            crossings: BTreeMap::from([("ai.stream.Stream".to_string(), ClassCrossing::Stream)]),
            class_names: BTreeMap::new(),
        };
        let t = |ty: &Ty| translate_ty(ty, &ctx);
        assert_eq!(t(&int()).as_deref(), Some("Swift.Int"));
        assert_eq!(t(&bigint()).as_deref(), Some("BamlBigInt"));
        assert_eq!(t(&float()).as_deref(), Some("Swift.Double"));
        assert_eq!(t(&list(int())).as_deref(), Some("[Swift.Int]"));
        assert_eq!(
            t(&map(string(), list(int()))).as_deref(),
            Some("[Swift.String: [Swift.Int]]")
        );
        assert_eq!(
            t(&list(union(vec![string(), null()]))).as_deref(),
            Some("[Swift.String?]")
        );
        assert_eq!(
            t(&list(union(vec![int(), string()]))).as_deref(),
            Some("[BamlUnion2<Swift.Int, Swift.String>]")
        );

        let stream_name = Name::new(
            baml_base::Name::new("ai"),
            vec![baml_base::Name::new("stream")],
            baml_base::Name::new("Stream"),
        );
        let stream = Ty::Class(stream_name, Box::new([string()]));
        assert_eq!(t(&stream).as_deref(), Some("BamlStream<Swift.String>"));
        assert_eq!(
            t(&union(vec![int(), string(), null()])).as_deref(),
            Some("BamlUnion2<Swift.Int, Swift.String>?")
        );
        assert_eq!(t(&union(vec![int(), int()])).as_deref(), Some("Swift.Int"));
        assert_eq!(
            t(&union(vec![
                literal(baml_base::Literal::String("draft".into())),
                literal(baml_base::Literal::String("sent".into())),
            ]))
            .as_deref(),
            Some("Swift.String")
        );
        assert_eq!(t(&map(int(), int())), None);
        let tuple = Ty::Tuple(Box::new([int(), string()]));
        assert_eq!(t(&tuple).as_deref(), Some("(Swift.Int, Swift.String)"));
        assert_eq!(
            t(&Ty::Tuple(Box::new([string(), int()]))).as_deref(),
            Some("(Swift.String, Swift.Int)")
        );
        assert_eq!(
            t(&Ty::Tuple(Box::new([int(), int(), int()]))).as_deref(),
            Some("(Swift.Int, Swift.Int, Swift.Int)")
        );
        assert_eq!(
            t(&Ty::Tuple(Box::new([string()]))).as_deref(),
            Some("BamlBridge.Tuple1<Swift.String>")
        );
        assert_eq!(
            t(&Ty::Tuple(Box::new([tuple.clone()]))).as_deref(),
            Some("BamlBridge.Tuple1<(Swift.Int, Swift.String)>")
        );
        assert_eq!(
            t(&list(tuple.clone())).as_deref(),
            Some("[(Swift.Int, Swift.String)]")
        );
        assert_eq!(
            t(&union(vec![tuple.clone(), null()])).as_deref(),
            Some("(Swift.Int, Swift.String)?")
        );
        assert_eq!(
            t(&union(vec![tuple.clone(), string()])).as_deref(),
            Some("BamlUnion2<(Swift.Int, Swift.String), Swift.String>")
        );
        assert_eq!(
            t(&Ty::Tuple(Box::new([tuple.clone(), Ty::Bool]))).as_deref(),
            Some("((Swift.Int, Swift.String), Swift.Bool)")
        );
        let wide = Ty::Tuple(vec![int(); 14].into_boxed_slice());
        assert_eq!(
            t(&wide).as_deref(),
            Some(format!("({})", vec!["Swift.Int"; 14].join(", ")).as_str())
        );
        let tuple_stream = Ty::Class(
            Name::new(
                baml_base::Name::new("ai"),
                vec![baml_base::Name::new("stream")],
                baml_base::Name::new("Stream"),
            ),
            Box::new([tuple]),
        );
        assert_eq!(
            t(&tuple_stream).as_deref(),
            Some("BamlStream<(Swift.Int, Swift.String)>")
        );
        assert_eq!(t(&Ty::Tuple(Box::new([int(), map(int(), int())]))), None);
        assert_eq!(t(&Ty::Unknown), None);
        assert_eq!(t(&Ty::Tuple(Box::new([int(), Ty::Unknown]))), None);
        assert_eq!(t(&list(Ty::Unknown)), None);
        let image = Ty::Media(baml_base::MediaKind::Image);
        assert_eq!(t(&image), None);
        assert_eq!(t(&Ty::Tuple(Box::new([image, int()]))), None);
        assert_eq!(t(&Ty::Tuple(Box::new([]))), None);
    }

    #[test]
    fn tuple_slots_state_every_slot_in_order() {
        let ctx = TranslateCtx {
            supported_classes: BTreeSet::new(),
            supported_enums: BTreeSet::new(),
            supported_aliases: BTreeSet::new(),
            nullable_aliases: BTreeSet::new(),
            alias_bodies: BTreeMap::new(),
            crossings: BTreeMap::new(),
            class_names: BTreeMap::new(),
        };
        let slot = |ty: &Ty| slot_expr(ty, &ctx, &translate_ty::generic_param_slot);
        let image_class = Name::new(
            baml_base::Name::new("baml"),
            vec![baml_base::Name::new("media")],
            baml_base::Name::new("Image"),
        );
        let media_ctx = TranslateCtx {
            supported_classes: BTreeSet::from([image_class.to_string()]),
            crossings: BTreeMap::from([(
                image_class.to_string(),
                ClassCrossing::Media(baml_base::ConcreteMediaKind::Image),
            )]),
            class_names: BTreeMap::from([(image_class.to_string(), image_class)]),
            supported_enums: BTreeSet::new(),
            supported_aliases: BTreeSet::new(),
            nullable_aliases: BTreeSet::new(),
            alias_bodies: BTreeMap::new(),
        };
        let image = Ty::Media(baml_base::MediaKind::Image);
        let image_swift = translate_ty(&image, &media_ctx).expect("media has a struct");
        assert_eq!(
            translate_ty(&Ty::Tuple(Box::new([image.clone(), int()])), &media_ctx),
            Some(format!("({image_swift}, Swift.Int)"))
        );
        assert_eq!(
            slot_expr(
                &Ty::Tuple(Box::new([image, int()])),
                &media_ctx,
                &translate_ty::generic_param_slot
            ),
            Some(format!(
                "BamlSlots.tuple(BamlSlot<{image_swift}>.own, BamlSlot<Swift.Int>.own)"
            ))
        );
        assert_eq!(
            slot(&Ty::Tuple(Box::new([int(), string_literal("a")]))).as_deref(),
            Some("BamlSlots.tuple(BamlSlot<Swift.Int>.own, BamlSlot<Swift.String>.literal(\"a\"))")
        );
        assert_eq!(
            slot(&Ty::Tuple(Box::new([string()]))).as_deref(),
            Some("BamlSlots.tuple(BamlSlot<Swift.String>.own)")
        );
        let mut slots = vec![int(); 13];
        slots.push(type_var());
        assert_eq!(
            slot(&Ty::Tuple(slots.into_boxed_slice())).as_deref(),
            Some(
                format!(
                    "BamlSlots.tuple({}, BamlSlot<T>.own)",
                    vec!["BamlSlot<Swift.Int>.own"; 13].join(", ")
                )
                .as_str()
            )
        );
    }

    fn type_var() -> Ty {
        Ty::TypeVar(ParamTy::new(0, "T".into()))
    }

    fn class(name: &str, generic_params: Vec<&str>, properties: Vec<(&str, Ty)>) -> Symbol {
        Symbol::Class(baml_sdkgen_types::Class {
            name: user(name),
            generic_params: generic_params.into_iter().map(Into::into).collect(),
            docstring: None,
            properties: properties
                .into_iter()
                .map(|(name, ty)| baml_sdkgen_types::ClassProperty {
                    name: name.into(),
                    docstring: None,
                    ty,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                })
                .collect(),
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            crossing: baml_sdkgen_types::ClassCrossing::Fields,
            origin: origin(),
            json_omit_nulls: false,
        })
    }

    #[test]
    fn tuple_signatures_are_native_tuples_at_every_arity() {
        let pair = Ty::Tuple(Box::new([int(), string()]));
        let single = Ty::Tuple(Box::new([string()]));
        let wide = Ty::Tuple(vec![int(); 13].into_boxed_slice());
        let pool = SymbolPool::from([
            (
                user("pair"),
                function("pair", vec![("t", pair.clone())], pair),
            ),
            (
                user("single"),
                function("single", vec![("t", single.clone())], single),
            ),
            (
                user("wide"),
                function("wide", vec![("t", wide.clone())], wide),
            ),
        ]);
        let files = to_source_code_with_bytecode(&pool, &[], NamingConvention::PreserveCase);
        let emitted: String = files.values().map(String::as_str).collect();
        assert!(
            emitted.contains(
                "public static func pair(t: (Swift.Int, Swift.String), baml: Baml.BamlOptions = .init()) \
                 async throws -> (Swift.Int, Swift.String)"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "BamlArgument(\"t\", t, as: BamlSlots.tuple(BamlSlot<Swift.Int>.own, \
                 BamlSlot<Swift.String>.own))"
            ),
            "{emitted}"
        );
        assert!(
            emitted.contains(
                "public static func single(t: BamlBridge.Tuple1<Swift.String>, baml: \
                 Baml.BamlOptions = .init()) async throws -> BamlBridge.Tuple1<Swift.String>"
            ),
            "{emitted}"
        );
        let ints = vec!["Swift.Int"; 13].join(", ");
        assert!(
            emitted.contains(&format!("public static func wide(t: ({ints}), ")),
            "{emitted}"
        );
        assert!(!files.contains_key(&PathBuf::from("_BamlTuples.swift")));
        assert!(!emitted.contains("struct Tuple"), "{emitted}");
        let manifest = &files[&PathBuf::from("_BamlSkipped.swift")];
        for name in ["pair", "single", "wide"] {
            assert!(!manifest.contains(&format!("`user.{name}`")), "{manifest}");
        }
    }

    #[test]
    fn structs_holding_tuples_spell_their_equality_out() {
        let pair = Ty::Tuple(Box::new([int(), string()]));
        let pool = SymbolPool::from([
            (
                user("Holder"),
                class(
                    "Holder",
                    Vec::new(),
                    vec![("pair", pair.clone()), ("n", int()), ("pairs", list(pair))],
                ),
            ),
            (
                user("Single"),
                class(
                    "Single",
                    Vec::new(),
                    vec![("one", Ty::Tuple(Box::new([int()])))],
                ),
            ),
        ]);
        let emitted = emit(&pool);
        for expected in [
            "public struct Holder: Equatable, Sendable, BamlTyped, BamlDecodable {",
            "public nonisolated static func == (lhs: Self, rhs: Self) -> Swift.Bool {",
            "(BamlSlots.tuple(BamlSlot<Swift.Int>.own, BamlSlot<Swift.String>.own))\
             ._bamlEqual(lhs.pair, rhs.pair)",
            "&& lhs.n == rhs.n",
            "&& (BamlSlots.list(BamlSlots.tuple(BamlSlot<Swift.Int>.own, \
             BamlSlot<Swift.String>.own)))._bamlEqual(lhs.pairs, rhs.pairs)",
        ] {
            assert!(emitted.contains(expected), "{expected}\n{emitted}");
        }
        let single = emitted
            .split_once("public struct Single:")
            .map(|(_, rest)| rest)
            .unwrap_or_default();
        assert!(!single.contains("static func =="), "{single}");
    }

    #[test]
    fn tuples_cannot_be_generic_arguments() {
        let pair = Ty::Tuple(Box::new([int(), string()]));
        let boxed = |arg: Ty| Ty::Class(user("Box"), Box::new([arg]));
        let pool = SymbolPool::from([
            (
                user("Box"),
                class("Box", vec!["T"], vec![("value", type_var())]),
            ),
            (
                user("boxed_pair"),
                function("boxed_pair", vec![("b", boxed(pair))], int()),
            ),
            (
                user("boxed_single"),
                function(
                    "boxed_single",
                    vec![("b", boxed(Ty::Tuple(Box::new([int()]))))],
                    int(),
                ),
            ),
        ]);
        let files = to_source_code_with_bytecode(&pool, &[], NamingConvention::PreserveCase);
        let emitted: String = files.values().map(String::as_str).collect();
        let manifest = &files[&PathBuf::from("_BamlSkipped.swift")];
        assert!(manifest.contains("`user.boxed_pair`"), "{manifest}");
        assert!(
            emitted.contains("b: Baml.Box<BamlBridge.Tuple1<Swift.Int>>"),
            "{emitted}"
        );
    }

    #[test]
    fn a_class_reached_through_a_tuple_slot_is_boxed() {
        let node = Ty::Union(Box::new([Ty::Class(user("Node"), Box::new([])), null()]));
        let pool = SymbolPool::from([(
            user("Node"),
            class(
                "Node",
                Vec::new(),
                vec![("next", Ty::Tuple(Box::new([int(), node])))],
            ),
        )]);
        let emitted = emit(&pool);
        assert!(
            emitted.contains("@BamlIndirect public var next: (Swift.Int, Baml.Node?)"),
            "{emitted}"
        );
    }
}
