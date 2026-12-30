//! Python host-name projection.
//!
//! BAML identifiers are wire identities.  This module allocates a separate,
//! valid Python spelling for every public binding and keeps the mapping in one
//! table so definitions, references, stubs, and runtime dispatch cannot drift.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

pub(crate) use baml_sdkgen_types::allocate_one;
use baml_sdkgen_types::{
    Candidate, Case, ClassCrossing, Name, NamingConvention, Symbol, SymbolPool, Ty,
    allocate_distinct,
};

use crate::routing::{LeafPath, raw_route_segments, sanitize_python_module_segment};

/// Module-level names every generated leaf may bind besides its own
/// symbols. Every callable name, authored or derived, is allocated around
/// them, so a BAML function can never clobber one (or be clobbered).
pub(crate) const LEAF_HELPER_NAMES: &[&str] = &[
    "_BamlOptions",
    "_BamlPyHandle",
    "_define_function",
    "_LAZY_CHILDREN",
    "_baml_callable",
    "_baml_namespace",
    "_baml_child_name",
    "importlib",
    "typing",
    "typing_extensions",
    "pydantic",
    "enum",
];

/// One Python binding for a concrete BAML callable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum BindingRole {
    Direct,
}

impl BindingRole {
    fn candidate(self, direct_name: &str) -> String {
        match self {
            Self::Direct => direct_name.to_string(),
        }
    }

    fn report_label(self) -> &'static str {
        match self {
            Self::Direct => "direct binding",
        }
    }
}

/// Why a public BAML identifier needed a different Python spelling.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum IdentifierRenameReason {
    PythonKeyword,
    InvalidIdentifier,
    HostControl,
    FrameworkProtected,
    Collision,
}

impl std::fmt::Display for IdentifierRenameReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::PythonKeyword => "Python keyword",
            Self::InvalidIdentifier => "invalid Python identifier",
            Self::HostControl => "generated call-control parameter",
            Self::FrameworkProtected => "framework-protected spelling",
            Self::Collision => "collision after Python projection",
        })
    }
}

/// One logical, user-visible host rename.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct IdentifierRename {
    pub kind: String,
    pub fqn: String,
    pub original: String,
    pub generated: String,
    pub reason: IdentifierRenameReason,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PythonNames {
    convention: NamingConvention,
    module_segments: HashMap<Vec<String>, String>,
    symbol_names: HashMap<Name, String>,
    callable_names: HashMap<(String, BindingRole), String>,
    field_names: HashMap<(Name, String), String>,
    enum_variant_names: HashMap<(Name, String), String>,
    param_names: HashMap<(String, String), String>,
    generic_names: HashMap<(String, String), String>,
    renames: Vec<IdentifierRename>,
    /// How each declared class crosses the boundary.
    class_crossings: HashMap<Name, ClassCrossing>,
    /// `Fields` classes (concrete and generic) that receive a Bridge3 `*Ref` companion class.
    class_ref_names: HashSet<Name>,
    /// Non-generic interfaces that receive a Bridge3 `*Ref` handle class on the native back end.
    interface_ref_names: HashSet<Name>,
    /// Non-recursive type alias definitions (`name -> resolves_to`), used by Bridge3 ref/mixed stubs.
    type_aliases: HashMap<Name, Ty>,
    /// The native back end: its generated code also binds the names in
    /// [`NATIVE_HELPER_NAMES`], and the root exports `init_native`.
    native: bool,
    /// Per free function whose signature reads `T.Item`, its signature once
    /// per implementation (the `.pyi` overloads). Read from the pool before
    /// its projections are erased.
    projection_instances: HashMap<Name, Vec<baml_sdkgen_types::ProjectionInstance>>,
    /// Per class, the methods of its interface implementations (native back
    /// end only), for its views.
    interface_methods: HashMap<Name, Vec<baml_sdkgen_types::ExportedMethod>>,
    /// Per `(class, interface_text)`, the distinct Python class name of the
    /// generated view class (`_CAsAnimal`, `_CAsAAnimal`, ...).
    view_names: HashMap<(Name, String), String>,
}

/// Names the native back end's generated code binds in a leaf (module
/// aliases and the omitted-argument sentinel). Parameters and leaf symbols
/// are allocated around them, so a BAML name can never shadow one.
/// The runtime and codec modules the native back end adds to the package
/// root, reserved there as symbol and namespace names.
pub(crate) const NATIVE_MODULE_NAMES: &[&str] = &["_baml_codecs", "_baml_native"];

pub(crate) const NATIVE_HELPER_NAMES: &[&str] =
    &["_baml_c", "_baml_rt", "_baml_UNSET", "_baml_extra"];

#[derive(Clone)]
struct Entry {
    id: String,
    raw: String,
    kind: String,
    fqn: String,
    /// The casing `naming_convention = "language"` gives this binding;
    /// `None` keeps the BAML spelling under either convention.
    case: Option<Case>,
    /// Why a spelling is unavailable to this binding, judged on the spelling
    /// after casing (a `modelDump` field would shadow pydantic's `model_dump`).
    protected: fn(&str) -> Option<IdentifierRenameReason>,
    report: bool,
}

fn unprotected(_: &str) -> Option<IdentifierRenameReason> {
    None
}

fn framework_protected_member(spelling: &str) -> Option<IdentifierRenameReason> {
    is_pydantic_protected(spelling).then_some(IdentifierRenameReason::FrameworkProtected)
}

/// The members `baml_bridge.BamlOpaque` defines for itself: its slots and
/// helpers, and any dunder or name-mangled spelling. A method of an opaque
/// class named like one would shadow it.
fn opaque_wrapper_member(spelling: &str) -> Option<IdentifierRenameReason> {
    (spelling.starts_with("__")
        || matches!(
            spelling,
            "_handle" | "_key" | "_type_args" | "_from_wire" | "_to_pyhandle"
        ))
    .then_some(IdentifierRenameReason::FrameworkProtected)
}

/// The members `_baml_rt.View` defines for itself (`_baml_target` and dunders).
fn view_wrapper_member(spelling: &str) -> Option<IdentifierRenameReason> {
    (spelling.starts_with("__") || spelling == "_baml_target")
        .then_some(IdentifierRenameReason::FrameworkProtected)
}

fn host_control_param(spelling: &str) -> Option<IdentifierRenameReason> {
    matches!(spelling, "_baml" | "_types").then_some(IdentifierRenameReason::HostControl)
}

impl PythonNames {
    /// The names of every binding, for the native back end when `native`
    /// (more reserved names; the default back end's names are unchanged).
    pub(crate) fn build_for(
        pool: &SymbolPool,
        convention: NamingConvention,
        native: bool,
        exported: &[baml_sdkgen_types::ExportedMethod],
    ) -> Self {
        let mut interface_methods: HashMap<Name, Vec<baml_sdkgen_types::ExportedMethod>> =
            HashMap::new();
        for method in exported {
            interface_methods
                .entry(method.class.clone())
                .or_default()
                .push(method.clone());
        }
        let mut names = Self {
            native,
            convention,
            module_segments: HashMap::new(),
            symbol_names: HashMap::new(),
            callable_names: HashMap::new(),
            field_names: HashMap::new(),
            enum_variant_names: HashMap::new(),
            param_names: HashMap::new(),
            generic_names: HashMap::new(),
            renames: Vec::new(),
            projection_instances: HashMap::new(),
            interface_methods,
            view_names: HashMap::new(),
            class_crossings: pool
                .iter()
                .filter_map(|(name, symbol)| match symbol {
                    Symbol::Class(class) => Some((name.clone(), class.crossing)),
                    Symbol::Enum(_)
                    | Symbol::TypeAlias(_)
                    | Symbol::Function(_)
                    | Symbol::Interface(_) => None,
                })
                .collect(),
            class_ref_names: pool
                .iter()
                .filter_map(|(name, symbol)| match symbol {
                    Symbol::Class(class)
                        if class.crossing == ClassCrossing::Fields
                            && !matches!(
                                name.to_string().as_str(),
                                "baml.media.Image"
                                    | "baml.media.Audio"
                                    | "baml.media.Pdf"
                                    | "baml.media.Video"
                                    | "ai.stream.Stream"
                                    | "ai.FunctionSpec"
                            ) =>
                    {
                        Some(name.clone())
                    }
                    _ => None,
                })
                .collect(),
            interface_ref_names: pool
                .iter()
                .filter_map(|(name, symbol)| match symbol {
                    Symbol::Interface(iface)
                        if iface.generic_params.is_empty() && iface.associated_types.is_empty() =>
                    {
                        Some(name.clone())
                    }
                    _ => None,
                })
                .collect(),
            type_aliases: pool
                .iter()
                .filter_map(|(name, symbol)| match symbol {
                    Symbol::TypeAlias(alias) if !alias.recursive => {
                        Some((name.clone(), alias.resolves_to.clone()))
                    }
                    _ => None,
                })
                .collect(),
        };
        names.allocate_modules(pool);
        names.allocate_leaf_bindings(pool);
        names.allocate_member_bindings(pool);
        names.renames.sort();
        names.renames.dedup();
        names
    }

    /// How the class `name` crosses the boundary, if the program declares it.
    pub(crate) fn crossing(&self, name: &Name) -> Option<ClassCrossing> {
        self.class_crossings.get(name).copied()
    }

    /// Whether `name` is a `Fields` class (concrete or generic) with a Bridge3 `*Ref` companion.
    pub(crate) fn has_class_ref(&self, name: &Name) -> bool {
        self.class_ref_names.contains(name)
    }

    /// Whether `name` is a non-generic interface with a Bridge3 `*Ref` handle class.
    pub(crate) fn has_interface_ref(&self, name: &Name) -> bool {
        self.interface_ref_names.contains(name)
    }

    pub(crate) fn set_interface_ref_names(&mut self, pool: &SymbolPool) {
        self.interface_ref_names = pool
            .iter()
            .filter_map(|(name, symbol)| match symbol {
                Symbol::Interface(iface)
                    if iface.generic_params.is_empty() && iface.associated_types.is_empty() =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect();
    }

    /// Non-recursive type alias target, if `name` is one.
    pub(crate) fn type_alias_target(&self, name: &Name) -> Option<&Ty> {
        self.type_aliases.get(name)
    }

    pub(crate) fn renames(&self) -> &[IdentifierRename] {
        &self.renames
    }

    fn spell<'a>(&self, raw: &'a str, case: Case) -> Cow<'a, str> {
        self.convention.spell(raw, case)
    }

    pub(crate) fn route(&self, name: &Name) -> LeafPath {
        let raw = raw_route_segments(name);
        let mut prefix = Vec::new();
        let mut projected = Vec::with_capacity(raw.len());
        for segment in raw {
            prefix.push(segment.clone());
            projected.push(
                self.module_segments
                    .get(&prefix)
                    .cloned()
                    .unwrap_or_else(|| {
                        sanitize_python_module_segment(&self.spell(&segment, Case::Snake))
                    }),
            );
        }
        LeafPath {
            segments: projected,
        }
    }

    pub(crate) fn symbol<'a>(&'a self, name: &Name) -> std::borrow::Cow<'a, str> {
        self.symbol_names
            .get(name)
            .map(|value| std::borrow::Cow::Borrowed(value.as_str()))
            .unwrap_or_else(|| {
                std::borrow::Cow::Owned(
                    project_identifier(&self.spell(name.name().as_str(), Case::UpperCamel)).0,
                )
            })
    }

    pub(crate) fn callable<'a>(
        &'a self,
        fqn: &str,
        role: BindingRole,
    ) -> std::borrow::Cow<'a, str> {
        self.callable_names
            .get(&(fqn.to_string(), role))
            .map(|value| std::borrow::Cow::Borrowed(value.as_str()))
            .unwrap_or_else(|| {
                let raw = fqn.rsplit('.').next().unwrap_or(fqn);
                let root = project_identifier(&self.spell(raw, Case::Snake)).0;
                std::borrow::Cow::Owned(role.candidate(&root))
            })
    }

    pub(crate) fn field<'a>(&'a self, owner: &Name, raw: &str) -> std::borrow::Cow<'a, str> {
        self.field_names
            .get(&(owner.clone(), raw.to_string()))
            .map(|value| std::borrow::Cow::Borrowed(value.as_str()))
            .unwrap_or_else(|| {
                std::borrow::Cow::Owned(project_field_identifier(&self.spell(raw, Case::Snake)).0)
            })
    }

    pub(crate) fn enum_variant<'a>(&'a self, owner: &Name, raw: &str) -> std::borrow::Cow<'a, str> {
        self.enum_variant_names
            .get(&(owner.clone(), raw.to_string()))
            .map(|value| std::borrow::Cow::Borrowed(value.as_str()))
            .unwrap_or_else(|| std::borrow::Cow::Owned(project_identifier(raw).0))
    }

    pub(crate) fn param<'a>(&'a self, fqn: &str, raw: &str) -> std::borrow::Cow<'a, str> {
        self.param_names
            .get(&(fqn.to_string(), raw.to_string()))
            .map(|value| std::borrow::Cow::Borrowed(value.as_str()))
            .unwrap_or_else(|| {
                std::borrow::Cow::Owned(project_identifier(&self.spell(raw, Case::Snake)).0)
            })
    }

    /// The `.pyi` overloads of the free function `key`, when its signature
    /// reads `T.Item`; empty otherwise.
    pub(crate) fn projection_instances(
        &self,
        key: &Name,
    ) -> &[baml_sdkgen_types::ProjectionInstance] {
        self.projection_instances
            .get(key)
            .map_or(&[], Vec::as_slice)
    }

    /// Record each free function's `T.Item` overloads from the pool as it
    /// was before `without_projections`.
    pub(crate) fn set_projection_instances(&mut self, pool: &SymbolPool) {
        /// More overloads than this and the signature keeps `typing.Any`.
        const LIMIT: usize = 16;
        self.projection_instances = pool
            .iter()
            .filter_map(|(name, symbol)| match symbol {
                Symbol::Function(function) => {
                    baml_sdkgen_types::projection_instances(pool, function, LIMIT)
                        .map(|instances| (name.clone(), instances))
                }
                _ => None,
            })
            .collect();
    }

    /// The methods of `class`'s interface implementations, empty unless
    /// the native back end set them.
    pub(crate) fn interface_methods(&self, class: &Name) -> &[baml_sdkgen_types::ExportedMethod] {
        self.interface_methods.get(class).map_or(&[], Vec::as_slice)
    }

    /// The allocated Python class name for `class`'s view of `interface_text`.
    pub(crate) fn view_name(&self, class: &Name, interface_text: &str) -> String {
        self.view_names
            .get(&(class.clone(), interface_text.to_string()))
            .cloned()
            .unwrap_or_else(|| {
                let class_py_name = self.symbol(class);
                view_name_candidate(&class_py_name, interface_text)
            })
    }

    pub(crate) fn generic<'a>(&'a self, owner: &str, raw: &str) -> std::borrow::Cow<'a, str> {
        self.generic_names
            .get(&(owner.to_string(), raw.to_string()))
            .map(|value| std::borrow::Cow::Borrowed(value.as_str()))
            .unwrap_or_else(|| std::borrow::Cow::Owned(project_identifier(raw).0))
    }

    fn allocate_modules(&mut self, pool: &SymbolPool) {
        let mut paths = BTreeSet::new();
        let mut reportable_paths = BTreeSet::new();
        for name in pool.keys() {
            let path = raw_route_segments(name);
            if is_reportable_user_name(name) {
                for len in 1..=path.len() {
                    reportable_paths.insert(path[..len].to_vec());
                }
            }
            paths.insert(path);
        }

        let mut children: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();
        for path in &paths {
            for index in 0..path.len() {
                children
                    .entry(path[..index].to_vec())
                    .or_default()
                    .insert(path[index].clone());
            }
        }

        for (parent, child_names) in children {
            let entries = child_names
                .into_iter()
                .map(|raw| {
                    let path = parent
                        .iter()
                        .chain(std::iter::once(&raw))
                        .cloned()
                        .collect::<Vec<_>>();
                    Entry {
                        id: raw.clone(),
                        kind: "module segment".to_string(),
                        fqn: path.join("."),
                        case: Some(Case::Snake),
                        protected: |spelling| {
                            (spelling == "type")
                                .then_some(IdentifierRenameReason::FrameworkProtected)
                        },
                        raw,
                        report: reportable_paths.contains(&path),
                    }
                })
                .collect();
            let mut reserved = if parent.is_empty() {
                vec!["_invocation_types", "trace", "experimental", "BamlOptions"]
            } else {
                vec![]
            };
            if self.native {
                // A leaf binds the helper aliases as module attributes, which
                // a child namespace of that name would lose to; a directory
                // named `__init__` is the package itself.
                reserved.extend(NATIVE_HELPER_NAMES.iter().copied());
                reserved.push("__init__");
                if parent.is_empty() {
                    // The root also binds the modules and the loader.
                    reserved.extend(NATIVE_MODULE_NAMES.iter().copied());
                    reserved.push("init_native");
                }
            }
            for (entry, generated, reason) in allocate(entries, &reserved, self.convention) {
                let mut key = parent.clone();
                key.push(entry.raw.clone());
                self.module_segments.insert(key, generated.clone());
                self.record(entry, generated, reason);
            }
        }
    }

    fn allocate_leaf_bindings(&mut self, pool: &SymbolPool) {
        let mut by_leaf: BTreeMap<LeafPath, Vec<(&Name, &Symbol)>> = BTreeMap::new();
        for (name, symbol) in pool {
            by_leaf
                .entry(self.route(name))
                .or_default()
                .push((name, symbol));
        }

        for (leaf, mut symbols) in by_leaf {
            symbols.sort_by_key(|(name, _)| *name);
            let primaries = symbols
                .iter()
                .map(|(name, symbol)| {
                    let (kind, case) = match symbol {
                        Symbol::Class(_) => ("class", Case::UpperCamel),
                        Symbol::Enum(_) => ("enum", Case::UpperCamel),
                        Symbol::TypeAlias(_) => ("type alias", Case::UpperCamel),
                        Symbol::Function(_) => ("function", Case::Snake),
                        Symbol::Interface(_) => ("interface", Case::UpperCamel),
                    };
                    let fqn = name.to_string();
                    Entry {
                        id: fqn.clone(),
                        raw: name.name().as_str().to_string(),
                        kind: kind.to_string(),
                        fqn,
                        case: Some(case),
                        protected: unprotected,
                        report: is_reportable_user_name(name),
                    }
                })
                .collect();

            // Module-level names a generated leaf binds besides its symbols:
            // imports, the factory alias, and the callable-namespace temps.
            let mut reserved = LEAF_HELPER_NAMES.to_vec();
            if leaf.segments.is_empty() {
                reserved.extend(["BamlOptions", "trace", "experimental"]);
            }
            if self.native {
                reserved.extend(NATIVE_HELPER_NAMES.iter().copied());
                if leaf.segments.is_empty() {
                    // The root binds these modules as attributes: a symbol of
                    // that name would replace the module (`from . import
                    // _baml_codecs` would then give the function).
                    reserved.push("init_native");
                    reserved.extend(NATIVE_MODULE_NAMES.iter().copied());
                }
            }
            let mut used: HashSet<String> = reserved.iter().map(|s| (*s).to_string()).collect();
            for (entry, generated, reason) in allocate(primaries, &reserved, self.convention) {
                used.insert(generated.clone());
                let name = symbols
                    .iter()
                    .find(|(name, _)| name.to_string() == entry.id)
                    .map(|(name, _)| (*name).clone())
                    .expect("leaf binding must refer to a pool symbol");
                match pool.get(&name) {
                    Some(Symbol::Function(_)) => {
                        self.callable_names
                            .insert((name.to_string(), BindingRole::Direct), generated.clone());
                    }
                    Some(_) => {
                        self.symbol_names.insert(name, generated.clone());
                    }
                    None => unreachable!("name came from the pool"),
                }
                self.record(entry, generated, reason);
            }

            // All derived host roles are allocated after authored declarations,
            // so a real BAML spelling always wins a projected-name collision.
            for (name, symbol) in &symbols {
                let Symbol::Function(function) = symbol else {
                    continue;
                };
                let fqn = name.to_string();
                let direct = self.callable(&fqn, BindingRole::Direct).into_owned();
                for role in secondary_roles(function) {
                    let candidate = role.candidate(&direct);
                    let generated = allocate_one(&candidate, &mut used);
                    self.callable_names
                        .insert((fqn.clone(), role), generated.clone());
                    if generated != candidate && is_reportable_user_name(name) {
                        self.renames.push(IdentifierRename {
                            kind: format!("function {}", role.report_label()),
                            fqn: fqn.clone(),
                            original: candidate,
                            generated,
                            reason: IdentifierRenameReason::Collision,
                        });
                    }
                }
            }

            // Allocate distinct view class names for each class's interface
            // implementations against every other binding in the leaf.
            for (name, symbol) in &symbols {
                if !matches!(symbol, Symbol::Class(_)) {
                    continue;
                }
                let class_py_name = self.symbol(name).into_owned();
                let mut seen_views = Vec::new();
                for method in self.interface_methods(name) {
                    let text = method.interface_text();
                    if !seen_views.contains(&text) {
                        seen_views.push(text);
                    }
                }
                for text in seen_views {
                    let candidate = view_name_candidate(&class_py_name, &text);
                    let generated = allocate_one(&candidate, &mut used);
                    self.view_names.insert(((*name).clone(), text), generated);
                }
            }
        }
    }

    fn allocate_member_bindings(&mut self, pool: &SymbolPool) {
        let mut entries: Vec<(&Name, &Symbol)> = pool.iter().collect();
        entries.sort_by_key(|(name, _)| *name);
        for (owner, symbol) in entries {
            match symbol {
                Symbol::Enum(value) => {
                    let variants = value
                        .variants
                        .iter()
                        .map(|variant| {
                            let raw = variant.name.as_str().to_string();
                            Entry {
                                id: raw.clone(),
                                kind: "enum variant".to_string(),
                                fqn: format!("{owner}.{raw}"),
                                raw,
                                case: None,
                                protected: unprotected,
                                report: is_reportable_user_name(owner),
                            }
                        })
                        .collect();
                    for (entry, generated, reason) in allocate(variants, &[], self.convention) {
                        self.enum_variant_names
                            .insert((owner.clone(), entry.raw.clone()), generated.clone());
                        self.record(entry, generated, reason);
                    }
                }
                Symbol::Class(value) => {
                    self.allocate_class_members(owner, value);
                    self.allocate_generics(
                        owner.to_string().as_str(),
                        "class type parameter",
                        value.generic_params.iter().map(baml_base::Name::as_str),
                    );
                    for method in value
                        .static_methods
                        .iter()
                        .chain(value.instance_methods.iter())
                    {
                        let fqn = format!("{owner}.{}", method.name);
                        self.allocate_callable_signature(
                            &fqn,
                            &method.arguments,
                            value
                                .instance_methods
                                .iter()
                                .any(|candidate| std::ptr::eq(candidate, method)),
                        );
                        self.allocate_generics(
                            &fqn,
                            "method type parameter",
                            method.generic_params.iter().map(baml_base::Name::as_str),
                        );
                    }
                    self.allocate_view_members(owner);
                }
                Symbol::Function(value) => {
                    let fqn = owner.to_string();
                    self.allocate_callable_signature(&fqn, &value.arguments, false);
                    self.allocate_generics(
                        &fqn,
                        "function type parameter",
                        value.generic_params.iter().map(baml_base::Name::as_str),
                    );
                }
                Symbol::TypeAlias(_) => {}
                Symbol::Interface(_) => {}
            }
        }
    }

    fn allocate_class_members(&mut self, owner: &Name, class: &baml_sdkgen_types::Class) {
        // A class of fields is a `pydantic.BaseModel`; an opaque class is a
        // fieldless `BamlOpaque`, whose declared fields are never emitted.
        let (fields, member_protected, base_reserved): (_, fn(&str) -> _, &[&str]) =
            match class.crossing {
                ClassCrossing::Opaque => (&[][..], opaque_wrapper_member, &[]),
                ClassCrossing::Fields
                | ClassCrossing::Stream
                | ClassCrossing::FunctionSpec
                | ClassCrossing::Media(_)
                | ClassCrossing::Prompt
                | ClassCrossing::HostValue => (
                    &class.properties[..],
                    framework_protected_member,
                    &["model_config"],
                ),
            };
        let mut reserved: Vec<&str> = base_reserved.to_vec();
        // Native classes with interface views emit `def upcast(self, interface):`
        // on the class body, so reserve `upcast` before allocating authored members.
        if self.native && !self.interface_methods(owner).is_empty() {
            reserved.push("upcast");
        }
        let mut primaries = Vec::new();
        for field in fields {
            let raw = field.name.as_str().to_string();
            primaries.push(Entry {
                id: format!("0:{raw}"),
                kind: "class field".to_string(),
                fqn: format!("{owner}.{raw}"),
                case: Some(Case::Snake),
                protected: framework_protected_member,
                raw,
                report: is_reportable_user_name(owner),
            });
        }
        for method in class
            .static_methods
            .iter()
            .chain(class.instance_methods.iter())
        {
            let raw = method.name.as_str().to_string();
            primaries.push(Entry {
                id: format!("1:{raw}"),
                kind: "method".to_string(),
                fqn: format!("{owner}.{raw}"),
                case: Some(Case::Snake),
                protected: member_protected,
                raw,
                report: is_reportable_user_name(owner),
            });
        }

        let mut used: HashSet<String> = reserved.iter().map(|s| (*s).to_string()).collect();
        for (entry, generated, reason) in allocate(primaries, &reserved, self.convention) {
            used.insert(generated.clone());
            let raw = entry.raw.clone();
            if entry.kind == "class field" {
                self.field_names
                    .insert((owner.clone(), raw), generated.clone());
            } else {
                self.callable_names.insert(
                    (format!("{owner}.{raw}"), BindingRole::Direct),
                    generated.clone(),
                );
            }
            self.record(entry, generated, reason);
        }

        for method in class
            .static_methods
            .iter()
            .chain(class.instance_methods.iter())
        {
            let fqn = format!("{owner}.{}", method.name);
            let direct = self.callable(&fqn, BindingRole::Direct).into_owned();
            for role in secondary_roles(method) {
                let candidate = role.candidate(&direct);
                let generated = allocate_one(&candidate, &mut used);
                self.callable_names
                    .insert((fqn.clone(), role), generated.clone());
                if generated != candidate && is_reportable_user_name(owner) {
                    self.renames.push(IdentifierRename {
                        kind: format!("method {}", role.report_label()),
                        fqn: fqn.clone(),
                        original: candidate,
                        generated,
                        reason: IdentifierRenameReason::Collision,
                    });
                }
            }
        }
    }

    fn allocate_view_members(&mut self, owner: &Name) {
        let methods = self.interface_methods(owner).to_vec();
        if methods.is_empty() {
            return;
        }
        let mut groups: Vec<(String, Vec<baml_sdkgen_types::ExportedMethod>)> = Vec::new();
        for method in methods {
            let text = method.interface_text();
            match groups.iter_mut().find(|(t, _)| *t == text) {
                Some((_, list)) => list.push(method),
                None => groups.push((text, vec![method])),
            }
        }
        for (text, group) in groups {
            let root = format!("{owner}.<as {text}>");
            let primaries: Vec<Entry> = group
                .iter()
                .map(|m| {
                    let raw = m.function.name.as_str().to_string();
                    Entry {
                        id: format!("{}:{raw}", u8::from(m.is_instance)),
                        kind: "view method".to_string(),
                        fqn: format!("{root}.{raw}"),
                        case: Some(Case::Snake),
                        protected: view_wrapper_member,
                        raw,
                        report: false,
                    }
                })
                .collect();
            let reserved = ["_baml_target"];
            let mut used: HashSet<String> = reserved.iter().map(|s| (*s).to_string()).collect();
            for (entry, generated, _) in allocate(primaries, &reserved, self.convention) {
                used.insert(generated.clone());
                self.callable_names.insert(
                    (format!("{root}.{}", entry.raw), BindingRole::Direct),
                    generated,
                );
            }
            for m in &group {
                let fqn = format!("{root}.{}", m.function.name);
                let direct = self.callable(&fqn, BindingRole::Direct).into_owned();
                for role in secondary_roles(&m.function) {
                    let candidate = role.candidate(&direct);
                    let generated = allocate_one(&candidate, &mut used);
                    self.callable_names.insert((fqn.clone(), role), generated);
                }
                self.allocate_callable_signature_inner(
                    &fqn,
                    &m.function.arguments,
                    m.is_instance,
                    false,
                );
                self.allocate_generics_inner(
                    &fqn,
                    "method type parameter",
                    m.function
                        .generic_params
                        .iter()
                        .map(baml_base::Name::as_str),
                    false,
                );
            }
        }
    }

    fn allocate_callable_signature(
        &mut self,
        fqn: &str,
        arguments: &[baml_sdkgen_types::FunctionArgument],
        instance: bool,
    ) {
        self.allocate_callable_signature_inner(
            fqn,
            arguments,
            instance,
            is_reportable_user_fqn(fqn),
        );
    }

    fn allocate_callable_signature_inner(
        &mut self,
        fqn: &str,
        arguments: &[baml_sdkgen_types::FunctionArgument],
        instance: bool,
        report: bool,
    ) {
        let entries = arguments
            .iter()
            .map(|argument| {
                let raw = argument.name.as_str().to_string();
                Entry {
                    id: raw.clone(),
                    kind: "parameter".to_string(),
                    fqn: format!("{fqn}.{raw}"),
                    case: Some(Case::Snake),
                    protected: host_control_param,
                    raw,
                    report,
                }
            })
            .collect();
        let mut reserved = if instance {
            vec!["self", "_baml", "_types"]
        } else {
            vec!["_baml", "_types"]
        };
        if self.native {
            reserved.extend(NATIVE_HELPER_NAMES.iter().copied());
        }
        for (entry, generated, reason) in allocate(entries, &reserved, self.convention) {
            self.param_names
                .insert((fqn.to_string(), entry.raw.clone()), generated.clone());
            self.record(entry, generated, reason);
        }
    }

    fn allocate_generics<'a>(
        &mut self,
        owner: &str,
        kind: &str,
        params: impl Iterator<Item = &'a str>,
    ) {
        self.allocate_generics_inner(owner, kind, params, is_reportable_user_fqn(owner));
    }

    fn allocate_generics_inner<'a>(
        &mut self,
        owner: &str,
        kind: &str,
        params: impl Iterator<Item = &'a str>,
        report: bool,
    ) {
        let entries = params
            .map(|raw| Entry {
                id: raw.to_string(),
                raw: raw.to_string(),
                kind: kind.to_string(),
                fqn: format!("{owner}.<{raw}>"),
                case: None,
                protected: unprotected,
                report,
            })
            .collect();
        for (entry, generated, reason) in allocate(entries, &[], self.convention) {
            self.generic_names
                .insert((owner.to_string(), entry.raw.clone()), generated.clone());
            self.record(entry, generated, reason);
        }
    }

    /// Report a binding whose spelling differs from the one its naming
    /// convention asks for. Casing the convention applies is not a rename.
    fn record(&mut self, entry: Entry, generated: String, reason: Option<IdentifierRenameReason>) {
        let conventional = match entry.case {
            Some(case) => self.spell(&entry.raw, case),
            None => Cow::Borrowed(entry.raw.as_str()),
        };
        if entry.report && generated != conventional {
            self.renames.push(IdentifierRename {
                kind: entry.kind,
                fqn: entry.fqn,
                original: entry.raw,
                generated,
                reason: reason.unwrap_or(IdentifierRenameReason::Collision),
            });
        }
    }
}

/// Keep returned callable parameters separate from their host controls and
/// Protocol receiver, using the same allocator as named function signatures.
///
/// These names are part of a function *type*, which the runtime's
/// `_returned_param_aliases` re-derives without knowing the generator's
/// naming convention, so they keep their BAML spelling under either.
pub(crate) fn returned_param_names(names: impl Iterator<Item = String>) -> HashMap<String, String> {
    let entries = names
        .map(|raw| Entry {
            id: raw.clone(),
            kind: "parameter".into(),
            fqn: raw.clone(),
            case: None,
            protected: host_control_param,
            raw,
            report: false,
        })
        .collect();
    allocate(
        entries,
        &["self", "_baml", "_types"],
        NamingConvention::PreserveCase,
    )
    .into_iter()
    .map(|(entry, name, _)| (entry.raw, name))
    .collect()
}

/// Candidate private view class name from the class's Python name and the
/// qualified interface text (including namespace segments and type arguments),
/// e.g. `_CyborgAsAnimal`, `_NumAsIntoString`, `_CAsAAnimal`.
fn view_name_candidate(class_py_name: &str, interface_text: &str) -> String {
    let suffix: String = interface_text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            chars.next().map_or_else(String::new, |c| {
                c.to_ascii_uppercase().to_string() + chars.as_str()
            })
        })
        .collect();
    format!("_{class_py_name}As{suffix}")
}

fn secondary_roles(function: &baml_sdkgen_types::Function) -> Vec<BindingRole> {
    let _ = function;
    Vec::new()
}

fn allocate(
    mut entries: Vec<Entry>,
    reserved: &[&str],
    convention: NamingConvention,
) -> Vec<(Entry, String, Option<IdentifierRenameReason>)> {
    entries.sort_by(|left, right| left.id.cmp(&right.id));
    let projected: Vec<(String, Option<IdentifierRenameReason>, bool)> = entries
        .iter()
        .map(|entry| {
            let spelled = match entry.case {
                Some(case) => convention.spell(&entry.raw, case),
                None => Cow::Borrowed(entry.raw.as_str()),
            };
            let (mut candidate, mut reason) = if entry.kind == "class field" {
                project_field_identifier(&spelled)
            } else {
                project_identifier(&spelled)
            };
            let protected = (entry.protected)(&candidate);
            if let Some(protected) = &protected {
                reason = Some(protected.clone());
                candidate.push('_');
            }
            // Legal authored spellings win over names that only project onto them.
            let authored = protected.is_none() && candidate == entry.raw;
            (candidate, reason, authored)
        })
        .collect();
    let mut allocated = allocate_distinct(
        projected
            .iter()
            .enumerate()
            .map(|(index, (candidate, _, authored))| Candidate {
                key: index,
                spelling: candidate.clone(),
                authored: *authored,
            })
            .collect(),
        reserved.iter().copied(),
    );
    entries
        .into_iter()
        .zip(projected)
        .enumerate()
        .map(|(index, (entry, (candidate, mut reason, _)))| {
            let generated = allocated
                .remove(&index)
                .expect("every candidate is allocated a spelling");
            if generated != candidate {
                reason = Some(IdentifierRenameReason::Collision);
            }
            (entry, generated, reason)
        })
        .collect()
}

pub(crate) const PYTHON_KEYWORDS: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class", "continue",
    "def", "del", "elif", "else", "except", "finally", "for", "from", "global", "if", "import",
    "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise", "return", "try", "while",
    "with", "yield",
];

pub(crate) fn is_python_keyword(value: &str) -> bool {
    PYTHON_KEYWORDS.contains(&value)
}

pub(crate) fn project_identifier(value: &str) -> (String, Option<IdentifierRenameReason>) {
    let mut generated = String::with_capacity(value.len().max(1));
    for (index, ch) in value.chars().enumerate() {
        if ch == '_' || ch.is_alphanumeric() && (index > 0 || ch.is_alphabetic()) {
            generated.push(ch);
        } else {
            generated.push('_');
        }
    }
    if generated.is_empty() {
        generated.push('_');
    }
    let mut reason = (generated != value).then_some(IdentifierRenameReason::InvalidIdentifier);
    if is_python_keyword(&generated) {
        generated.push('_');
        reason = Some(IdentifierRenameReason::PythonKeyword);
    }
    (generated, reason)
}

fn project_field_identifier(value: &str) -> (String, Option<IdentifierRenameReason>) {
    if value.starts_with('_') {
        let suffix = value.trim_start_matches('_');
        let (suffix, _) = project_identifier(if suffix.is_empty() { "field" } else { suffix });
        return (
            format!("field_{suffix}"),
            Some(IdentifierRenameReason::FrameworkProtected),
        );
    }
    project_identifier(value)
}

fn is_pydantic_protected(value: &str) -> bool {
    value.starts_with('_')
        || matches!(
            value,
            "model_config"
                | "model_fields"
                | "model_computed_fields"
                | "model_extra"
                | "model_fields_set"
                | "model_construct"
                | "model_copy"
                | "model_dump"
                | "model_dump_json"
                | "model_json_schema"
                | "model_parametrized_name"
                | "model_post_init"
                | "model_rebuild"
                | "model_validate"
                | "model_validate_json"
                | "model_validate_strings"
        )
}

fn is_reportable_user_name(name: &Name) -> bool {
    name.package().as_str() == "user" && !name.name().as_str().contains('$')
}

fn is_reportable_user_fqn(fqn: &str) -> bool {
    fqn.starts_with("user.") && !fqn.contains('$')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn is_python_identifier(value: &str) -> bool {
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first == '_' || first.is_alphabetic())
            && chars.all(|value| value == '_' || value.is_alphanumeric())
            && !is_python_keyword(value)
    }

    #[test]
    fn all_hard_keywords_project_to_identifiers() {
        for keyword in [
            "False", "None", "True", "and", "as", "assert", "async", "await", "break", "class",
            "continue", "def", "del", "elif", "else", "except", "finally", "for", "from", "global",
            "if", "import", "in", "is", "lambda", "nonlocal", "not", "or", "pass", "raise",
            "return", "try", "while", "with", "yield",
        ] {
            let (projected, reason) = project_identifier(keyword);
            assert_eq!(projected, format!("{keyword}_"));
            assert_eq!(reason, Some(IdentifierRenameReason::PythonKeyword));
            assert!(is_python_identifier(&projected));
        }
    }

    #[test]
    fn legal_spelling_wins_normalization_collision() {
        let entries = vec![
            Entry {
                id: "a".into(),
                raw: "foo-bar".into(),
                kind: "test".into(),
                fqn: "foo-bar".into(),
                case: None,
                protected: unprotected,
                report: true,
            },
            Entry {
                id: "z".into(),
                raw: "foo_bar".into(),
                kind: "test".into(),
                fqn: "foo_bar".into(),
                case: None,
                protected: unprotected,
                report: true,
            },
        ];
        let result = allocate(entries, &[], NamingConvention::PreserveCase);
        let by_raw: BTreeMap<_, _> = result
            .into_iter()
            .map(|(entry, generated, _)| (entry.raw, generated))
            .collect();
        assert_eq!(by_raw["foo_bar"], "foo_bar");
        assert_eq!(by_raw["foo-bar"], "foo_bar_");
    }

    #[test]
    fn leading_underscore_fields_get_a_non_private_candidate() {
        let (projected, reason) = project_field_identifier("_secret");
        assert_eq!(projected, "field_secret");
        assert_eq!(reason, Some(IdentifierRenameReason::FrameworkProtected));
    }

    #[test]
    fn opaque_methods_escape_only_the_wrappers_own_members() {
        let entries = [
            "_parse_final",
            "_handle",
            "_to_pyhandle",
            "__eq__",
            "__hidden",
        ]
        .into_iter()
        .map(|raw| Entry {
            id: raw.into(),
            raw: raw.into(),
            kind: "method".into(),
            fqn: raw.into(),
            case: Some(Case::Snake),
            protected: opaque_wrapper_member,
            report: true,
        })
        .collect();
        let by_raw: BTreeMap<_, _> = allocate(entries, &[], NamingConvention::PreserveCase)
            .into_iter()
            .map(|(entry, generated, _)| (entry.raw, generated))
            .collect();
        assert_eq!(by_raw["_parse_final"], "_parse_final");
        assert_eq!(by_raw["_handle"], "_handle_");
        assert_eq!(by_raw["_to_pyhandle"], "_to_pyhandle_");
        assert_eq!(by_raw["__eq__"], "__eq___");
        assert_eq!(by_raw["__hidden"], "__hidden_");
    }

    #[test]
    fn returned_callable_controls_preserve_authored_spellings() {
        let names = returned_param_names(
            ["_baml", "_baml_", "_types", "self", "class", "class_"]
                .into_iter()
                .map(String::from),
        );
        assert_eq!(names["_baml"], "_baml__");
        assert_eq!(names["_baml_"], "_baml_");
        assert_eq!(names["_types"], "_types_");
        assert_eq!(names["self"], "self_");
        assert_eq!(names["class"], "class__");
        assert_eq!(names["class_"], "class_");
    }
}
