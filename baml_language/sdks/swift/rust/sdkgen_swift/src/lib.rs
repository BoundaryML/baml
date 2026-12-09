//! Swift SDK generator for BAML.
//!
//! Mirrors `sdkgen_python_pydantic2`'s public entry point: consumes a
//! [`baml_sdkgen_types::SymbolPool`] plus borsh-serialized bytecode and
//! returns generated Swift sources as `(relative_path, content)` pairs.
//! The paths are relative to the generated package's `Sources/Baml/`
//! output root (the harness / CLI decides where that root lives).
//!
//! Phase 2 scope: free functions (required + optional args), classes as
//! Equatable/Sendable structs, enums, non-recursive type aliases —
//! over the type subset in `translate_ty`. Symbols whose signature the
//! translator can't spell are skipped (a fixpoint removes classes with
//! unsupported fields, then anything referencing them) — the generated
//! package must always compile; coverage widens phase by phase.
//!
//! Recursive classes: Swift structs can't contain themselves, so any
//! field whose (optional-stripped) class target can reach the
//! containing class through direct (non-List/Map) references is boxed
//! with the runtime's `@BamlIndirect` `CoW` wrapper.
//!
//! Unlike Python (which binds callables at runtime with
//! `define_function`), Swift cannot synthesize functions, so this
//! generator emits real `func` bodies that call
//! `BamlRuntime.shared.callSync(...)` / `call(...)` from the
//! `BamlBridge` runtime package.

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

/// Build the Swift SDK output tree using precompiled BAML bytecode as
/// the runtime payload. Returned paths are relative to the generated
/// `Sources/Baml/` root.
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
    let pool = &baml_sdkgen_types::without_projections(pool);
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

    // namespace path -> (sort_key -> rendered decl), BTree-sorted for
    // deterministic output.
    // Iterate in sorted key order for deterministic output (the pool is
    // a HashMap).
    let mut sorted_pool: Vec<(&Name, &Symbol)> = pool.iter().collect();
    sorted_pool.sort_by_key(|(key, _)| *key);

    // Every skip is recorded with the type that failed translation and
    // surfaced in the generated `_BamlSkipped.swift` manifest — absent
    // API must never be silent.
    let mut skips: Vec<diagnostics::Skip> = Vec::new();
    let free_callable_names = allocate_free_callable_names(pool);

    let mut namespaces: BTreeMap<Vec<String>, BTreeMap<String, String>> = BTreeMap::new();
    for (key, symbol) in sorted_pool {
        let fqn = key.to_string();
        // A class the BamlBridge runtime spells (`BamlStream`,
        // `BamlFunctionSpec`, `BamlPrompt`, `BamlHandle`) is never a
        // generated struct.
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
                        fqn: fqn.clone(),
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
                                fqn: fqn.clone(),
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
            // An interface is a table for generators, never emitted.
            Symbol::Interface(_) => continue,
            Symbol::TypeAlias(alias) => {
                if ctx.supported_aliases.contains(&fqn) {
                    render_alias(alias, key, &ctx)
                } else {
                    skips.push(diagnostics::Skip {
                        fqn: fqn.clone(),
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

    // Ensure ancestor namespaces exist so deep paths (`a.b.Thing`)
    // get their intermediate enums rendered.
    let paths: Vec<Vec<String>> = namespaces.keys().cloned().collect();
    for path in paths {
        for depth in 1..path.len() {
            namespaces.entry(path[..depth].to_vec()).or_default();
        }
    }

    // A function and a child namespace can share a name in BAML
    // (Python separates module vs attribute lookup), but in Swift the
    // namespace enum and the func collide in one scope. The namespace
    // wins — it carries arbitrarily many symbols — and the colliding
    // function is dropped (e.g. vendor `factory.open()` vs the
    // `factory.open.*` namespace).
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
    // Named `BamlRoot.swift`, NOT `Baml.swift`: the stdlib namespace
    // emits `baml.swift`, and macOS filesystems are case-insensitive —
    // the two would clobber each other.
    out.insert(PathBuf::from("BamlRoot.swift"), render_root(&root_decls));

    // One file per top-level namespace segment; deeper segments nest as
    // enums inside it.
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

/// Fixpoint over named types: start assuming every candidate class /
/// alias is supported, then repeatedly drop any whose definition uses
/// an unsupported type, until stable. Enums are always supported.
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
            // Non-recursive aliases become `typealias`; recursive ones
            // are representable only when union-backed (a nominal
            // family-shaped enum — `typealias` can't self-reference).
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

/// force boxing. Aliases resolve through (they're non-recursive here).
fn direct_class_targets(ty: &Ty, pool: &SymbolPool, out: &mut Vec<String>) {
    match ty {
        // Parameterized targets box exactly like bare ones —
        // `GenericLinkedList<T>` self-references store inline via
        // Optional the same way.
        Ty::Class(name, _) => out.push(name.to_string()),
        Ty::Union(members) => {
            let (non_null, _) = normalize_union(members);
            // A >=2-arm union renders as an `indirect` BamlUnionN — its
            // payload is heap-boxed, so it breaks cycles on its own.
            // Only the Optional collapse (1 arm) stores inline.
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

/// `(class FQN, field name)` pairs that must be `@BamlIndirect`-boxed:
/// the field's direct class target can reach the containing class back
/// through direct references (self-recursion, mutual recursion, SCCs).
fn compute_boxed_fields(pool: &SymbolPool, ctx: &TranslateCtx) -> BTreeSet<(String, String)> {
    // Adjacency over supported classes via direct references.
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

    // reaches(b, a): DFS over direct edges.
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

/// Whether the `BamlBridge` runtime spells a class crossing this way, so no
/// generated struct stands for it.
fn runtime_owned(crossing: ClassCrossing) -> bool {
    match crossing {
        ClassCrossing::Stream
        | ClassCrossing::FunctionSpec
        | ClassCrossing::Prompt
        | ClassCrossing::HostValue => true,
        ClassCrossing::Fields | ClassCrossing::Opaque | ClassCrossing::Media(_) => false,
    }
}

/// The type variables `ty` mentions.
fn type_vars_in(ty: &Ty, out: &mut Vec<String>) {
    if let Ty::TypeVar(param) = ty {
        out.push(param.as_str().to_string());
    }
    baml_sdkgen_types::any_type_child(ty, |child| {
        type_vars_in(child, out);
        false
    });
}

/// The Swift declaration of `class`, or why it has none.
fn render_supported_class(
    class: &Class,
    key: &Name,
    ctx: &TranslateCtx,
    boxed_fields: &BTreeSet<(String, String)>,
    skips: &mut Vec<diagnostics::Skip>,
) -> Result<String, String> {
    let fqn = key.to_string();
    // Inside the class's own codec, a type variable is the type argument the
    // instance's slot was stated with, so every one a field names must be
    // the class's own.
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

    // Methods skip individually when their signature is unsupported —
    // an unemittable method never drops the class (fields alone decide
    // supportability, matching Python).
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
            // A media class is the media type itself on the wire: the struct
            // stores the engine's handle to its media, whatever fields the
            // BAML class declares.
            let data = media_handle_field();
            // `url()`, `name()` and `mime_type()` read the host's handle, as
            // every SDK's media accessors do.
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

/// The one field of a media struct, `_data`: the engine's handle to the media.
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

/// The declared fields the generated Swift type of `class` stores, which
/// decide whether the class is emitted. An opaque class stores none: it holds
/// the engine's instance, whose fields are the runtime's own. A media class
/// declares none: its struct stores its media's handle ([`media_handle_field`]).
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
    // Child namespaces are enums in the same Swift scope as the functions,
    // so a generated name (a companion or a `_sync` twin) must avoid them.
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

/// Allocate every callable in one Swift declaration scope in a single
/// pass: `(async name, blocking name)`. Authored API names keep their
/// spelling; synthesized names (`@` companions, then every `_sync` twin)
/// take a numeric suffix when they would collide with an authored name,
/// another synthesized name, or a `reserved` name (child namespaces,
/// stored properties) in the same scope.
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
    // Authored names first, so a synthesized name never displaces one.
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

/// `Some(non-null arms)` when this alias is a recursive union with >=2
/// arms after normalization — the shape that gets a nominal
/// family-surface enum. Null-bearing recursive union aliases are
/// unsupported (the nominal enum can't carry the `?`; no fixture).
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

/// Recursive union aliases whose union carries null (stdlib `json`):
/// their references need a `?` suffix.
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

/// Bodies of the supported non-recursive aliases, which a slot spells in
/// place of the alias.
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

/// Can this alias's definition be emitted under `ctx`?
fn alias_definition_ok(alias: &TypeAlias, ctx: &TranslateCtx) -> bool {
    if let Some((arms, _)) = recursive_union_alias_arms(alias) {
        return arms.iter().all(|m| translate_ty(m, ctx).is_some());
    }
    !alias.recursive && translate_ty(&alias.resolves_to, ctx).is_some()
}

/// Emit one supported alias: recursive unions get a nominal enum with
/// the exact `BamlUnionN` surface under the USER'S name (never invented);
/// everything else is a plain `typealias` (union targets spell as
/// `BamlUnionN<...>` via `translate_ty`).
fn render_alias(alias: &TypeAlias, key: &Name, ctx: &TranslateCtx) -> Option<String> {
    if let Some((arms, nullable)) = recursive_union_alias_arms(alias) {
        return emit::render_recursive_union_alias(key, &arms, nullable, ctx);
    }
    render_type_alias(alias, key, ctx)
}

/// Backtick-escape Swift keywords that can appear as BAML identifiers.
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
        // Not keywords, but special in type positions when used as
        // nested type names (metatype syntax, existentials).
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

/// Recursively render `enum <seg> { decls…; child enums… }`.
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
    // Immediate children: paths extending `path` by one segment.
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

/// The bytecode payload (base64 of an LZ4 frame, which the bridge decodes
/// natively) as ONE single-line string literal, handed to the bridge as its
/// UTF-8 bytes. Two rejected alternatives, both fatal at engine sizes: a
/// `[UInt8]` literal type-checks element-by-element, and a `"…" + "…"` chunk
/// chain builds a `+` expression whose type-check is super-linear in the
/// number of chunks (observed: 55+ minutes for a multi-MB payload). A single
/// literal is a single token — instant.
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
        // `extract_stream_sync` is authored, so the companion's twin moves.
        assert_eq!(allocated["extract@stream"].1, "extract_stream_sync_2");
    }

    #[test]
    fn sync_twins_never_displace_authored_names() {
        // Sibling `foo` and `foo_sync`: both authored names survive, and
        // `foo`'s blocking twin takes the next free spelling.
        let allocated = allocate_callable_names(["foo", "foo_sync"], &BTreeSet::new());
        assert_eq!(
            allocated["foo"],
            ("foo".to_string(), "foo_sync_2".to_string())
        );
        assert_eq!(
            allocated["foo_sync"],
            ("foo_sync".to_string(), "foo_sync_sync".to_string())
        );
        // A reserved name (a child namespace or a stored property) is
        // avoided the same way.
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
        // Swift spells a literal by its base type; the slot still carries the
        // literal, in a list's element type and in a class's type argument.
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
        // The field typed by `T` is encoded under the instance's argument.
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
            // Not representable in Swift, and the runtime's own either way.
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
        // The handle is the whole value, read-only and internal to the
        // generated module: no field, no public initializer.
        assert!(
            opaque.contains("\tinternal let _bamlHandle: BamlHandle"),
            "{opaque}"
        );
        assert!(!opaque.contains("_inner"), "{opaque}");
        assert!(!opaque.contains("public var"), "{opaque}");
        assert!(!opaque.contains("public nonisolated init"), "{opaque}");
        assert!(!opaque.contains("public init"), "{opaque}");
        // It decodes from the handle of an instance of the class, and encodes
        // as that handle, also as a method's receiver.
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
        // Typed positions elsewhere use it like any class.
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

    /// A generic opaque class states its type arguments: its slot names the
    /// class at them, it decodes only an instance at exactly them, and its
    /// methods bind the class's parameters from the receiver's Swift type.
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
        // A parameter a value's Swift type mentions is inferred by Swift; the
        // wire still names it.
        assert!(
            emitted.contains(
                "public static func first_or<T: BamlCodableValue>(xs: [T], baml: Baml.BamlOptions = .init())"
            ),
            "{emitted}"
        );
        // One no value mentions is named by the caller with a metatype.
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
        // `never` returns nothing: the closure can only throw.
        assert!(
            emitted.contains("diverge: @escaping @Sendable () async throws -> Swift.Never"),
            "{emitted}"
        );
        let wrapper = emitted
            .split_once("returns: .never, throws: .never), thrown: []) { _bamlArgs in\n")
            .map(|(_, rest)| rest.lines().next().unwrap_or_default().trim())
            .unwrap_or_default();
        assert_eq!(wrapper, "try await diverge()", "{emitted}");
        // A covariant return is stated as declared, literals and all.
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
        // `f`'s return slot must not be `f_returns`'s wrapper, and no local
        // may shadow a parameter spelled like a generated one.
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
            // Once per sync/async overload.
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
        // The body names `Baml`, `BamlRuntime` and its `_baml` locals
        // unqualified; a parameter spelled like one is read by its own name
        // while callers still write the BAML name.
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
        // `hof(cb: ((int) -> int) -> int)`: the closure the callback receives
        // has a nameless parameter, which the engine binds as `arg0`.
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
        // A supported callback before an unsupported parameter: the skip
        // blames the unsupported one.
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
        // `foo`'s blocking twin would be `foo_sync`, which a `foo_sync`
        // child namespace already occupies in the same Swift scope: the
        // twin moves to `foo_sync_2` and both declarations survive.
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
        // Methods `foo` and `foo_sync` plus a stored property `bar_sync`
        // next to method `bar`: every declaration in the struct is unique.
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
        // FNV-1a of the site, the same on every toolchain.
        assert_eq!(
            emit::closure_type_name("user.hof(0).0"),
            emit::closure_type_name("user.hof(0).0")
        );
        assert_eq!(emit::closure_type_name(""), "_BamlClosure_cbf29ce484222325");
    }

    #[test]
    fn runtime_owned_classes_are_decided_by_their_crossing() {
        // A class the compiler says crosses as the rendered prompt is the
        // bridge's `BamlPrompt`, whatever it is named, and no generated
        // struct stands for it.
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

    /// A host's own value is the host's handle, `BamlHandle?`, in every
    /// position a type names it, and its class emits nothing.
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
        // The kwargs local must not shadow a parameter named `args`.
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
        // A function returning the unit type (`null`, also spelled `void`) has
        // no Swift result and calls the envelope-discarding `callSyncVoid`,
        // rather than decoding a `BamlNull`.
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
            // The stream is the bridge's `BamlStream` by its crossing.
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
        // string?[] → [String?]
        assert_eq!(
            t(&list(union(vec![string(), null()]))).as_deref(),
            Some("[Swift.String?]")
        );
        // (int | string)[] — family reference, inline, no registry.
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
        // Same shape is the same type everywhere (structural identity).
        assert_eq!(
            t(&union(vec![int(), string(), null()])).as_deref(),
            Some("BamlUnion2<Swift.Int, Swift.String>?")
        );
        // int | int → dedup + singleton collapse.
        assert_eq!(t(&union(vec![int(), int()])).as_deref(), Some("Swift.Int"));
        // Literal-only unions collapse to their base type — no raw enums.
        assert_eq!(
            t(&union(vec![
                literal(baml_base::Literal::String("draft".into())),
                literal(baml_base::Literal::String("sent".into())),
            ]))
            .as_deref(),
            Some("Swift.String")
        );
        // map with non-string key — not yet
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
