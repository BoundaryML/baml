use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    rc::Rc,
};

use baml_base::{
    Literal,
    qualified_name::{AI_FUNCTION_SPEC, AI_STREAM_STREAM},
};
use baml_sdkgen_types::{DefaultLiteral, FunctionArgumentDefault, RuntimeImport, Ty};
use indexmap::IndexMap;

use crate::{
    emit::{
        EmittedSymbol, SortKey,
        class::PyClassBody,
        function::{PyFunction, SyncAsync},
        method::{MethodKind, PyMethodBinding},
    },
    names::PythonNames,
    py_string,
    routing::{LeafPath, route},
    translate_ty::{SelfRef, TranslateCtx, translate_ty},
};

pub(crate) struct LeafBody {
    pub(crate) leaf: LeafPath,
    pub(crate) symbols: Vec<(EmittedSymbol, SortKey)>,
    pub(crate) names: Option<Rc<PythonNames>>,
    pub(crate) native: Option<Rc<crate::native::NativeCtx>>,
}

impl LeafBody {
    pub(crate) fn all_names(&self) -> Vec<&str> {
        self.symbols
            .iter()
            .map(|(s, _)| s.py_name())
            .filter(|n| !n.starts_with('_'))
            .collect()
    }

    pub(crate) fn callable_child_names(&self, kids: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for (sym, _) in &self.symbols {
            let EmittedSymbol::Function(f) = sym else {
                continue;
            };
            if kids.contains(&f.py_name) {
                out.insert(f.py_name.clone());
            }
        }
        out
    }

    pub(crate) fn stdlib_imports(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if self
            .symbols
            .iter()
            .any(|(s, _)| matches!(s, EmittedSymbol::Enum(_)))
        {
            out.push("enum");
        }
        if self
            .symbols
            .iter()
            .any(|(s, _)| matches!(s, EmittedSymbol::Class(_) | EmittedSymbol::TypeAlias(_)))
        {
            out.push("typing");
        }
        if self.has_recursive_alias()
            || self
                .symbols
                .iter()
                .any(|(symbol, _)| matches!(symbol, EmittedSymbol::Class(_)))
        {
            out.push("typing_extensions");
        }
        out
    }

    pub(crate) fn has_recursive_alias(&self) -> bool {
        self.symbols.iter().any(|(s, _)| match s {
            EmittedSymbol::TypeAlias(a) => a.recursive,
            _ => false,
        })
    }

    pub(crate) fn needs_pydantic(&self) -> bool {
        self.symbols.iter().any(|(s, _)| {
            matches!(s, EmittedSymbol::Class(c) if matches!(c.body, PyClassBody::Fields(_)))
        })
    }

    pub(crate) fn has_views(&self) -> bool {
        self.symbols
            .iter()
            .any(|(s, _)| matches!(s, EmittedSymbol::Class(c) if !c.views.is_empty()))
    }

    pub(crate) fn needs_baml_opaque(&self) -> bool {
        self.symbols.iter().any(
            |(s, _)| matches!(s, EmittedSymbol::Class(c) if matches!(c.body, PyClassBody::Opaque)),
        )
    }

    pub(crate) fn needs_define_function(&self) -> bool {
        self.symbols.iter().any(|(s, _)| match s {
            EmittedSymbol::Function(_) => true,
            EmittedSymbol::Class(c) => {
                !c.static_methods.is_empty() || !c.instance_methods.is_empty()
            }
            _ => false,
        })
    }

    pub(crate) fn needs_baml_pyhandle(&self) -> bool {
        let names = self.names.as_deref();
        let ty_uses_handle = |ty: &Ty| ty_uses_baml_pyhandle(ty, names);
        self.symbols.iter().any(|(s, _)| match s {
            EmittedSymbol::Class(c) => {
                c.properties().iter().any(|p| ty_uses_handle(&p.ty))
                    || c.static_methods.iter().any(|m| {
                        m.required_args.iter().any(|arg| ty_uses_handle(&arg.ty))
                            || m.optional_args.iter().any(|arg| ty_uses_handle(&arg.ty))
                            || ty_uses_handle(&m.return_ty)
                    })
                    || c.instance_methods.iter().chain(c.view_methods()).any(|m| {
                        m.required_args.iter().any(|arg| ty_uses_handle(&arg.ty))
                            || m.optional_args.iter().any(|arg| ty_uses_handle(&arg.ty))
                            || ty_uses_handle(&m.return_ty)
                    })
            }
            EmittedSymbol::Function(f) => f.signature_tys().any(ty_uses_handle),
            EmittedSymbol::TypeAlias(a) => ty_uses_handle(&a.resolves_to),
            EmittedSymbol::Enum(_) => false,
        })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.symbols.is_empty()
    }

    /// The optional-argument `Ty::Function`s reachable from this leaf's
    /// function/method/field signatures whose values the host may have made,
    /// in deterministic first-seen order, each paired with the `_<owner>__<param>` prefix for its Protocol name
    /// (`render_leaf_body_pyi` appends a per-prefix counter, giving e.g.
    /// `_call_optional_int_callback_supplied__callback1`). Each is rendered as a
    /// named `typing.Protocol` in the `.pyi` (see `render_callback_protocol`),
    /// because a `typing.Callable[[…], R]` type can't express per-parameter
    /// optionality.
    ///
    /// Type aliases are skipped: they render via the shared `.py`/`.pyi`
    /// `render_type_alias` (which has no Protocol map), so a callable alias
    /// falls back to `typing.Callable[..., R]` rather than referencing a
    /// Protocol — collecting one here would emit an unused class.
    pub(crate) fn callback_protocols(&self) -> Vec<(Ty, String)> {
        self.protocol_callables()
            .host_optional
            .into_iter()
            .collect()
    }

    pub(crate) fn callback_protocol_names(&self) -> IndexMap<Ty, String> {
        let protocol_tys = self.callback_protocols();
        let mut base_counts: IndexMap<&str, usize> = IndexMap::new();
        for (_, base) in &protocol_tys {
            *base_counts.entry(base.as_str()).or_insert(0) += 1;
        }
        let mut used: std::collections::HashSet<String> = self
            .symbols
            .iter()
            .map(|(symbol, _)| match symbol {
                EmittedSymbol::Class(c) => c.py_name.clone(),
                EmittedSymbol::Enum(e) => e.py_name.clone(),
                EmittedSymbol::TypeAlias(a) => a.py_name.clone(),
                EmittedSymbol::Function(f) => f.py_name.clone(),
            })
            .chain(self.generic_typevars())
            .chain(self.symbols.iter().flat_map(|(symbol, _)| match symbol {
                EmittedSymbol::Class(c) => c.views.iter().map(|v| v.py_name.clone()).collect(),
                _ => Vec::new(),
            }))
            .collect();
        let mut seen: IndexMap<&str, usize> = IndexMap::new();
        let mut map: IndexMap<Ty, String> = IndexMap::new();
        for (ty, base) in &protocol_tys {
            let n = seen.entry(base.as_str()).or_insert(0);
            *n += 1;
            let candidate = if base_counts[base.as_str()] == 1 {
                base.clone()
            } else {
                format!("{base}{n}")
            };
            let name = crate::names::allocate_one(&candidate, &mut used);
            map.insert(ty.clone(), name);
        }
        map
    }

    fn returned_protocols(&self) -> IndexMap<Ty, String> {
        let mut used: std::collections::HashSet<String> = self
            .symbols
            .iter()
            .map(|(symbol, _)| match symbol {
                EmittedSymbol::Class(c) => c.py_name.clone(),
                EmittedSymbol::Enum(e) => e.py_name.clone(),
                EmittedSymbol::TypeAlias(a) => a.py_name.clone(),
                EmittedSymbol::Function(f) => f.py_name.clone(),
            })
            .chain(self.generic_typevars())
            .chain(self.callback_protocol_names().into_values())
            .collect();
        self.protocol_callables()
            .baml_made
            .into_iter()
            .map(|(ty, base)| {
                let name = crate::names::allocate_one(&base, &mut used);
                (ty, name)
            })
            .collect()
    }

    fn protocol_callables(&self) -> ProtocolCallables {
        use crate::translate_ty::CallableSide::{Baml, Host};
        let mut found = ProtocolCallables::default();
        for (sym, _) in &self.symbols {
            match sym {
                EmittedSymbol::Class(c) => {
                    for prop in c.properties() {
                        let base = format!("_{}__{}", c.py_name, prop.name);
                        found.collect(&prop.ty, Host, &base);
                    }
                    for m in c
                        .static_methods
                        .iter()
                        .chain(&c.instance_methods)
                        .chain(c.view_methods())
                    {
                        let owner = &m.py_name;
                        for arg in &m.required_args {
                            let base = format!("_{owner}__{}", arg.name);
                            found.collect(&arg.ty, Host, &base);
                        }
                        for arg in &m.optional_args {
                            let base = format!("_{owner}__{}", arg.name);
                            found.collect(&arg.ty, Host, &base);
                        }
                        let base = format!("_{owner}__ret");
                        found.collect(&m.return_ty, Baml, &base);
                    }
                }
                EmittedSymbol::Function(f) => {
                    let owner = &f.py_name;
                    for (name, ty) in f.param_names.iter().zip(f.arg_tys.iter()) {
                        let base = format!("_{owner}__{name}");
                        found.collect(ty, Host, &base);
                    }
                    let base = format!("_{owner}__ret");
                    found.collect(&f.return_ty, Baml, &base);
                }
                EmittedSymbol::TypeAlias(_) | EmittedSymbol::Enum(_) => {}
            }
        }
        found
    }

    pub(crate) fn root_imports_py(&self) -> RootImports {
        let mut acc = RootImportSets::default();
        let current = &self.leaf;
        for (sym, _) in &self.symbols {
            match sym {
                EmittedSymbol::Class(c) => {
                    for prop in c.properties() {
                        collect_root_imports(&prop.ty, current, &mut acc, self.names.as_deref());
                    }
                    for ty in c.view_interface_tys() {
                        collect_root_imports(&ty, current, &mut acc, self.names.as_deref());
                    }
                    for m in &c.static_methods {
                        for arg in &m.required_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        for arg in &m.optional_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        collect_root_imports(
                            &m.return_ty,
                            current,
                            &mut acc,
                            self.names.as_deref(),
                        );
                    }
                    for m in c.instance_methods.iter().chain(c.view_methods()) {
                        for arg in &m.required_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        for arg in &m.optional_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        collect_root_imports(
                            &m.return_ty,
                            current,
                            &mut acc,
                            self.names.as_deref(),
                        );
                    }
                }
                EmittedSymbol::Function(f) => {
                    for ty in f.signature_tys() {
                        collect_root_imports(ty, current, &mut acc, self.names.as_deref());
                    }
                }
                EmittedSymbol::TypeAlias(a) => {
                    collect_root_imports(&a.resolves_to, current, &mut acc, self.names.as_deref());
                }
                EmittedSymbol::Enum(_) => {}
            }
        }
        acc.into_imports()
    }

    pub(crate) fn field_edge_rel_imports_py(&self) -> Vec<RelImport> {
        let mut acc = RootImportSets::default();
        let current = &self.leaf;
        for (sym, _) in &self.symbols {
            match sym {
                EmittedSymbol::Class(c) => {
                    for prop in c.properties() {
                        collect_root_imports(&prop.ty, current, &mut acc, self.names.as_deref());
                    }
                }
                EmittedSymbol::TypeAlias(a) => {
                    collect_root_imports(&a.resolves_to, current, &mut acc, self.names.as_deref());
                }
                EmittedSymbol::Function(_) | EmittedSymbol::Enum(_) => {}
            }
        }
        acc.into_rel()
    }

    pub(crate) fn all_rel_imports_py(&self) -> Vec<RelImport> {
        self.all_rel_imports_from(&self.leaf)
    }

    /// Collect this body's signature imports as rendered from `current`.
    /// Callable-child protocols are emitted in their parent's stub, so their
    /// imports must be anchored at the parent rather than the child leaf.
    fn all_rel_imports_from(&self, current: &LeafPath) -> Vec<RelImport> {
        let mut acc = RootImportSets::default();
        for (sym, _) in &self.symbols {
            match sym {
                EmittedSymbol::Class(c) => {
                    for prop in c.properties() {
                        collect_root_imports(&prop.ty, current, &mut acc, self.names.as_deref());
                    }
                    for ty in c.view_interface_tys() {
                        collect_root_imports(&ty, current, &mut acc, self.names.as_deref());
                    }
                    for m in &c.static_methods {
                        for arg in &m.required_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        for arg in &m.optional_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        collect_root_imports(
                            &m.return_ty,
                            current,
                            &mut acc,
                            self.names.as_deref(),
                        );
                    }
                    for m in c.instance_methods.iter().chain(c.view_methods()) {
                        for arg in &m.required_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        for arg in &m.optional_args {
                            collect_root_imports(&arg.ty, current, &mut acc, self.names.as_deref());
                        }
                        collect_root_imports(
                            &m.return_ty,
                            current,
                            &mut acc,
                            self.names.as_deref(),
                        );
                    }
                }
                EmittedSymbol::Function(f) => {
                    for ty in f.signature_tys() {
                        collect_root_imports(ty, current, &mut acc, self.names.as_deref());
                    }
                }
                EmittedSymbol::TypeAlias(a) => {
                    collect_root_imports(&a.resolves_to, current, &mut acc, self.names.as_deref());
                }
                EmittedSymbol::Enum(_) => {}
            }
        }
        acc.into_rel()
    }

    pub(crate) fn needs_typing_pyi(&self) -> bool {
        self.symbols.iter().any(|(s, _)| match s {
            EmittedSymbol::Class(_) | EmittedSymbol::Function(_) | EmittedSymbol::TypeAlias(_) => {
                true
            }
            EmittedSymbol::Enum(_) => false,
        })
    }

    pub(crate) fn has_defaulted_call_params(&self) -> bool {
        self.symbols.iter().any(|(s, _)| match s {
            EmittedSymbol::Function(f) => f.arg_defaults.iter().any(Option::is_some),
            EmittedSymbol::Class(c) => c
                .static_methods
                .iter()
                .chain(&c.instance_methods)
                .chain(c.view_methods())
                .any(|m| !m.optional_args.is_empty()),
            EmittedSymbol::Enum(_) | EmittedSymbol::TypeAlias(_) => false,
        })
    }

    pub(crate) fn generic_typevars(&self) -> Vec<String> {
        let mut set: BTreeSet<String> = BTreeSet::new();
        for (sym, _) in &self.symbols {
            match sym {
                EmittedSymbol::Class(c) => {
                    for n in &c.generic_params {
                        set.insert(n.clone());
                    }
                    for m in c
                        .static_methods
                        .iter()
                        .chain(&c.instance_methods)
                        .chain(c.view_methods())
                    {
                        for n in &m.generic_params {
                            set.insert(n.clone());
                        }
                    }
                }
                EmittedSymbol::Function(f) => {
                    for n in &f.generic_params {
                        set.insert(n.clone());
                    }
                    for overload in &f.overloads {
                        set.extend(overload.generic_params.iter().cloned());
                    }
                }
                EmittedSymbol::Enum(_) | EmittedSymbol::TypeAlias(_) => {}
            }
        }
        set.into_iter().collect()
    }
}

pub(crate) struct RootImports {
    pub(crate) segments: Vec<String>,
    pub(crate) root_names: Vec<String>,
}

/// A single cross-leaf reference, expressed as a Python relative-
/// import statement: `from <dots><from_path> import <anchor>`.
///
/// Every cross-leaf reference is anchored at the SDK root: codegen
/// imports the **first segment** of the routed leaf (or the bare type
/// name for root-namespace refs), and the translator emits the
/// fully-qualified dotted form `<first>.<rest>.<bare>` for the
/// annotation. Per-package cascades in every non-root `__init__.py`
/// (`from . import <each_child>`) bind every intermediate segment as
/// an attribute of its parent, so pyright resolves the dotted form
/// cleanly and the runtime lookup walks bound attributes the whole
/// way down.
///
/// `depth` is the dot count for the from-clause: 1 = same package as
/// the leaf (only relevant when current is the SDK root itself),
/// 2 = parent, 3 = grandparent, etc. `from_path` is always empty
/// for cross-leaf refs (we always escape to the SDK root and import
/// the top-level segment from there).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct RelImport {
    pub(crate) depth: usize,
    pub(crate) from_path: String,
    pub(crate) anchor: String,
}

impl RelImport {
    pub(crate) fn render(&self, indent: &str) -> String {
        let dots = ".".repeat(self.depth);
        if self.from_path.is_empty() {
            format!(
                "{indent}from {dots} import {anchor}\n",
                anchor = self.anchor
            )
        } else {
            format!(
                "{indent}from {dots}{path} import {anchor}\n",
                path = self.from_path,
                anchor = self.anchor,
            )
        }
    }
}

#[derive(Default)]
struct RootImportSets {
    segments: BTreeSet<String>,
    root_names: BTreeSet<String>,
    rel: BTreeSet<RelImport>,
}

impl RootImportSets {
    fn into_imports(self) -> RootImports {
        RootImports {
            segments: self.segments.into_iter().collect(),
            root_names: self.root_names.into_iter().collect(),
        }
    }
    fn into_rel(self) -> Vec<RelImport> {
        self.rel.into_iter().collect()
    }
}

#[derive(Default)]
struct ProtocolCallables {
    host_optional: IndexMap<Ty, String>,
    /// Callables that BAML makes. One whose signature has a type variable is
    /// not here: its Protocol would be one class for every binding of the
    /// variable, so it stays a `typing.Callable` written where it is used,
    /// in the scope that binds the variable. Each with the prefix of its
    /// first site, which names its Protocol.
    baml_made: IndexMap<Ty, String>,
}

impl ProtocolCallables {
    /// Collect from `ty`, where `side` makes its values. The parameters of a
    /// callable are made by the other side. Children are visited before the
    /// enclosing callable so nested callables get earlier names.
    fn collect(&mut self, ty: &Ty, side: crate::translate_ty::CallableSide, base: &str) {
        use crate::translate_ty::CallableSide;
        match ty {
            Ty::List(inner) => self.collect(inner, side, base),
            Ty::Map { key, value, .. } => {
                self.collect(key, side, base);
                self.collect(value, side, base);
            }
            Ty::Union(items) | Ty::Tuple(items) => {
                for item in items {
                    self.collect(item, side, base);
                }
            }
            Ty::Class(_, args) => {
                for a in args {
                    self.collect(a, side, base);
                }
            }
            Ty::Function { params, ret, .. } => {
                for p in params {
                    self.collect(&p.ty, side.of_params(), base);
                }
                self.collect(ret, side, base);
                match side {
                    CallableSide::Host => {
                        let has_optional = params.iter().any(|p| {
                            p.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional
                        });
                        if has_optional {
                            self.host_optional
                                .entry(ty.clone())
                                .or_insert_with(|| base.to_string());
                        }
                    }
                    CallableSide::Baml => {
                        let generic = params.iter().any(|p| mentions_type_var(&p.ty))
                            || mentions_type_var(ret);
                        if !generic {
                            self.baml_made
                                .entry(ty.clone())
                                .or_insert_with(|| base.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn ty_uses_baml_pyhandle(ty: &Ty, names: Option<&PythonNames>) -> bool {
    let recurse = |ty: &Ty| ty_uses_baml_pyhandle(ty, names);
    match ty {
        Ty::List(inner) => recurse(inner),
        Ty::Map { key, value, .. } => recurse(key) || recurse(value),
        Ty::Union(items) | Ty::Tuple(items) => items.iter().any(recurse),
        Ty::Class(name, args) => {
            crate::translate_ty::is_host_value(name, names) || args.iter().any(recurse)
        }
        Ty::Interface(_, generics, associated_types) => {
            generics.iter().any(recurse) || associated_types.iter().any(|(_, ty)| recurse(ty))
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => params.iter().any(|param| recurse(&param.ty)) || recurse(ret) || recurse(throws),
        Ty::Future(value, error) => recurse(value) || recurse(error),
        _ => false,
    }
}

fn mentions_type_var(ty: &Ty) -> bool {
    match ty {
        Ty::TypeVar(_) => true,
        Ty::List(inner) => mentions_type_var(inner),
        Ty::Map { key, value, .. } => mentions_type_var(key) || mentions_type_var(value),
        Ty::Union(items) | Ty::Tuple(items) => items.iter().any(mentions_type_var),
        Ty::Class(_, args) => args.iter().any(mentions_type_var),
        Ty::Interface(_, generics, associated_types) => {
            generics.iter().any(mentions_type_var)
                || associated_types.iter().any(|(_, ty)| mentions_type_var(ty))
        }
        Ty::Function { params, ret, .. } => {
            params.iter().any(|param| mentions_type_var(&param.ty)) || mentions_type_var(ret)
        }
        Ty::Future(value, error) => mentions_type_var(value) || mentions_type_var(error),
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Never
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::Media(_)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::TypeAlias(_)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst => false,
    }
}

fn collect_root_imports(
    ty: &Ty,
    current: &LeafPath,
    out: &mut RootImportSets,
    names: Option<&PythonNames>,
) {
    match ty {
        Ty::Class(name, _) if crate::translate_ty::is_host_value(name, names) => {}
        Ty::Class(name, args) => {
            record_name_routing(name, current, out, names);
            for a in args {
                collect_root_imports(a, current, out, names);
            }
        }
        Ty::Enum(name) | Ty::EnumVariant(name, _) | Ty::TypeAlias(name) => {
            record_name_routing(name, current, out, names);
        }
        Ty::List(inner) => collect_root_imports(inner, current, out, names),
        Ty::Map { key, value, .. } => {
            collect_root_imports(key, current, out, names);
            collect_root_imports(value, current, out, names);
        }
        Ty::Union(items) | Ty::Tuple(items) => {
            for item in items {
                collect_root_imports(item, current, out, names);
            }
        }
        Ty::Function { params, ret, .. } => {
            for p in params {
                collect_root_imports(&p.ty, current, out, names);
            }
            collect_root_imports(ret, current, out, names);
        }
        Ty::Media(..) => {
            let target: &[&str] = &["baml", "media"];
            let target_eq = current.segments.len() == target.len()
                && current
                    .segments
                    .iter()
                    .zip(target.iter())
                    .all(|(a, b)| a.as_str() == *b);
            if target_eq {
                return;
            }
            out.segments.insert("baml".to_string());
            out.rel.insert(RelImport {
                depth: current.segments.len() + 1,
                from_path: String::new(),
                anchor: "baml".to_string(),
            });
        }
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Uint8Array
        | Ty::TypeVar(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Never
        | Ty::Interface(..)
        | Ty::Future(..) => {}
    }
}

fn record_name_routing(
    name: &baml_sdkgen_types::Name,
    current: &LeafPath,
    out: &mut RootImportSets,
    names: Option<&PythonNames>,
) {
    let routed = names.map_or_else(|| route(name), |names| names.route(name));
    if routed == *current {
        return;
    }
    if routed.segments.is_empty() {
        if !current.segments.is_empty() {
            let projected = names.map_or_else(
                || name.name().to_string(),
                |names| names.symbol(name).into_owned(),
            );
            out.root_names.insert(projected.clone());
            out.rel.insert(RelImport {
                depth: current.segments.len() + 1,
                from_path: String::new(),
                anchor: projected,
            });
        }
    } else {
        out.segments.insert(routed.segments[0].clone());
        out.rel.insert(RelImport {
            depth: current.segments.len() + 1,
            from_path: String::new(),
            anchor: routed.segments[0].clone(),
        });
    }
}

pub(crate) fn group_and_sort_with_names(
    triples: Vec<(LeafPath, EmittedSymbol, SortKey)>,
    names: &Rc<PythonNames>,
) -> BTreeMap<LeafPath, LeafBody> {
    group_and_sort_inner(triples, Some(names))
}

fn group_and_sort_inner(
    triples: Vec<(LeafPath, EmittedSymbol, SortKey)>,
    names: Option<&Rc<PythonNames>>,
) -> BTreeMap<LeafPath, LeafBody> {
    let mut buckets: BTreeMap<LeafPath, Vec<(EmittedSymbol, SortKey)>> = BTreeMap::new();
    for (leaf, sym, key) in triples {
        buckets.entry(leaf).or_default().push((sym, key));
    }

    let mut out: BTreeMap<LeafPath, LeafBody> = BTreeMap::new();
    for (leaf, mut pairs) in buckets {
        pairs.sort_by(|a, b| a.1.cmp(&b.1));

        let mut recursive_aliases = Vec::new();
        let mut other_symbols = Vec::new();
        let mut non_recursive_aliases = Vec::new();
        for pair in pairs {
            match &pair.0 {
                EmittedSymbol::TypeAlias(a) if a.recursive => recursive_aliases.push(pair),
                EmittedSymbol::TypeAlias(_) => non_recursive_aliases.push(pair),
                _ => other_symbols.push(pair),
            }
        }

        let mut symbols = Vec::with_capacity(
            recursive_aliases.len() + other_symbols.len() + non_recursive_aliases.len(),
        );
        let (hoisted_aliases, trailing_aliases) =
            split_hoistable_aliases(&leaf, non_recursive_aliases);
        symbols.extend(sort_aliases(recursive_aliases));
        symbols.extend(sort_aliases(hoisted_aliases));
        symbols.extend(other_symbols);
        symbols.extend(sort_aliases(trailing_aliases));
        out.insert(
            leaf.clone(),
            LeafBody {
                leaf,
                symbols,
                names: names.cloned(),
                native: None,
            },
        );
    }
    out
}

type SortedSymbol = (EmittedSymbol, SortKey);

/// Split the leaf's non-recursive aliases into the ones safe to emit
/// ABOVE the classes and the ones that must stay below them.
///
/// An alias is hoistable when every name its RHS mentions routes to a
/// leaf under a DIFFERENT top-level package than this leaf — plus
/// same-leaf aliases that are themselves hoistable. Anything naming this
/// leaf's own package (a same-leaf class, or a sibling leaf like
/// `ai.clients` from `ai`) can trigger an import that re-enters this
/// still-executing module, so it stays below the classes exactly as
/// before. The SDK root package (`LeafPath` with no segments) is never
/// hoisted across: every leaf imports root names eagerly.
fn split_hoistable_aliases(
    leaf: &LeafPath,
    aliases: Vec<SortedSymbol>,
) -> (Vec<SortedSymbol>, Vec<SortedSymbol>) {
    let alias_indices: BTreeMap<baml_sdkgen_types::Name, usize> = aliases
        .iter()
        .enumerate()
        .map(|(index, (symbol, _))| match symbol {
            EmittedSymbol::TypeAlias(alias) => (alias.source.clone(), index),
            _ => unreachable!("only type aliases are passed here"),
        })
        .collect();

    let mut hoistable = vec![true; aliases.len()];
    let mut same_leaf_deps: Vec<Vec<usize>> = vec![Vec::new(); aliases.len()];
    for (index, (symbol, _)) in aliases.iter().enumerate() {
        let EmittedSymbol::TypeAlias(alias) = symbol else {
            unreachable!("only type aliases are passed here");
        };
        let mut referenced = Vec::new();
        collect_ty_names(&alias.resolves_to, &mut referenced);
        for name in referenced {
            if let Some(dependency) = alias_indices.get(&name) {
                if *dependency != index {
                    same_leaf_deps[index].push(*dependency);
                }
            } else if !routes_outside_package(leaf, &name) {
                hoistable[index] = false;
            }
        }
    }

    loop {
        let mut changed = false;
        for index in 0..aliases.len() {
            if hoistable[index] && same_leaf_deps[index].iter().any(|dep| !hoistable[*dep]) {
                hoistable[index] = false;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut hoisted = Vec::new();
    let mut trailing = Vec::new();
    for (index, pair) in aliases.into_iter().enumerate() {
        if hoistable[index] {
            hoisted.push(pair);
        } else {
            trailing.push(pair);
        }
    }
    (hoisted, trailing)
}

pub(crate) fn routes_outside_package(leaf: &LeafPath, name: &baml_sdkgen_types::Name) -> bool {
    match (leaf.segments.first(), route(name).segments.first()) {
        (Some(current), Some(other)) => current != other,
        _ => false,
    }
}

fn collect_ty_names(ty: &Ty, out: &mut Vec<baml_sdkgen_types::Name>) {
    ty.visit_heads(&mut |name| out.push(name.clone()));
}

fn sort_aliases(aliases: Vec<(EmittedSymbol, SortKey)>) -> Vec<(EmittedSymbol, SortKey)> {
    let alias_indices: BTreeMap<baml_sdkgen_types::Name, usize> = aliases
        .iter()
        .enumerate()
        .map(|(index, (symbol, _))| match symbol {
            EmittedSymbol::TypeAlias(alias) => (alias.source.clone(), index),
            _ => unreachable!("only type aliases are passed here"),
        })
        .collect();

    let mut dependencies = vec![BTreeSet::new(); aliases.len()];
    for (index, (symbol, _)) in aliases.iter().enumerate() {
        let EmittedSymbol::TypeAlias(alias) = symbol else {
            unreachable!("only type aliases are passed here");
        };
        collect_alias_dependencies(&alias.resolves_to, &alias_indices, &mut dependencies[index]);
        dependencies[index].remove(&index);
    }

    let mut in_degree: Vec<usize> = dependencies.iter().map(BTreeSet::len).collect();
    let mut dependents = vec![Vec::new(); aliases.len()];
    for (dependent, required) in dependencies.iter().enumerate() {
        for dependency in required {
            dependents[*dependency].push(dependent);
        }
    }

    let mut ready: BTreeSet<usize> = in_degree
        .iter()
        .enumerate()
        .filter_map(|(index, degree)| (*degree == 0).then_some(index))
        .collect();
    let mut order = Vec::with_capacity(aliases.len());
    while let Some(index) = ready.iter().next().copied() {
        ready.remove(&index);
        order.push(index);
        for dependent in &dependents[index] {
            in_degree[*dependent] -= 1;
            if in_degree[*dependent] == 0 {
                ready.insert(*dependent);
            }
        }
    }

    if order.len() != aliases.len() {
        order.extend(
            in_degree
                .iter()
                .enumerate()
                .filter_map(|(index, degree)| (*degree != 0).then_some(index)),
        );
    }

    let mut aliases: Vec<Option<(EmittedSymbol, SortKey)>> =
        aliases.into_iter().map(Some).collect();
    order
        .into_iter()
        .map(|index| aliases[index].take().expect("alias index is unique"))
        .collect()
}

fn collect_alias_dependencies(
    ty: &Ty,
    alias_indices: &BTreeMap<baml_sdkgen_types::Name, usize>,
    out: &mut BTreeSet<usize>,
) {
    match ty {
        Ty::TypeAlias(name) => {
            if let Some(index) = alias_indices.get(name) {
                out.insert(*index);
            }
        }
        Ty::Class(_, arguments) => {
            for argument in arguments {
                collect_alias_dependencies(argument, alias_indices, out);
            }
        }
        Ty::List(inner) => collect_alias_dependencies(inner, alias_indices, out),
        Ty::Map { key, value, .. } => {
            collect_alias_dependencies(key, alias_indices, out);
            collect_alias_dependencies(value, alias_indices, out);
        }
        Ty::Union(members) | Ty::Tuple(members) => {
            for member in members {
                collect_alias_dependencies(member, alias_indices, out);
            }
        }
        Ty::Function { params, ret, .. } => {
            for param in params {
                collect_alias_dependencies(&param.ty, alias_indices, out);
            }
            collect_alias_dependencies(ret, alias_indices, out);
        }
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Uint8Array
        | Ty::Media(..)
        | Ty::Enum(..)
        | Ty::EnumVariant(..)
        | Ty::TypeVar(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Never
        | Ty::Interface(..)
        | Ty::Future(..) => {}
    }
}

fn render_class_bases(c: &crate::emit::class::PyClass) -> String {
    let base = match c.body {
        PyClassBody::Fields(_) => "pydantic.BaseModel",
        PyClassBody::Opaque => "_BamlOpaque",
    };
    if c.generic_params.is_empty() {
        base.to_string()
    } else {
        format!("{base}, typing.Generic[{}]", c.generic_params.join(", "))
    }
}

pub(crate) fn py_runtime_module(
    runtime: &RuntimeImport,
    depth: usize,
    submodule: Option<&str>,
) -> String {
    match runtime {
        RuntimeImport::Package(pkg) => match submodule {
            Some(sub) => format!("{pkg}.{sub}"),
            None => pkg.clone(),
        },
        RuntimeImport::RelativeFromRoot(_) => runtime.py_specifier(depth),
    }
}

fn leaf_runtime_import(is_native: bool) -> RuntimeImport {
    if is_native {
        RuntimeImport::RelativeFromRoot("_baml_native".to_string())
    } else {
        RuntimeImport::Package("baml_bridge".to_string())
    }
}

fn media_reexport_rust_name(
    c: &crate::emit::class::PyClass,
) -> Option<(Option<&'static str>, &'static str)> {
    match c.source.to_string().as_str() {
        "baml.media.Image" => Some((Some("baml_py"), "BamlImage")),
        "baml.media.Video" => Some((Some("baml_py"), "BamlVideo")),
        "baml.media.Audio" => Some((Some("baml_py"), "BamlAudio")),
        "baml.media.Pdf" => Some((Some("baml_py"), "BamlPdf")),
        AI_FUNCTION_SPEC => Some((None, "BamlFunctionSpec")),
        AI_STREAM_STREAM => Some((None, "BamlStream")),
        "reflect.Type" => Some((Some("reflect"), "Type")),
        _ => None,
    }
}

fn is_media_reexport(s: &EmittedSymbol) -> bool {
    match s {
        EmittedSymbol::Class(c) => media_reexport_rust_name(c).is_some(),
        _ => false,
    }
}

fn is_function_spec_reexport(s: &EmittedSymbol) -> bool {
    matches!(s, EmittedSymbol::Class(c) if c.source.to_string() == AI_FUNCTION_SPEC)
}

#[derive(askama::Template)]
#[template(
    source = r#"class {{ py_name }}({{ bases }}):
{%- if let Some(doc) = docstring %}
    {{ doc }}
{%- endif %}
{%- if model %}
    model_config = pydantic.ConfigDict(
        arbitrary_types_allowed=True,
        extra="ignore",
        populate_by_name=True,
    )
{%- else %}
    __slots__ = ()
{%- endif %}
{%- for prop in properties %}
    {{ prop.name }}: {{ prop.ty_py }}{{ prop.default_expr }}
{%- endfor %}
{%- if !static_methods.is_empty() %}

{%- for m in static_methods %}
{%- if !loop.first && !m.tight_to_prev %}

{%- endif %}
{{ m.line }}
{%- endfor %}
{%- endif %}
{%- if !instance_methods.is_empty() %}

{%- for m in instance_methods %}
{%- if !loop.first && !m.tight_to_prev %}

{%- endif %}
{{ m.line }}
{%- endfor %}
{%- endif %}"#,
    ext = "py.j2",
    escape = "none"
)]
struct ClassBodyPy {
    py_name: String,
    bases: String,
    model: bool,
    docstring: Option<String>,
    properties: Vec<ClassPropertyView>,
    static_methods: Vec<MethodLineView>,
    instance_methods: Vec<MethodLineView>,
}

struct ClassPropertyView {
    name: String,
    ty_py: String,
    default_expr: String,
}

fn render_field_default(prop: &crate::emit::class::PyClassProperty) -> String {
    if prop.name != prop.wire_name {
        if prop.nullable {
            format!(
                " = pydantic.Field(default=None, alias={})",
                py_string(&prop.wire_name)
            )
        } else {
            format!(" = pydantic.Field(alias={})", py_string(&prop.wire_name))
        }
    } else if prop.nullable {
        " = None".to_string()
    } else {
        String::new()
    }
}

struct MethodLineView {
    line: String,
    tight_to_prev: bool,
}

// BAML forbids empty enums at parse time, so the `pass` branch below
// is purely defensive — emitted only if the IR somehow produces one.
#[derive(askama::Template)]
#[template(
    source = r#"class {{ py_name }}(str, enum.Enum):
{%- if let Some(doc) = docstring %}
    {{ doc }}
{%- endif %}
{%- if variants.is_empty() %}
    pass
{%- else %}
{%- for v in variants %}
    {{ v.ident }} = {{ v.value }}
{%- endfor %}
{%- endif %}"#,
    ext = "py.j2",
    escape = "none"
)]
struct EnumBodyPy {
    py_name: String,
    docstring: Option<String>,
    variants: Vec<EnumVariantView>,
}

struct EnumVariantView {
    ident: String,
    value: String,
}

#[derive(askama::Template)]
#[template(
    source = "{{ py_name }}: typing.TypeAlias = {{ rhs }}",
    ext = "py.j2",
    escape = "none"
)]
struct TypeAliasPy {
    py_name: String,
    rhs: String,
}

#[derive(askama::Template)]
#[template(
    source = "{{ py_name }} = typing_extensions.TypeAliasType(\"{{ py_name }}\", {{ rhs }})",
    ext = "py.j2",
    escape = "none"
)]
struct TypeAliasTypePy {
    py_name: String,
    rhs: String,
}

fn build_method_line_views(
    methods: &[PyMethodBinding],
    class_py_name: &str,
    class_wire_generic_params: &[String],
    native: Option<&crate::native::NativeCtx>,
) -> Vec<MethodLineView> {
    let mut out = Vec::with_capacity(methods.len());
    let mut prev_root: Option<&str> = None;
    for m in methods {
        let root = m.baml_fqn.as_str();
        let tight_to_prev = match prev_root {
            None => true,
            Some(p) => p == root,
        };
        out.push(MethodLineView {
            line: native
                .and_then(|ctx| crate::native::render_method(m, ctx))
                .unwrap_or_else(|| {
                    render_method_binding(
                        m,
                        class_py_name,
                        class_wire_generic_params,
                        native.is_some(),
                    )
                }),
            tight_to_prev,
        });
        prev_root = Some(root);
    }
    out
}

fn render_views_py(
    out: &mut String,
    c: &crate::emit::class::PyClass,
    native: Option<&crate::native::NativeCtx>,
) {
    if c.views.is_empty() {
        return;
    }
    let _ = write!(
        out,
        "\n    def upcast(self, interface):\n        \"\"\"This object through `interface`, one of the interfaces its class\n        implements (BAML's `upcast<Interface>()`); a generic interface with its\n        arguments as BAML writes them: `Into[\"string\"]`.\"\"\"\n        return _baml_rt.upcast(self, interface, {{\n"
    );
    for v in &c.views {
        let mut args = String::new();
        for a in &v.args {
            let _ = write!(args, "{}, ", py_string(a));
        }
        let _ = writeln!(
            out,
            "            ({}, ({args})): {},",
            py_string(&v.interface_key),
            v.py_name
        );
    }
    out.push_str("        })\n");
    for v in &c.views {
        let _ = write!(
            out,
            "\n\nclass {}(_baml_rt.View):\n    \"\"\"`{}` through `{}`.\"\"\"\n    __slots__ = ()\n",
            v.py_name, c.py_name, v.interface_text
        );
        for m in build_method_line_views(&v.static_methods, &v.py_name, &[], native) {
            let _ = writeln!(out, "{}", m.line);
        }
        for m in build_method_line_views(&v.instance_methods, &v.py_name, &[], native) {
            // The view is not the receiver: the instance it holds is.
            let line = match m.line.split_once(" = ") {
                Some((lhs, rhs)) => format!("{lhs} = _baml_rt.on_target({rhs})"),
                None => m.line,
            };
            let _ = writeln!(out, "{line}");
        }
    }
}

fn render_views_pyi(out: &mut String, c: &crate::emit::class::PyClass, ctx: &TranslateCtx) {
    use askama::Template;
    if c.views.is_empty() {
        return;
    }
    let params = if c.generic_params.is_empty() {
        String::new()
    } else {
        format!("[{}]", c.generic_params.join(", "))
    };
    let mut has_specific = false;
    for v in c.views.iter().filter(|v| v.args.is_empty()) {
        has_specific = true;
        let token = translate_ty(&Ty::Class(v.interface.clone(), Vec::new().into()), ctx);
        let _ = write!(
            out,
            "\n    @typing.overload\n    def upcast(self, interface: type[{token}]) -> {}{params}: ...",
            v.py_name
        );
    }
    if has_specific {
        out.push_str(
            "\n    @typing.overload\n    def upcast(self, interface: typing.Any) -> typing.Any: ...\n",
        );
    } else {
        out.push_str("\n    def upcast(self, interface: typing.Any) -> typing.Any: ...\n");
    }
    for v in &c.views {
        let bases = if c.generic_params.is_empty() {
            "_BamlView".to_string()
        } else {
            format!("_BamlView, typing.Generic{params}")
        };
        let body = ClassBodyPyi {
            py_name: v.py_name.clone(),
            bases,
            properties: Vec::new(),
            static_methods: build_method_block_views(&v.static_methods, ctx),
            instance_methods: build_method_block_views(&v.instance_methods, ctx),
        }
        .render()
        .expect("view class template should always render");
        let _ = write!(out, "\n\n{body}\n");
    }
}

fn render_symbol(
    s: &EmittedSymbol,
    leaf: &LeafPath,
    names: Option<Rc<PythonNames>>,
    native: Option<&crate::native::NativeCtx>,
    leaf_used: &mut std::collections::HashSet<String>,
) -> String {
    use askama::Template;
    let ctx = TranslateCtx {
        current_leaf: leaf.clone(),
        self_ref: None,
        defer_name_refs: false,
        // Runtime `.py`: callback Protocols are stub-only, so optional-arg
        // callables widen to `typing.Callable[..., R]` here.
        callback_protocols: None,
        returned_protocols: None,
        type_stream_accessors: true,
        include_stream_done: false,
        names: names.clone(),
        type_var_names: BTreeMap::new(),
    };

    match s {
        EmittedSymbol::Class(c) => {
            let class_ctx = TranslateCtx {
                type_var_names: c.type_var_names.clone(),
                ..ctx
            };
            if let Some((submodule, rust_name)) = media_reexport_rust_name(c) {
                let runtime = leaf_runtime_import(native.is_some());
                let module = py_runtime_module(&runtime, leaf.segments.len(), submodule);
                return format!(
                    "from {module} import {rust_name} as {py_name}\n",
                    py_name = c.py_name,
                );
            }
            let properties = c
                .properties()
                .iter()
                .map(|prop| ClassPropertyView {
                    name: prop.name.clone(),
                    ty_py: translate_ty(&prop.ty, &class_ctx),
                    default_expr: render_field_default(prop),
                })
                .collect();
            let attrs: Vec<(String, Option<String>)> = c
                .properties()
                .iter()
                .map(|p| (p.name.clone(), p.docstring.clone()))
                .collect();
            let docstring = crate::utils::format_class_docstring(
                c.docstring.as_deref(),
                &attrs,
                "Attributes",
                "    ",
            );
            let mut out = ClassBodyPy {
                py_name: c.py_name.clone(),
                bases: render_class_bases(c),
                model: match c.body {
                    PyClassBody::Fields(_) => true,
                    PyClassBody::Opaque => false,
                },
                docstring,
                properties,
                static_methods: build_method_line_views(
                    &c.static_methods,
                    &c.py_name,
                    &c.wire_generic_params,
                    native,
                ),
                instance_methods: build_method_line_views(
                    &c.instance_methods,
                    &c.py_name,
                    &c.wire_generic_params,
                    native,
                ),
            }
            .render()
            .expect("class_body template should always render");
            out.push('\n');
            render_views_py(&mut out, c, native);
            out
        }
        EmittedSymbol::Enum(e) => {
            let variants = e
                .variants
                .iter()
                .map(|v| EnumVariantView {
                    ident: v.ident.clone(),
                    value: py_string(&v.value),
                })
                .collect();
            let members: Vec<(String, Option<String>)> = e
                .variants
                .iter()
                .map(|v| (v.ident.clone(), v.docstring.clone()))
                .collect();
            let docstring = crate::utils::format_class_docstring(
                e.docstring.as_deref(),
                &members,
                "Members",
                "    ",
            );
            let mut out = EnumBodyPy {
                py_name: e.py_name.clone(),
                docstring,
                variants,
            }
            .render()
            .expect("enum_body template should always render");
            out.push('\n');
            out
        }
        EmittedSymbol::TypeAlias(a) => {
            let mut out = render_type_alias(a, leaf, true, false, names);
            out.push('\n');
            out
        }
        EmittedSymbol::Function(f) => {
            let mut out =
                match native.and_then(|ctx| crate::native::render_function(f, ctx, leaf_used)) {
                    Some(body) => body,
                    None => {
                        let mut line = render_factory_binding(f);
                        line.push('\n');
                        line
                    }
                };
            if !f.raises_names.is_empty() {
                if let Some(text) =
                    crate::utils::build_function_docstring(f.docstring.as_deref(), &f.raises_names)
                {
                    let triple = crate::utils::format_docstring(&text, "");
                    out.push_str(&f.py_name);
                    out.push_str(".__doc__ = ");
                    out.push_str(&triple);
                    out.push('\n');
                }
            }
            out
        }
    }
}

fn render_type_alias(
    a: &crate::emit::type_alias::PyTypeAlias,
    leaf: &LeafPath,
    type_stream_accessors: bool,
    include_stream_done: bool,
    names: Option<Rc<PythonNames>>,
) -> String {
    use askama::Template;

    if a.source.package().as_str() == "baml"
        && a.source.namespace().len() == 1
        && a.source.namespace()[0].as_str() == "json"
        && a.source.name().as_str() == "json"
    {
        let py_name = &a.py_name;
        return format!("{py_name}: typing.TypeAlias = typing.Any\n");
    }

    let ctx = TranslateCtx {
        current_leaf: leaf.clone(),
        self_ref: if a.recursive {
            Some(SelfRef {
                routed_leaf: leaf.clone(),
                bare_name: a.py_name.clone(),
            })
        } else {
            None
        },
        defer_name_refs: a.recursive,
        // Alias bodies are shared between `.py` and `.pyi`; a callable alias
        // with optional params widens to `typing.Callable[..., R]` rather than
        // referencing a stub-only Protocol.
        callback_protocols: None,
        returned_protocols: None,
        type_stream_accessors,
        include_stream_done,
        names,
        type_var_names: BTreeMap::new(),
    };
    let rhs = translate_ty(&a.resolves_to, &ctx);
    if a.recursive {
        TypeAliasTypePy {
            py_name: a.py_name.clone(),
            rhs,
        }
        .render()
        .expect("type_alias_type template should always render")
    } else {
        TypeAliasPy {
            py_name: a.py_name.clone(),
            rhs,
        }
        .render()
        .expect("type_alias template should always render")
    }
}

fn render_factory_binding(f: &crate::emit::function::PyFunction) -> String {
    // 5 = len("_sync"): async LHS aligns with sync sibling's `=`
    // without inspecting the sibling. Mode literal padded so
    // `[<params>]` starts at the same column for both modes.
    let (lhs_pad, mode_str) = match f.mode {
        SyncAsync::Async => ("     ", "\"async\","),
        SyncAsync::Sync => ("", "\"sync\", "),
    };
    let (required_params, optional_params) = split_param_names(&f.param_names, &f.arg_defaults, 0);
    let required_params = render_param_list(&required_params);
    let optional_params = optional_param_list_arg(&optional_params);
    let param_aliases = f
        .param_names
        .iter()
        .zip(&f.wire_param_names)
        .filter(|(host, wire)| host != wire)
        .map(|(host, wire)| (host.clone(), wire.clone()))
        .collect::<Vec<_>>();
    let param_aliases = render_param_aliases(&param_aliases);
    let projection = String::new();
    let binding_metadata = render_binding_metadata(&f.py_name, &f.py_name);
    let generic_kwargs = render_generic_kwargs(&f.wire_generic_params, &[]);
    format!(
        "{name}{lhs_pad} = _define_function({fqn}, {mode_str} {required_params}{optional_params}{param_aliases}{projection}{binding_metadata}{generic_kwargs})",
        name = f.py_name,
        fqn = py_string(&f.baml_fqn),
    )
}

fn render_method_binding(
    m: &PyMethodBinding,
    class_py_name: &str,
    class_wire_generic_params: &[String],
    native: bool,
) -> String {
    let (lhs_pad, mode_str) = match m.mode {
        SyncAsync::Async => ("     ", "\"async\","),
        SyncAsync::Sync => ("", "\"sync\", "),
    };
    let required_params = m.runtime_required_names();
    let optional_params = m.optional_names();
    let required_params = render_param_list(&required_params);
    let optional_params = optional_param_list_arg(&optional_params);
    let param_aliases = render_param_aliases(&m.param_aliases());
    let projection = String::new();
    let binding_metadata =
        render_binding_metadata(&m.py_name, &format!("{class_py_name}.{}", m.py_name));
    let class_type_params: &[String] = match m.kind {
        MethodKind::Instance => class_wire_generic_params,
        MethodKind::Static if native => class_wire_generic_params,
        MethodKind::Static => &[],
    };
    let generic_kwargs = render_generic_kwargs(&m.wire_generic_params, class_type_params);
    let inner = format!(
        "_define_function({fqn}, {mode_str} {required_params}{optional_params}{param_aliases}{projection}{binding_metadata}{generic_kwargs})",
        fqn = py_string(&m.baml_fqn),
    );
    // `staticmethod(...)` wrap stops Python's descriptor protocol from
    // injecting the class as positional arg 0. Instance methods use
    // the descriptor protocol and don't need a wrap.
    let rhs = match m.kind {
        MethodKind::Static => format!("staticmethod({inner})"),
        MethodKind::Instance => inner,
    };
    format!("    {name}{lhs_pad} = {rhs}", name = m.py_name)
}

fn render_param_list(names: &[String]) -> String {
    if names.is_empty() {
        return "[]".to_string();
    }
    let mut s = String::from("[");
    for (i, n) in names.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&py_string(n));
    }
    s.push(']');
    s
}

fn optional_param_list_arg(names: &[String]) -> String {
    if names.is_empty() {
        String::new()
    } else {
        format!(", {}", render_param_list(names))
    }
}

fn render_param_aliases(aliases: &[(String, String)]) -> String {
    if aliases.is_empty() {
        return String::new();
    }
    let entries = aliases
        .iter()
        .map(|(host, wire)| format!("{}: {}", py_string(host), py_string(wire)))
        .collect::<Vec<_>>()
        .join(", ");
    format!(", param_aliases={{{entries}}}")
}

fn render_binding_metadata(name: &str, qualname: &str) -> String {
    format!(
        ", binding_name={}, binding_qualname={}, binding_module=__name__",
        py_string(name),
        py_string(qualname),
    )
}

fn render_generic_kwargs(type_params: &[String], class_type_params: &[String]) -> String {
    let mut s = String::new();
    if !type_params.is_empty() {
        write!(s, ", type_params={}", render_param_list(type_params)).unwrap();
    }
    if !class_type_params.is_empty() {
        write!(
            s,
            ", class_type_params={}",
            render_param_list(class_type_params)
        )
        .unwrap();
    }
    s
}

fn split_param_names(
    names: &[String],
    arg_defaults: &[Option<FunctionArgumentDefault>],
    receiver_count: usize,
) -> (Vec<String>, Vec<String>) {
    let required = required_positional_count(arg_defaults, receiver_count);
    (names[..required].to_vec(), names[required..].to_vec())
}

fn required_positional_count(
    arg_defaults: &[Option<FunctionArgumentDefault>],
    receiver_count: usize,
) -> usize {
    receiver_count
        + arg_defaults
            .iter()
            .take_while(|default| default.is_none())
            .count()
}

/// Leaf body: imports + symbol bodies + `__all__`. Empty string when
/// the leaf has no symbols.
///
/// ```text
/// [blank]
/// import enum     (if any PyEnum)
/// import typing   (if any PyClass or PyTypeAlias)
/// import pydantic (if any PyClass)
/// [blank × 2]
/// <symbol body>
/// [blank × 2 between top-level groups; 0 between function fan-out siblings]
/// <symbol body>
/// [blank × 2]
/// __all__ = [
///     "X",
///     ...
/// ]
/// ```
pub(crate) fn render_leaf_body(body: &LeafBody, callable_child_names: &BTreeSet<String>) -> String {
    if body.is_empty() {
        return String::new();
    }

    let mut out = String::new();

    let mut stdlibs = body.stdlib_imports();
    if !callable_child_names.is_empty() && !stdlibs.contains(&"importlib") {
        stdlibs.push("importlib");
    }
    let root_imports = body.root_imports_py();
    let root_segments = &root_imports.segments;
    let root_names = &root_imports.root_names;
    // The root-import block uses `typing.TYPE_CHECKING`, so even a
    // function-only leaf with a root-routed parameter still needs
    // `typing`. Append (not insert) — "typing" sorts after "enum".
    if (!root_segments.is_empty() || !root_names.is_empty()) && !stdlibs.contains(&"typing") {
        stdlibs.push("typing");
    }
    // Generic functions emit `T = typing.TypeVar("T")` lines below; the
    // `Class`/`TypeAlias` rule in `stdlib_imports` doesn't catch the
    // function-only-but-generic case (e.g. stdlib `string.from<T>`).
    if !body.generic_typevars().is_empty() && !stdlibs.contains(&"typing") {
        stdlibs.push("typing");
    }
    let needs_pydantic = body.needs_pydantic();
    let needs_factory = body.needs_define_function();
    let has_stdlib_block = !stdlibs.is_empty() || needs_pydantic;
    if has_stdlib_block {
        out.push('\n');
        for lib in &stdlibs {
            writeln!(out, "import {lib}").unwrap();
        }
        if needs_pydantic {
            out.push_str("import pydantic\n");
        }
    }
    let field_edge = body.field_edge_rel_imports_py();
    let field_edge_set: BTreeSet<RelImport> = field_edge.iter().cloned().collect();
    if !field_edge.is_empty() {
        out.push('\n');
        for r in &field_edge {
            out.push_str(&r.render(""));
        }
    }
    let all_refs = body.all_rel_imports_py();
    let tc_only: Vec<&RelImport> = all_refs
        .iter()
        .filter(|r| !field_edge_set.contains(*r))
        .collect();
    if !tc_only.is_empty() {
        out.push('\n');
        out.push_str("if typing.TYPE_CHECKING:\n");
        for r in &tc_only {
            out.push_str(&r.render("    "));
        }
    }
    let _ = (root_segments, root_names);
    // Factory imports use absolute paths (`baml_bridge` is a
    // separate installed package, not reachable from this SDK tree)
    // with a `_` alias to keep them private to the module.
    //
    // `BamlPyHandle` shares the alias scheme: it's referenced as
    // `_BamlPyHandle` from translate_ty so the local relative `baml`
    // module (the SDK's own `baml.*` namespace) doesn't shadow the
    // installed runtime package.
    let needs_pyhandle = body.needs_baml_pyhandle();
    let mut runtime_imports: Vec<(&'static str, &'static str)> = Vec::new();
    if body.needs_baml_opaque() {
        runtime_imports.push(("BamlOpaque", "_BamlOpaque"));
    }
    if needs_pyhandle {
        runtime_imports.push(("BamlPyHandle", "_BamlPyHandle"));
    }
    if needs_factory {
        runtime_imports.push(("define_function", "_define_function"));
    }
    let runtime = leaf_runtime_import(body.native.is_some());
    let runtime_mod = py_runtime_module(&runtime, body.leaf.segments.len(), None);
    if !runtime_imports.is_empty() {
        out.push('\n');
        if runtime_imports.len() == 1 {
            let (original, alias) = runtime_imports[0];
            writeln!(out, "from {runtime_mod} import {original} as {alias}").unwrap();
        } else {
            writeln!(out, "from {runtime_mod} import (").unwrap();
            for (original, alias) in &runtime_imports {
                writeln!(out, "    {original} as {alias},").unwrap();
            }
            out.push_str(")\n");
        }
    }

    if let Some(ctx) = body.native.as_deref()
        && body.symbols.iter().any(|(s, _)| match s {
            EmittedSymbol::Function(f) => ctx.function_index.contains_key(&f.baml_fqn),
            EmittedSymbol::Class(c) => {
                !c.views.is_empty()
                    || c.static_methods
                        .iter()
                        .chain(&c.instance_methods)
                        .any(|m| ctx.function_index.contains_key(&m.baml_fqn))
            }
            _ => false,
        })
    {
        out.push('\n');
        out.push_str(&crate::native::leaf_imports(body.leaf.segments.len()));
    }

    let is_baml_builtins_root = body.leaf.segments == ["baml"];
    if is_baml_builtins_root {
        out.push('\n');
        writeln!(
            out,
            "from {runtime_mod} import BamlError as BamlError, BamlPanic as BamlPanic, UNSET as UNSET"
        )
        .unwrap();
    }

    let mut leaf_used: std::collections::HashSet<String> = crate::names::LEAF_HELPER_NAMES
        .iter()
        .chain(crate::names::NATIVE_HELPER_NAMES.iter())
        .chain(crate::names::NATIVE_MODULE_NAMES.iter())
        .chain(["init_native", "BamlOptions", "trace", "experimental"].iter())
        .map(|s| (*s).to_string())
        .collect();
    for (sym, _) in &body.symbols {
        leaf_used.insert(sym.py_name().to_string());
        if let EmittedSymbol::Class(c) = sym {
            for v in &c.views {
                leaf_used.insert(v.py_name.clone());
            }
        }
    }

    // Runtime-backed public classes are imports, not declaration bodies. Hoist
    // them with the import block so sibling modules and earlier annotations can
    // resolve exports such as `ai.FunctionSpec` deterministically.
    let runtime_reexports: Vec<_> = body
        .symbols
        .iter()
        .filter(|(symbol, _)| is_media_reexport(symbol))
        .collect();
    if !runtime_reexports.is_empty() {
        out.push('\n');
        for (symbol, _) in runtime_reexports {
            out.push_str(&render_symbol(
                symbol,
                &body.leaf,
                body.names.clone(),
                body.native.as_deref(),
                &mut leaf_used,
            ));
        }
    }

    let typevars = body.generic_typevars();
    if !typevars.is_empty() {
        out.push_str("\n\n");
        for tv in &typevars {
            leaf_used.insert(tv.clone());
            writeln!(out, "{tv} = typing.TypeVar(\"{tv}\")").unwrap();
        }
    }

    out.push_str("\n\n");

    let mut prev: Option<(&SortKey, &EmittedSymbol)> = None;
    for (sym, key) in &body.symbols {
        if is_media_reexport(sym) {
            continue;
        }
        let body_text = render_symbol(
            sym,
            &body.leaf,
            body.names.clone(),
            body.native.as_deref(),
            &mut leaf_used,
        );
        if body_text.is_empty() {
            continue;
        }
        match prev {
            None => {}
            Some((p, prev_sym))
                if p == key
                    && matches!(prev_sym, EmittedSymbol::Function(_))
                    && matches!(sym, EmittedSymbol::Function(_)) => {}
            Some((_, prev_sym)) if is_media_reexport(prev_sym) && is_media_reexport(sym) => {}
            Some(_) => out.push_str("\n\n"),
        }
        out.push_str(&body_text);
        prev = Some((key, sym));
    }

    if !callable_child_names.is_empty() {
        out.push_str("\n\n");
        for (idx, name) in callable_child_names.iter().enumerate() {
            if idx > 0 {
                out.push('\n');
            }
            // Importing the child module rebinds `{name}` on this package to
            // the module, so keep the callable and restore it afterwards.
            // The temps are reserved names (`names::LEAF_HELPER_NAMES`), so
            // no BAML symbol can share them.
            let module_var = "_baml_namespace";
            writeln!(out, "_baml_callable = {name}").unwrap();
            writeln!(
                out,
                "{module_var} = importlib.import_module(\".{name}\", __name__)"
            )
            .unwrap();
            writeln!(out, "{name} = _baml_callable").unwrap();
            writeln!(out, "del _baml_callable").unwrap();
            writeln!(
                out,
                "for _baml_child_name in getattr({module_var}, \"__all__\", ()):"
            )
            .unwrap();
            writeln!(
                out,
                "    setattr({name}, _baml_child_name, getattr({module_var}, _baml_child_name))"
            )
            .unwrap();
            writeln!(out, "del {module_var}").unwrap();
        }
    }

    let mut names = body.all_names();
    if is_baml_builtins_root {
        names.push("BamlError");
        names.push("BamlPanic");
        names.push("UNSET");
    }
    if !names.is_empty() {
        out.push_str("\n\n");
        out.push_str("__all__ = [\n");
        for n in names {
            writeln!(out, "    \"{n}\",").unwrap();
        }
        out.push_str("]\n");
    }

    if out.contains("_BamlStream[") {
        out.insert_str(
            0,
            &format!("\nfrom {runtime_mod} import BamlStream as _BamlStream\n"),
        );
    }

    out
}

#[derive(askama::Template)]
#[template(
    source = r#"class {{ py_name }}({{ bases }}):
{%- if properties.is_empty() && static_methods.is_empty() && instance_methods.is_empty() %}
    ...
{%- endif %}
{%- for prop in properties %}
    {{ prop.name }}: {{ prop.ty_py }}{{ prop.default_expr }}
{%- endfor %}
{%- if !properties.is_empty() && (!static_methods.is_empty() || !instance_methods.is_empty()) %}

{%- endif %}
{%- for m in static_methods %}
{%- if !loop.first && !m.tight_to_prev %}

{%- endif %}
{{ m.block }}
{%- endfor %}
{%- if !static_methods.is_empty() && !instance_methods.is_empty() %}

{%- endif %}
{%- for m in instance_methods %}
{%- if !loop.first && !m.tight_to_prev %}

{%- endif %}
{{ m.block }}
{%- endfor %}"#,
    ext = "py.j2",
    escape = "none"
)]
struct ClassBodyPyi {
    py_name: String,
    bases: String,
    properties: Vec<ClassPropertyView>,
    static_methods: Vec<MethodBlockView>,
    instance_methods: Vec<MethodBlockView>,
}

struct MethodBlockView {
    block: String,
    tight_to_prev: bool,
}

#[derive(Default)]
struct GenericInferencePositions {
    unambiguous_value: BTreeSet<String>,
    closure: BTreeSet<String>,
}

fn walk_generic_inference_positions(
    ty: &Ty,
    in_closure: bool,
    out: &mut GenericInferencePositions,
) {
    match ty {
        Ty::TypeVar(param) => {
            let target = if in_closure {
                &mut out.closure
            } else {
                &mut out.unambiguous_value
            };
            target.insert(param.as_str().to_string());
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                walk_generic_inference_positions(&param.ty, true, out);
            }
            walk_generic_inference_positions(ret, true, out);
            walk_generic_inference_positions(throws, true, out);
        }
        Ty::List(inner) => walk_generic_inference_positions(inner, in_closure, out),
        Ty::Map { key, value, .. } => {
            walk_generic_inference_positions(key, in_closure, out);
            walk_generic_inference_positions(value, in_closure, out);
        }
        Ty::Union(members) => {
            let direct_typevar_count = members
                .iter()
                .filter(|member| matches!(member, Ty::TypeVar(..)))
                .count();
            for member in members {
                // Multiple direct free vars in one value union cannot be split.
                // Do not count that occurrence as an inference source, but keep
                // walking every other occurrence: a separate value argument can
                // still bind the same var before the engine's fallback gate.
                if !in_closure && direct_typevar_count >= 2 && matches!(member, Ty::TypeVar(..)) {
                    continue;
                }
                walk_generic_inference_positions(member, in_closure, out);
            }
        }
        Ty::Class(_, args) | Ty::Tuple(args) => {
            for arg in args {
                walk_generic_inference_positions(arg, in_closure, out);
            }
        }
        Ty::Future(value, error) => {
            walk_generic_inference_positions(value, in_closure, out);
            walk_generic_inference_positions(error, in_closure, out);
        }
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Media(..)
        | Ty::Literal(..)
        | Ty::Interface(..)
        | Ty::Enum(..)
        | Ty::EnumVariant(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::TypeAlias(..)
        | Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Never => {}
    }
}

fn generic_inference_positions<'a>(
    tys: impl IntoIterator<Item = &'a Ty>,
) -> GenericInferencePositions {
    let mut out = GenericInferencePositions::default();
    for ty in tys {
        walk_generic_inference_positions(ty, false, &mut out);
    }
    out
}

/// Whether omitting `_types=` is safe for every own generic parameter.
///
/// This mirrors the host engine's `classify_param_var_positions` rules over all
/// declared parameter types: a non-closure, non-ambiguous value occurrence is
/// inferable from the values a call passes (an omitted defaulted value binds
/// nothing, and the runtime refuses the call until `_types=` names it),
/// while any closure occurrence poisons the var globally. A direct
/// multi-TypeVar union is ambiguous only at that occurrence; another value
/// argument can still bind the same var. Class `TypeVars` are excluded by the
/// caller, which passes only the function or method's own `generic_params`.
fn own_generic_params_inferable<'a>(
    generic_params: &[String],
    tys: impl IntoIterator<Item = &'a Ty>,
) -> bool {
    let positions = generic_inference_positions(tys);
    generic_params.iter().all(|param| {
        positions.unambiguous_value.contains(param) && !positions.closure.contains(param)
    })
}

fn append_types_kwarg(typed_params: &mut String, has_keyword_only_marker: bool, optional: bool) {
    if typed_params.is_empty() {
        typed_params.push_str("*, ");
    } else if has_keyword_only_marker {
        typed_params.push_str(", ");
    } else {
        typed_params.push_str(", *, ");
    }
    if optional {
        typed_params.push_str("_types: dict[str, typing.Any] | None = None");
    } else {
        typed_params.push_str("_types: dict[str, typing.Any]");
    }
}

fn append_baml_kwarg(params: &mut String) {
    if params.is_empty() {
        params.push_str("*, ");
    } else if params.contains("*,") {
        params.push_str(", ");
    } else {
        params.push_str(", *, ");
    }
    params.push_str("_baml: _BamlOptions | None = None");
}

fn render_method_block_pyi(m: &PyMethodBinding, ctx: &TranslateCtx) -> String {
    let mut method_ctx = ctx.clone();
    method_ctx.type_var_names.extend(m.type_var_names.clone());
    let async_kw = if matches!(m.mode, SyncAsync::Async) {
        "async "
    } else {
        ""
    };
    let mut typed_params = render_method_params_pyi(m, &method_ctx);
    if !m.generic_params.is_empty() {
        let inferable = own_generic_params_inferable(
            &m.wire_generic_params,
            m.required_args
                .iter()
                .map(|arg| &arg.ty)
                .chain(m.optional_args.iter().map(|arg| &arg.ty)),
        );
        append_types_kwarg(&mut typed_params, !m.optional_args.is_empty(), inferable);
    }
    append_baml_kwarg(&mut typed_params);
    let ret_py = crate::translate_ty::translate_return_ty(&m.return_ty, &method_ctx);
    let doc = crate::utils::build_function_docstring(m.docstring.as_deref(), &m.raises_names);
    let signature = match doc.as_deref() {
        Some(doc) => {
            let rendered = crate::utils::format_docstring(doc, "        ");
            format!(
                "    {async_kw}def {name}({typed_params}) -> {ret_py}:\n        {rendered}",
                name = m.py_name
            )
        }
        None => format!(
            "    {async_kw}def {name}({typed_params}) -> {ret_py}: ...",
            name = m.py_name
        ),
    };
    match m.kind {
        MethodKind::Static => format!("    @staticmethod\n{signature}"),
        MethodKind::Instance => signature,
    }
}

fn build_method_block_views(
    methods: &[PyMethodBinding],
    ctx: &TranslateCtx,
) -> Vec<MethodBlockView> {
    let mut out = Vec::with_capacity(methods.len());
    let mut prev_root: Option<&str> = None;
    for m in methods {
        let root = m.baml_fqn.as_str();
        let tight_to_prev = match prev_root {
            None => true,
            Some(p) => p == root,
        };
        out.push(MethodBlockView {
            block: render_method_block_pyi(m, ctx),
            tight_to_prev,
        });
        prev_root = Some(root);
    }
    out
}

fn render_symbol_pyi(
    s: &EmittedSymbol,
    leaf: &LeafPath,
    callback_protocols: Option<&std::rc::Rc<IndexMap<Ty, String>>>,
    returned_protocols: Option<&std::rc::Rc<IndexMap<Ty, String>>>,
    names: Option<Rc<PythonNames>>,
    is_native: bool,
) -> String {
    use askama::Template;
    let ctx = TranslateCtx {
        current_leaf: leaf.clone(),
        self_ref: None,
        defer_name_refs: false,
        callback_protocols: callback_protocols.cloned(),
        returned_protocols: returned_protocols.cloned(),
        type_stream_accessors: true,
        include_stream_done: true,
        names: names.clone(),
        type_var_names: BTreeMap::new(),
    };

    match s {
        EmittedSymbol::Class(c) => {
            let class_ctx = TranslateCtx {
                type_var_names: c.type_var_names.clone(),
                ..ctx
            };
            if c.source.to_string() == AI_FUNCTION_SPEC {
                let params = c.generic_params.join(", ");
                return format!(
                    "class {}(_BamlFunctionSpec[{params}], typing.Generic[{params}]): ...\n",
                    c.py_name,
                    params = params,
                );
            }
            if let Some((submodule, rust_name)) = media_reexport_rust_name(c) {
                let module = if rust_name == "BamlStream" {
                    format!("{}_invocation_types", ".".repeat(leaf.segments.len() + 1))
                } else {
                    let runtime = leaf_runtime_import(is_native);
                    py_runtime_module(&runtime, leaf.segments.len(), submodule)
                };
                return format!(
                    "from {module} import {rust_name} as {py_name}\n",
                    py_name = c.py_name,
                );
            }
            let properties = c
                .properties()
                .iter()
                .map(|prop| ClassPropertyView {
                    name: prop.name.clone(),
                    ty_py: translate_ty(&prop.ty, &class_ctx),
                    default_expr: render_field_default(prop),
                })
                .collect();
            let mut out = ClassBodyPyi {
                py_name: c.py_name.clone(),
                bases: render_class_bases(c),
                properties,
                static_methods: build_method_block_views(&c.static_methods, &class_ctx),
                instance_methods: build_method_block_views(&c.instance_methods, &class_ctx),
            }
            .render()
            .expect("class_body.pyi template should always render");
            out.push('\n');
            render_views_pyi(&mut out, c, &class_ctx);
            out
        }
        EmittedSymbol::Enum(e) => {
            let variants = e
                .variants
                .iter()
                .map(|v| EnumVariantView {
                    ident: v.ident.clone(),
                    value: py_string(&v.value),
                })
                .collect();
            let mut out = EnumBodyPy {
                py_name: e.py_name.clone(),
                docstring: None,
                variants,
            }
            .render()
            .expect("enum_body template should always render");
            out.push('\n');
            out
        }
        EmittedSymbol::TypeAlias(a) => {
            let mut out = render_type_alias(a, leaf, true, true, names);
            out.push('\n');
            out
        }
        EmittedSymbol::Function(f) => {
            let function_ctx = TranslateCtx {
                type_var_names: f.type_var_names.clone(),
                ..ctx
            };
            let mut out = render_function_signature_pyi(f, &function_ctx);
            out.push('\n');
            out
        }
    }
}

fn render_method_params_pyi(m: &PyMethodBinding, ctx: &TranslateCtx) -> String {
    match m.kind {
        MethodKind::Static => render_typed_method_arguments(m, ctx),
        MethodKind::Instance => {
            let mut s = String::from("self");
            for arg in &m.required_args {
                s.push_str(", ");
                s.push_str(&render_param_pyi(arg.name.as_str(), &arg.ty, None, ctx));
            }
            if !m.optional_args.is_empty() {
                s.push_str(", *");
            }
            for arg in &m.optional_args {
                s.push_str(", ");
                s.push_str(&render_param_pyi(
                    arg.name.as_str(),
                    &arg.ty,
                    Some(&arg.default),
                    ctx,
                ));
            }
            s
        }
    }
}

fn render_typed_method_arguments(m: &PyMethodBinding, ctx: &TranslateCtx) -> String {
    let mut s = String::new();
    for (i, arg) in m.required_args.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&render_param_pyi(arg.name.as_str(), &arg.ty, None, ctx));
    }
    if !m.optional_args.is_empty() {
        if !s.is_empty() {
            s.push_str(", ");
        }
        s.push('*');
    }
    for arg in &m.optional_args {
        s.push_str(", ");
        s.push_str(&render_param_pyi(
            arg.name.as_str(),
            &arg.ty,
            Some(&arg.default),
            ctx,
        ));
    }
    s
}

fn render_function_params_pyi(f: &PyFunction, ctx: &TranslateCtx) -> String {
    render_function_params_pyi_with(f, &f.arg_tys, ctx)
}

fn render_function_params_pyi_with(f: &PyFunction, arg_tys: &[Ty], ctx: &TranslateCtx) -> String {
    if f.baml_fqn == "trace.current_context" {
        return String::new();
    }
    let mut typed_params = render_typed_params(&f.param_names, arg_tys, &f.arg_defaults, ctx);
    if !f.generic_params.is_empty() {
        let has_kwonly_marker = f.arg_defaults.iter().any(Option::is_some);
        let inferable = own_generic_params_inferable(&f.wire_generic_params, &f.arg_tys);
        append_types_kwarg(&mut typed_params, has_kwonly_marker, inferable);
    }
    append_baml_kwarg(&mut typed_params);
    typed_params
}

fn render_function_signature_pyi(f: &PyFunction, ctx: &TranslateCtx) -> String {
    if f.overloads.is_empty() {
        return render_one_signature_pyi(f, &f.arg_tys, &f.return_ty, ctx);
    }
    let decorate = f.overloads.len() > 1;
    let mut out = String::new();
    for (i, overload) in f.overloads.iter().enumerate() {
        let overload_ctx = TranslateCtx {
            type_var_names: overload.type_var_names.clone(),
            ..ctx.clone()
        };
        if i > 0 {
            out.push('\n');
        }
        if decorate {
            out.push_str("@typing.overload\n");
        }
        out.push_str(&render_one_signature_pyi(
            f,
            &overload.arg_tys,
            &overload.return_ty,
            &overload_ctx,
        ));
    }
    out
}

fn render_one_signature_pyi(
    f: &PyFunction,
    arg_tys: &[Ty],
    return_ty: &Ty,
    ctx: &TranslateCtx,
) -> String {
    let async_kw = if matches!(f.mode, SyncAsync::Async) {
        "async "
    } else {
        ""
    };
    let typed_params = render_function_params_pyi_with(f, arg_tys, ctx);
    let ret_py = crate::translate_ty::translate_return_ty(return_ty, ctx);
    let doc = crate::utils::build_function_docstring(f.docstring.as_deref(), &f.raises_names);
    match doc.as_deref() {
        Some(doc) => {
            let rendered = crate::utils::format_docstring(doc, "    ");
            format!(
                "{async_kw}def {name}({typed_params}) -> {ret_py}:\n    {rendered}",
                name = f.py_name
            )
        }
        None => format!(
            "{async_kw}def {name}({typed_params}) -> {ret_py}: ...",
            name = f.py_name
        ),
    }
}

fn render_callable_child_protocol_pyi(
    name: &str,
    parent_fn: &PyFunction,
    child_body: &LeafBody,
    parent_leaf: &LeafPath,
    callback_protocols: Option<&std::rc::Rc<IndexMap<Ty, String>>>,
    returned_protocols: Option<&std::rc::Rc<IndexMap<Ty, String>>>,
    names: Option<Rc<PythonNames>>,
) -> String {
    let parent_ctx = TranslateCtx {
        current_leaf: parent_leaf.clone(),
        self_ref: None,
        defer_name_refs: false,
        callback_protocols: callback_protocols.cloned(),
        returned_protocols: returned_protocols.cloned(),
        type_stream_accessors: true,
        include_stream_done: true,
        names: names.clone(),
        type_var_names: parent_fn.type_var_names.clone(),
    };
    let child_ctx = TranslateCtx {
        current_leaf: parent_leaf.clone(),
        self_ref: None,
        defer_name_refs: false,
        callback_protocols: callback_protocols.cloned(),
        returned_protocols: returned_protocols.cloned(),
        type_stream_accessors: true,
        include_stream_done: true,
        names,
        type_var_names: BTreeMap::new(),
    };
    let protocol_name = callable_child_protocol_name(name);
    let mut out = format!("class {protocol_name}(typing.Protocol):\n");
    out.push_str(&render_protocol_function_method_pyi(
        "__call__",
        parent_fn,
        &parent_ctx,
    ));
    for (sym, _) in &child_body.symbols {
        if let EmittedSymbol::Function(f) = sym {
            let child_function_ctx = TranslateCtx {
                type_var_names: f.type_var_names.clone(),
                ..child_ctx.clone()
            };
            out.push_str(&render_protocol_function_method_pyi(
                &f.py_name,
                f,
                &child_function_ctx,
            ));
        }
    }
    writeln!(out, "\n{name}: {protocol_name}").unwrap();
    out
}

fn callable_child_protocol_name(name: &str) -> String {
    format!("_BamlCallableNamespace_{name}")
}

fn render_protocol_function_method_pyi(name: &str, f: &PyFunction, ctx: &TranslateCtx) -> String {
    let async_kw = if matches!(f.mode, SyncAsync::Async) {
        "async "
    } else {
        ""
    };
    let typed_params = render_function_params_pyi(f, ctx);
    let params = if typed_params.is_empty() {
        "self".to_string()
    } else {
        format!("self, {typed_params}")
    };
    let ret_py = crate::translate_ty::translate_return_ty(&f.return_ty, ctx);
    format!("    {async_kw}def {name}({params}) -> {ret_py}: ...\n")
}

fn render_typed_params(
    names: &[String],
    tys: &[Ty],
    defaults: &[Option<FunctionArgumentDefault>],
    ctx: &TranslateCtx,
) -> String {
    let mut s = String::new();
    let mut inserted_kw_marker = false;
    for (i, ((n, t), default)) in names
        .iter()
        .zip(tys.iter())
        .zip(defaults.iter())
        .enumerate()
    {
        if default.is_some() && !inserted_kw_marker {
            if !s.is_empty() {
                s.push_str(", ");
            }
            s.push('*');
            inserted_kw_marker = true;
        }
        if i > 0 || inserted_kw_marker {
            s.push_str(", ");
        }
        s.push_str(&render_param_pyi(n, t, default.as_ref(), ctx));
    }
    s
}

/// Render one callback `typing.Protocol` block: a single-method Protocol whose
/// `__call__` carries the callable's precise signature. Required params are
/// positional; optional params (the `?` marker on a BAML callable type) get an
/// Ellipsis default (`= ...`) so a host callback that either supplies or omits
/// them type-checks. The return type also admits the coroutine of an
/// `async def` callback, as every host callback type does
/// (`host_callback_return_ty`). Unlike an optional *function* argument there is no
/// `UNSET` sentinel: BAML invokes the callback positionally, and the
/// callback's own language-level default fills any omitted trailing arg.
fn render_callback_protocol(
    name: &str,
    params: &[baml_sdkgen_types::CallableParam],
    ret: &Ty,
    ctx: &TranslateCtx,
) -> String {
    let mut sig = String::from("self");
    for (idx, p) in params.iter().enumerate() {
        let pname = p
            .name
            .as_ref()
            .map(|n| n.as_str().to_string())
            .unwrap_or_else(|| format!("arg{idx}"));
        let pty = crate::translate_ty::translate_callback_param_ty(&p.ty, ctx);
        if p.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional {
            write!(sig, ", {pname}: {pty} = ...").unwrap();
        } else {
            write!(sig, ", {pname}: {pty}").unwrap();
        }
    }
    let ret_py = crate::translate_ty::host_callback_return_ty(&translate_ty(ret, ctx));
    format!("class {name}(typing.Protocol):\n    def __call__({sig}) -> {ret_py}: ...\n")
}

fn render_param_pyi(
    name: &str,
    ty: &Ty,
    default: Option<&FunctionArgumentDefault>,
    ctx: &TranslateCtx,
) -> String {
    let ty_py = translate_ty(ty, ctx);
    let mut s = if default.is_some() {
        format!("{name}: {}", with_unset_union(&ty_py))
    } else {
        format!("{name}: {ty_py}")
    };
    if let Some(default) = default {
        s.push_str(" = ");
        s.push_str(&render_default_pyi(default));
    }
    s
}

fn with_unset_union(ty_py: &str) -> String {
    // `UNSET` is a PEP 661 sentinel that doubles as its own type. Type
    // checkers only accept a sentinel in a type expression when it is a bare
    // name, so the leaf imports `UNSET` directly (see `render_leaf_body_pyi`)
    // and we reference it unqualified here rather than as `baml.UNSET`.
    if let Some(inner) = ty_py
        .strip_prefix("typing.Union[")
        .and_then(|inner| inner.strip_suffix(']'))
    {
        format!("typing.Union[{inner}, UNSET]")
    } else if let Some(inner) = ty_py
        .strip_prefix("typing.Optional[")
        .and_then(|inner| inner.strip_suffix(']'))
    {
        format!("typing.Union[{inner}, None, UNSET]")
    } else {
        format!("typing.Union[{ty_py}, UNSET]")
    }
}

fn render_default_pyi(default: &FunctionArgumentDefault) -> String {
    match default {
        FunctionArgumentDefault::Null => "None".to_string(),
        FunctionArgumentDefault::Literal(DefaultLiteral::Scalar(lit)) => {
            render_literal_default(lit)
        }
        FunctionArgumentDefault::Literal(DefaultLiteral::EmptyList) => "[]".to_string(),
        FunctionArgumentDefault::Literal(DefaultLiteral::EmptyMap) => "{}".to_string(),
        FunctionArgumentDefault::Expression { .. } => "UNSET".to_string(),
    }
}

fn render_literal_default(lit: &Literal) -> String {
    match lit {
        Literal::Int(value) => value.to_string(),
        Literal::Bigint(value) => value.to_string(),
        Literal::Float(value) => value.clone(),
        Literal::String(value) => py_string(value),
        Literal::Bool(true) => "True".to_string(),
        Literal::Bool(false) => "False".to_string(),
    }
}

pub(crate) fn render_leaf_body_pyi(
    body: &LeafBody,
    callable_child_bodies: &BTreeMap<String, &LeafBody>,
) -> String {
    if body.is_empty() {
        return String::new();
    }

    let mut out = String::new();

    let needs_enum = body
        .symbols
        .iter()
        .any(|(s, _)| matches!(s, EmittedSymbol::Enum(_)));
    let mut rel_imports = body.all_rel_imports_py();
    for child_body in callable_child_bodies.values() {
        rel_imports.extend(child_body.all_rel_imports_from(&body.leaf));
    }
    rel_imports.sort();
    rel_imports.dedup();
    if (body.has_defaulted_call_params() || body.returned_protocols().keys().any(|ty| matches!(ty, Ty::Function { params, .. } if params.iter().any(|p| p.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional)))) && body.leaf.segments != ["baml"] {
        rel_imports.push(RelImport {
            depth: body.leaf.segments.len() + 1,
            from_path: "baml".to_string(),
            anchor: "UNSET as UNSET".to_string(),
        });
        rel_imports.sort();
        rel_imports.dedup();
    }
    let needs_typing =
        body.needs_typing_pyi() || !rel_imports.is_empty() || !callable_child_bodies.is_empty();
    // Stream accessor annotations can use `typing_extensions.Never` for
    // Python 3.10. Stubs with type expressions import the backport alongside
    // `typing`, even when this particular leaf has no recursive alias.
    let needs_typing_extensions = body.has_recursive_alias() || needs_typing;
    let needs_pydantic = body.needs_pydantic();
    let has_stdlib_block = needs_enum || needs_typing || needs_typing_extensions || needs_pydantic;
    if has_stdlib_block {
        out.push('\n');
        if needs_enum {
            out.push_str("import enum\n");
        }
        if needs_typing {
            out.push_str("import typing\n");
        }
        if needs_typing_extensions {
            out.push_str("import typing_extensions\n");
        }
        if needs_pydantic {
            out.push_str("import pydantic\n");
        }
    }

    if !rel_imports.is_empty() {
        out.push('\n');
        out.push_str("if typing.TYPE_CHECKING:\n");
        for r in &rel_imports {
            out.push_str(&r.render("    "));
        }
    }

    let root_dots = ".".repeat(body.leaf.segments.len() + 1);
    writeln!(
        out,
        "\nfrom {root_dots}_invocation_types import BamlOptions as _BamlOptions"
    )
    .unwrap();

    let runtime = leaf_runtime_import(body.native.is_some());
    let runtime_mod = py_runtime_module(&runtime, body.leaf.segments.len(), None);

    if body.needs_baml_opaque() {
        out.push('\n');
        writeln!(out, "from {runtime_mod} import BamlOpaque as _BamlOpaque").unwrap();
    }
    if body.needs_baml_pyhandle() || !body.returned_protocols().is_empty() {
        out.push('\n');
        writeln!(
            out,
            "from {runtime_mod} import BamlPyHandle as _BamlPyHandle"
        )
        .unwrap();
    }
    if body.has_views() {
        out.push('\n');
        writeln!(out, "from {runtime_mod} import View as _BamlView").unwrap();
    }

    let is_baml_builtins_root = body.leaf.segments == ["baml"];
    if is_baml_builtins_root {
        out.push('\n');
        writeln!(
            out,
            "from {runtime_mod} import BamlError as BamlError, BamlPanic as BamlPanic, UNSET as UNSET"
        )
        .unwrap();
    }

    let typevars = body.generic_typevars();
    if !typevars.is_empty() {
        out.push_str("\n\n");
        for tv in &typevars {
            writeln!(out, "{tv} = typing.TypeVar(\"{tv}\")").unwrap();
        }
    }

    let returned_protocols = std::rc::Rc::new(body.returned_protocols());
    let protocol_names = body.callback_protocol_names();
    let callback_protocols: Option<std::rc::Rc<IndexMap<Ty, String>>> =
        (!protocol_names.is_empty()).then(|| std::rc::Rc::new(protocol_names));
    if let Some(map) = &callback_protocols {
        let proto_ctx = TranslateCtx {
            current_leaf: body.leaf.clone(),
            self_ref: None,
            defer_name_refs: false,
            callback_protocols: Some(map.clone()),
            returned_protocols: Some(returned_protocols.clone()),
            type_stream_accessors: true,
            include_stream_done: true,
            names: body.names.clone(),
            type_var_names: BTreeMap::new(),
        };
        for (ty, name) in map.iter() {
            if let Ty::Function { params, ret, .. } = ty {
                out.push_str("\n\n");
                out.push_str(&render_callback_protocol(name, params, ret, &proto_ctx));
            }
        }
    }

    let return_ctx = TranslateCtx {
        current_leaf: body.leaf.clone(),
        self_ref: None,
        defer_name_refs: false,
        callback_protocols: callback_protocols.clone(),
        returned_protocols: Some(returned_protocols.clone()),
        type_stream_accessors: true,
        include_stream_done: true,
        names: body.names.clone(),
        type_var_names: BTreeMap::new(),
    };
    for (ty, name) in returned_protocols.iter() {
        if let Ty::Function { params, ret, .. } = ty {
            let mut sig = String::from("self");
            let mut optional = false;
            let param_names =
                crate::names::returned_param_names(params.iter().enumerate().map(|(i, param)| {
                    param
                        .name
                        .as_ref()
                        .map_or_else(|| format!("arg{i}"), |name| name.as_str().to_string())
                }));
            for (i, param) in params.iter().enumerate() {
                let raw = param
                    .name
                    .as_ref()
                    .map_or_else(|| format!("arg{i}"), |name| name.as_str().to_string());
                let pname = &param_names[&raw];
                if param.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional && !optional
                {
                    sig.push_str(", *");
                    optional = true;
                }
                write!(sig, ", {pname}: {}", translate_ty(&param.ty, &return_ctx)).unwrap();
                if param.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional {
                    sig.push_str(" | UNSET = UNSET");
                }
            }
            append_baml_kwarg(&mut sig);
            let ret = crate::translate_ty::translate_return_ty(ret, &return_ctx);
            writeln!(out, "\nclass {name}(typing.Protocol):\n    def _to_pyhandle(self) -> _BamlPyHandle: ...\n    async def __call__({sig}) -> {ret}: ...\n    def call_sync({sig}) -> {ret}: ...").unwrap();
        }
    }

    for (name, child_body) in callable_child_bodies {
        if let Some(parent_fn) = body.symbols.iter().find_map(|(sym, _)| match sym {
            EmittedSymbol::Function(f) if f.py_name == *name => Some(f),
            _ => None,
        }) {
            out.push_str("\n\n");
            out.push_str(&render_callable_child_protocol_pyi(
                name,
                parent_fn,
                child_body,
                &body.leaf,
                callback_protocols.as_ref(),
                Some(&returned_protocols),
                body.names.clone(),
            ));
        }
    }

    out.push_str("\n\n");

    let mut prev: Option<(&SortKey, &EmittedSymbol)> = None;
    for (sym, key) in &body.symbols {
        if is_media_reexport(sym) && !is_function_spec_reexport(sym) {
            continue;
        }
        if let EmittedSymbol::Function(f) = sym
            && callable_child_bodies.contains_key(&f.py_name)
        {
            continue;
        }
        let body_text = render_symbol_pyi(
            sym,
            &body.leaf,
            callback_protocols.as_ref(),
            Some(&returned_protocols),
            body.names.clone(),
            body.native.is_some(),
        );
        if body_text.is_empty() {
            continue;
        }
        match prev {
            None => {}
            Some((p, prev_sym))
                if p == key
                    && matches!(prev_sym, EmittedSymbol::Function(_))
                    && matches!(sym, EmittedSymbol::Function(_)) => {}
            Some((_, prev_sym)) if is_media_reexport(prev_sym) && is_media_reexport(sym) => {}
            Some(_) => out.push_str("\n\n"),
        }
        out.push_str(&body_text);
        prev = Some((key, sym));
    }

    let mut names = body.all_names();
    if is_baml_builtins_root {
        names.push("BamlError");
        names.push("BamlPanic");
        names.push("UNSET");
    }
    if !names.is_empty() {
        out.push_str("\n\n");
        out.push_str("__all__ = [\n");
        for n in names {
            writeln!(out, "    \"{n}\",").unwrap();
        }
        out.push_str("]\n");
    }

    // Stream annotations use the bridge runtime type directly. Outside the
    // `ai.stream` leaf, import the generated terminal marker under a private
    // alias so nested stream types do not depend on package attribute cascades
    // or create runtime import cycles.
    let mut stream_imports = String::new();
    if out.contains("_BamlStreamDone") {
        let dots = ".".repeat(body.leaf.segments.len() + 1);
        writeln!(
            stream_imports,
            "from {dots}ai.stream import Done as _BamlStreamDone"
        )
        .unwrap();
    }
    if out.contains("_BamlStream[") {
        let dots = ".".repeat(body.leaf.segments.len() + 1);
        writeln!(
            stream_imports,
            "from {dots}_invocation_types import BamlStream as _BamlStream"
        )
        .unwrap();
    }
    if !stream_imports.is_empty() {
        stream_imports.insert(0, '\n');
        out.insert_str(0, &stream_imports);
    }

    out
}

/// Runtime-backed public aliases must precede eager child-module re-exports in
/// stubs. Otherwise a child such as `ai.stream` observes a partially defined
/// `ai` module and pyright permanently records `ai.FunctionSpec` as missing.
pub(crate) fn render_runtime_reexports_pyi(body: &LeafBody) -> String {
    let mut out = String::new();
    for (symbol, _) in body
        .symbols
        .iter()
        .filter(|(symbol, _)| is_media_reexport(symbol))
    {
        if is_function_spec_reexport(symbol) {
            let dots = ".".repeat(body.leaf.segments.len() + 1);
            writeln!(
                out,
                "from {dots}_invocation_types import BamlFunctionSpec as _BamlFunctionSpec"
            )
            .unwrap();
        } else {
            out.push_str(&render_symbol_pyi(
                symbol,
                &body.leaf,
                None,
                None,
                body.names.clone(),
                body.native.is_some(),
            ));
        }
    }
    out
}

#[cfg(test)]
mod protocol_callables_tests {
    use baml_sdkgen_types::{CallableParam, CodegenFunctionParamMode, Ty};

    use super::ProtocolCallables;
    use crate::translate_ty::CallableSide;

    fn param(ty: Ty, mode: CodegenFunctionParamMode) -> CallableParam {
        CallableParam {
            hold: baml_sdkgen_types::Hold::Look,
            name: None,
            ty,
            mode,
        }
    }

    fn callable(params: Vec<CallableParam>, ret: Ty) -> Ty {
        Ty::Function {
            call: baml_sdkgen_types::CallKind::Shared,
            lends: None,
            params: params.into(),
            ret: Box::new(ret),
            throws: Box::new(Ty::Never),
        }
    }

    fn with_optional() -> Ty {
        callable(
            vec![
                param(Ty::Int, CodegenFunctionParamMode::Required),
                param(Ty::Int, CodegenFunctionParamMode::Optional),
            ],
            Ty::String,
        )
    }

    fn collected(ty: &Ty, side: CallableSide) -> (Vec<(Ty, String)>, Vec<Ty>) {
        let mut found = ProtocolCallables::default();
        found.collect(ty, side, "_owner__arg");
        (
            found.host_optional.into_iter().collect(),
            found.baml_made.into_keys().collect(),
        )
    }

    #[test]
    fn host_callback_with_an_optional_parameter_is_a_host_protocol() {
        let callback = with_optional();
        assert_eq!(
            collected(&callback, CallableSide::Host),
            (vec![(callback, "_owner__arg".to_string())], vec![]),
        );
    }

    #[test]
    fn host_callback_without_an_optional_parameter_needs_no_protocol() {
        let callback = callable(
            vec![param(Ty::Int, CodegenFunctionParamMode::Required)],
            Ty::String,
        );
        assert_eq!(collected(&callback, CallableSide::Host), (vec![], vec![]));
    }

    #[test]
    fn argument_of_a_host_callback_is_baml_made() {
        let inner = with_optional();
        let callback = callable(
            vec![param(inner.clone(), CodegenFunctionParamMode::Required)],
            Ty::String,
        );
        assert_eq!(
            collected(&callback, CallableSide::Host),
            (vec![], vec![inner]),
        );
    }

    #[test]
    fn returned_callable_is_baml_made_and_its_callback_is_the_hosts() {
        let callback = with_optional();
        let returned = callable(
            vec![param(callback.clone(), CodegenFunctionParamMode::Required)],
            Ty::Bool,
        );
        assert_eq!(
            collected(&returned, CallableSide::Baml),
            (
                vec![(callback.clone(), "_owner__arg".to_string())],
                vec![returned],
            ),
        );

        let factory = callable(vec![], callback.clone());
        assert_eq!(
            collected(&factory, CallableSide::Host),
            (vec![(callback, "_owner__arg".to_string())], vec![]),
        );
    }

    #[test]
    fn baml_made_callable_with_a_type_variable_has_no_protocol() {
        let inner = callable(
            vec![],
            Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
                0,
                baml_base::Name::new("T"),
            )),
        );
        let wrapper = callable(
            vec![param(inner, CodegenFunctionParamMode::Required)],
            Ty::Int,
        );
        assert_eq!(collected(&wrapper, CallableSide::Host), (vec![], vec![]));
    }

    #[test]
    fn container_keeps_the_side_of_the_value_that_holds_it() {
        let callback = with_optional();
        let listed = Ty::List(Box::new(callback.clone()));
        assert_eq!(
            collected(&listed, CallableSide::Baml),
            (vec![], vec![callback]),
        );
    }

    #[test]
    fn tuple_slot_keeps_the_side_of_the_value_that_holds_it() {
        let callback = with_optional();
        let paired = Ty::Tuple(vec![Ty::Int, callback.clone()].into());
        assert_eq!(
            collected(&paired, CallableSide::Host),
            (vec![(callback.clone(), "_owner__arg".to_string())], vec![]),
        );
        assert_eq!(
            collected(&paired, CallableSide::Baml),
            (vec![], vec![callback]),
        );
    }
}
