//! Pool-wide analysis the emitters consume: which nominal types can be
//! emitted, where recursive class fields need `Box`, the Rust name of every
//! binding, and which types get serde impls under the generated crate's
//! `serde` feature.

use std::collections::{BTreeMap, HashMap, HashSet};

use baml_sdkgen_types::{
    Class, ClassCrossing, ClassProperty, Name, NamingConvention, Symbol, SymbolPool, Ty, UnionNamer,
};

use crate::{SkipWarning, names::RustNames};

/// Results of [`analyze`]. Emitters treat this as read-only context.
pub(crate) struct Analysis {
    /// Nominal types (classes and enums) that will be emitted. A
    /// reference to anything else in a signature or field makes the
    /// referencing symbol unsupported.
    pub(crate) emitted: HashSet<Name>,
    /// Strongly-connected-component id per emitted class and type alias.
    /// Two nodes in the same SCC form a containment cycle through non-heap
    /// fields; class and alias references between them are boxed at the
    /// field site.
    scc: HashMap<Name, usize>,
    /// The Rust spelling of every module, type, callable, field, variant
    /// and parameter.
    pub(crate) names: RustNames,
    /// Emitted type names per module path — the namespace synthesized
    /// union enums must not collide with.
    type_names_by_leaf: HashMap<Vec<String>, HashSet<String>>,
    /// The right-hand side of every emitted type alias that a statement
    /// spells by its body. The one recursive alias the SDK emits, the stdlib's
    /// `json`, exists as a declaration at run time and is spelled by name, so
    /// it is not here.
    alias_bodies: HashMap<Name, Ty>,
    /// Emitted recursive aliases (not `json`): a type of their own, spelled
    /// by name at run time. Those whose body is not a union are a struct
    /// around the body (`newtype_aliases`).
    recursive_aliases: HashMap<Name, Ty>,
    newtype_aliases: HashSet<Name>,
    /// The pool the analysis was made from: the shared union rules read it.
    pool: SymbolPool,
    /// Emitted classes and aliases whose values all have a JSON form
    /// serde can match to BAML's own (`baml.json`), so their Rust types
    /// get serde impls under the generated crate's `serde` feature.
    serde: HashSet<Name>,
    /// What each class's literal fields say about a JSON object, for unions
    /// to choose a member by.
    json_tags: HashMap<Name, JsonTag>,
    lacks_std_traits: HashSet<Name>,
    bridged: HashSet<Name>,
    /// How each class in the pool crosses the boundary, decided by the
    /// compiler once per declaration.
    crossings: HashMap<Name, ClassCrossing>,
    /// `baml.json.json` and the aliases whose chain ends at it: their Rust
    /// type is `baml_bridge::Json`, which reads a missing key as `null`
    /// only with `serde(default)`.
    json_aliases: HashSet<Name>,
    /// Which back end the SDK is generated for.
    pub(crate) backend: crate::Backend,
    /// Whether generated functions and methods are async or sync.
    pub(crate) client_mode: crate::ClientMode,
    /// The library's name of each interface-implementation method that is a
    /// plain method of its class (`<Dog as Animal>.greet`), by (class,
    /// method): native only.
    pub(crate) impl_library_names: HashMap<(Name, String), String>,
    /// The hidden inherent bindings interface traits call, by (class,
    /// method): native only.
    pub(crate) hidden_methods: HashSet<(Name, String)>,
    /// Per interface, its implementations' trait methods: native only.
    pub(crate) interface_traits: BTreeMap<Name, Vec<crate::projections::TraitImpl>>,
    /// Non-generic interfaces exposed as Bridge3 `<Name>Ref` handle structs: native only.
    pub(crate) interface_refs: BTreeMap<Name, baml_sdkgen_types::Interface>,
    /// The native back end's function and type tables, filled while
    /// emitting (empty for the bridge back end).
    pub(crate) native: crate::native::Tables,
}

impl Analysis {
    /// The pool the analysis was made from.
    pub(crate) fn pool(&self) -> &SymbolPool {
        &self.pool
    }

    pub(crate) fn is_emitted(&self, name: &Name) -> bool {
        self.emitted.contains(name)
    }

    /// Whether the alias `name` is `baml.json.json` or resolves to it.
    pub(crate) fn is_json_alias(&self, name: &Name) -> bool {
        self.json_aliases.contains(name)
    }

    /// Whether a field of `owner` referencing `target` sits on a
    /// containment cycle (and therefore needs `Box`).
    pub(crate) fn needs_box(&self, owner: &Name, target: &Name) -> bool {
        match (self.scc.get(owner), self.scc.get(target)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// The right-hand side of an emitted type alias a statement spells by
    /// its body.
    pub(crate) fn alias_body(&self, name: &Name) -> Option<&Ty> {
        self.alias_bodies.get(name)
    }

    /// The shared union rules over this pool (names, member numbers).
    pub(crate) fn union_namer(&self) -> UnionNamer<'_> {
        UnionNamer::new(&self.pool)
    }

    /// Whether `name` is an emitted recursive alias other than `json`.
    pub(crate) fn is_recursive_alias(&self, name: &Name) -> bool {
        self.recursive_aliases.contains_key(name)
    }

    /// The body of an emitted recursive alias other than `json`.
    pub(crate) fn recursive_body(&self, name: &Name) -> Option<&Ty> {
        self.recursive_aliases.get(name)
    }

    /// Every emitted recursive alias other than `json`, with its body.
    pub(crate) fn recursive_aliases(&self) -> impl Iterator<Item = (&Name, &Ty)> {
        self.recursive_aliases.iter()
    }

    /// Whether the recursive alias `name` is a struct around its body (its
    /// body is not a union).
    pub(crate) fn is_newtype_alias(&self, name: &Name) -> bool {
        self.newtype_aliases.contains(name)
    }

    /// Emitted type names in a module.
    pub(crate) fn type_names_in(&self, leaf: &[String]) -> HashSet<String> {
        self.type_names_by_leaf
            .get(leaf)
            .cloned()
            .unwrap_or_default()
    }

    /// How the class `name` crosses the boundary, when the pool declares it.
    pub(crate) fn crossing(&self, name: &Name) -> Option<ClassCrossing> {
        self.crossings.get(name).copied()
    }

    /// Whether the emitted class `name` derives serde's traits.
    pub(crate) fn derives_serde(&self, name: &Name) -> bool {
        self.serde.contains(name)
    }

    /// The classes a value of `ty` can be, through aliases and unions, each
    /// with what its literal fields say about a JSON object.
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

    /// The literal `ty` is, through any chain of aliases.
    pub(crate) fn literal_of<'a>(&'a self, ty: &'a Ty) -> Option<&'a baml_base::Literal> {
        literal_through_aliases(ty, &self.alias_bodies)
    }

    /// Whether the Rust type for `ty` implements serde's traits under the
    /// `serde` feature.
    pub(crate) fn has_serde(&self, ty: &Ty) -> bool {
        has_serde(ty, &self.serde)
    }

    pub(crate) fn has_std_traits(&self, ty: &Ty) -> bool {
        has_std_traits(
            ty,
            &self.lacks_std_traits,
            &self.bridged,
            self.backend == crate::Backend::Native,
        )
    }
}

/// How a class's instances appear to a Rust host, decided by the class's
/// [`ClassCrossing`].
pub(crate) enum ClassShape<'a> {
    /// Plain data: a struct the host reads and builds by these fields.
    Fields(&'a [ClassProperty]),
    /// The engine's instance, held by reference: its declared fields are the
    /// runtime's own internals and never reach the host.
    Opaque,
    /// A capability or value with a crossing of its own (`ai.stream.Stream`,
    /// `ai.FunctionSpec`, `ai.Prompt`, `baml.host.Value`): a `baml_bridge`
    /// type stands in wherever a type names the class, so the class itself
    /// emits nothing.
    Bridged,
    /// A media wrapper, carried by its own wire arm.
    Media,
}

impl<'a> ClassShape<'a> {
    /// The fields a host sees: none for a class that does not cross by its
    /// fields.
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

/// Analyze the pool. Returns the analysis plus one warning per skipped
/// class or type alias (functions warn separately at emission time).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn analyze(
    pool: &SymbolPool,
    convention: NamingConvention,
) -> (Analysis, Vec<SkipWarning>) {
    analyze_for(
        pool,
        convention,
        crate::ClientMode::Async,
        crate::Backend::Native,
    )
}

/// [`analyze`] for a back end. The native back end skips, in the same
/// fixpoint, what its library cannot carry yet: classes that cross as
/// handles (opaque, streams, specs, prompts, host values), generic classes,
/// and the recursive `json` alias. It accepts `unknown` fields, which cross
/// self-describing as `baml_bridge::Value`.
pub(crate) fn analyze_for(
    pool: &SymbolPool,
    convention: NamingConvention,
    client_mode: crate::ClientMode,
    backend: crate::Backend,
) -> (Analysis, Vec<SkipWarning>) {
    let native = backend == crate::Backend::Native;
    let mut warnings = Vec::new();
    let namer = UnionNamer::new(pool);

    // Deterministic iteration everywhere: sort by Name.
    let mut classes: Vec<(&Name, &baml_sdkgen_types::Class)> = Vec::new();
    let mut aliases: Vec<(&Name, &baml_sdkgen_types::TypeAlias)> = Vec::new();
    let mut enums: HashSet<Name> = HashSet::new();
    let mut interfaces: Vec<Name> = Vec::new();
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
            // The pool keeps only the interfaces a typed projection names
            // (`projections::rust_view`): each is emitted as a trait.
            Symbol::Interface(_) => interfaces.push(name.clone()),
            Symbol::Function(_) => {}
        }
    }
    classes.sort_by_key(|(name, _)| *name);
    aliases.sort_by_key(|(name, _)| *name);

    // Per-class field requirements: either a list of nominal types the
    // fields reference, or the reason the class is structurally
    // unsupported.
    let mut deps: BTreeMap<&Name, Vec<Name>> = BTreeMap::new();
    let mut alive: HashSet<Name> = HashSet::new();
    // Classes a `baml_bridge` type represents: a reference to one is
    // representable though the class itself emits nothing.
    let mut bridged: HashSet<Name> = HashSet::new();
    // Native handle classes: no serde impls (their fields are never read).
    let mut native_handles: HashSet<Name> = HashSet::new();
    for (name, class) in &classes {
        // `$`-named types are not representable as Rust identifiers —
        // same filter the function emitter applies.
        if name.name().as_str().contains('$') {
            warnings.push(SkipWarning::new(
                name,
                "`$`-named types are not representable as Rust identifiers",
            ));
            continue;
        }
        // A generic class emits as a `<T: BamlValue>` struct: its own type
        // params come into scope, so a `Ty::TypeVar` naming one is a
        // representable field (it resolves to that Rust generic parameter).
        let class_params: Vec<&str> = class
            .generic_params
            .iter()
            .map(baml_base::Name::as_str)
            .collect();
        let shape = ClassShape::of(class);
        // On the native back end only an opaque class (a `rust class`)
        // crosses as a handle: its fields are never read, so they need no
        // Rust type. Every other class crosses by its fields, underscore
        // fields included.
        let native_handle = native
            && class_params.is_empty()
            && matches!(shape, ClassShape::Opaque)
            && name.to_string() != "baml.errors.HostCallable";
        if native {
            let reason = match shape {
                ClassShape::Bridged
                    if class.crossing != baml_sdkgen_types::ClassCrossing::HostValue =>
                {
                    Some(
                        "native back end: the class crosses as a stream, prompt or function \
                         spec, which the library cannot carry"
                            .to_string(),
                    )
                }
                // A generic class crosses by its fields, its type arguments
                // given by the instantiation it appears in. An opaque one
                // would cross as a handle, which cannot name its type
                // arguments to the library.
                ClassShape::Opaque if !class_params.is_empty() => {
                    Some("native back end: a generic class that crosses as a handle".to_string())
                }
                _ => None,
            };
            if let Some(reason) = reason {
                warnings.push(SkipWarning::new(name, reason));
                continue;
            }
        }
        if native_handle {
            native_handles.insert((*name).clone());
            deps.insert(name, Vec::new());
            alive.insert((*name).clone());
            continue;
        }
        let properties = match shape {
            ClassShape::Fields(properties) => properties,
            ClassShape::Opaque => &[],
            ClassShape::Bridged => {
                bridged.insert((*name).clone());
                continue;
            }
            ClassShape::Media => {
                // BUG: a media value has no Rust representation yet (the
                // `media_value` wire arm has no `baml_bridge` type), so a
                // media wrapper emits nothing and any signature naming one
                // skips.
                warnings.push(SkipWarning::new(
                    name,
                    "media values have no Rust representation yet",
                ));
                continue;
            }
        };
        let mut class_deps = Vec::new();
        let unsupported = properties.iter().find_map(|prop| {
            field_deps(&prop.ty, &class_params, native, &namer, &mut class_deps)
                .err()
                .map(|reason| (prop.name.as_str(), reason))
        });
        match unsupported {
            Some((field, reason)) => {
                warnings.push(SkipWarning::new(name, format!("field `{field}`: {reason}")));
            }
            None => {
                // Every type parameter must appear in some field in a
                // *non-recursive* position. An entirely unused param is an
                // `E0392`; a param used only inside the class's own recursive
                // references (`GNode<T> { children: GNode<T>[] }`) is the
                // "type parameter is only used recursively" error — Rust
                // cannot determine its variance. Either way the struct would
                // not compile, and PhantomData would leak into the public
                // struct literal, so skip (fail closed). An opaque class's
                // parameters say what its instance is, through a private
                // marker, so it needs no field to use them.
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

    // Type aliases join the same fixpoint. Alias references stay nominal in
    // the pool, so the alias items are the SDK-surface representation of
    // the user's named types; only recursive aliases (unrepresentable as a
    // plain Rust `type`) and structurally unsupported right-hand sides skip.
    for (name, alias) in &aliases {
        if name.name().as_str().contains('$') {
            warnings.push(SkipWarning::new(
                name,
                "`$`-named types are not representable as Rust identifiers",
            ));
            continue;
        }
        // The stdlib's recursive `json` alias maps onto `baml_bridge::Json`
        // rather than a Rust `type` of its expansion, so it is always
        // representable and depends on nothing.
        if crate::translate_ty::is_canonical_json(name) {
            deps.insert(name, Vec::new());
            alive.insert((*name).clone());
            continue;
        }
        // A recursive alias is a type of its own: of a union, the union's
        // enum breaks the cycle and the alias names it; of anything else, a
        // struct around the body. Either holds its self-references behind a
        // list or a map, or it would have no finite size.
        if alias.recursive
            && let Some(reason) = inline_recursion(name, &alias.resolves_to, &namer)
        {
            warnings.push(SkipWarning::new(name, reason));
            continue;
        }
        let mut alias_deps = Vec::new();
        // Aliases carry no type parameters of their own in the current
        // scope, so no TypeVar is ever in scope for their right-hand side.
        match field_deps(&alias.resolves_to, &[], native, &namer, &mut alias_deps) {
            Err(reason) => warnings.push(SkipWarning::new(name, reason)),
            Ok(()) => {
                deps.insert(name, alias_deps);
                alive.insert((*name).clone());
            }
        }
    }

    // Fixpoint: a class or alias referencing a skipped (or absent)
    // nominal type is itself skipped. Enums never skip, so only
    // class/alias deps can fail.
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

    // Greatest fixpoint, so recursive types keep their impls: start from
    // every emitted class and alias, then drop each one holding a type
    // without serde impls until nothing changes. Classes from BAML's
    // bundled packages never start in: many render through a
    // `baml.ToJson` override (`baml.time.PlainDate` is a date string),
    // which a derive cannot follow, and some are `baml_bridge` handles.
    let serde_candidates: Vec<(&Name, Vec<&Ty>)> = classes
        .iter()
        .filter(|(name, _)| !baml_base::LangPackage::is_manifest_name(name.package().as_str()))
        .map(|(name, class)| (*name, class.properties.iter().map(|p| &p.ty).collect()))
        .chain(
            aliases
                .iter()
                .map(|(name, alias)| (*name, vec![&alias.resolves_to])),
        )
        .filter(|(name, _)| emitted.contains(*name) && !native_handles.contains(*name))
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
                        .all(|ty| has_std_traits(ty, &lacks_std_traits, &bridged, native))
            })
            .map(|(name, _)| *name)
            .collect();
        if lacking.is_empty() {
            break;
        }
        lacks_std_traits.extend(lacking.into_iter().cloned());
    }

    // Containment graph over emitted classes and type aliases: an edge per
    // class or alias reference reachable without crossing a heap-indirected
    // container (`Vec`, `Map`); those already break cycles, so only
    // direct/optional references participate. A Rust `type` alias holds its
    // target inline, so `type Part = Text | Extra` with `class Extra { part
    // Part }` is a cycle through the alias.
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

    emitted.extend(interfaces);
    let names = RustNames::build_for(pool, &emitted, convention, backend);

    // Emitted type names per module, for synthesized-name de-collision.
    let mut type_names_by_leaf: HashMap<Vec<String>, HashSet<String>> = HashMap::new();
    for (name, symbol) in pool {
        if matches!(
            symbol,
            Symbol::Class(_) | Symbol::Enum(_) | Symbol::TypeAlias(_) | Symbol::Interface(_)
        ) && emitted.contains(name)
        {
            type_names_by_leaf
                .entry(names.module_path(name).to_vec())
                .or_default()
                .insert(names.type_name(name).to_string());
        }
    }

    let recursive_aliases: HashMap<Name, Ty> = aliases
        .iter()
        .filter(|(name, alias)| {
            alias.recursive
                && emitted.contains(*name)
                && !crate::translate_ty::is_canonical_json(name)
        })
        .map(|(name, alias)| ((*name).clone(), alias.resolves_to.clone()))
        .collect();
    let newtype_aliases: HashSet<Name> = aliases
        .iter()
        .filter(|(name, alias)| {
            recursive_aliases.contains_key(*name)
                && namer.shape(&alias.resolves_to).members.len() < 2
        })
        .map(|(name, _)| (*name).clone())
        .collect();
    let alias_bodies = aliases
        .iter()
        .filter(|(name, _)| {
            emitted.contains(*name)
                && !crate::translate_ty::is_canonical_json(name)
                && !recursive_aliases.contains_key(*name)
        })
        .map(|(name, alias)| ((*name).clone(), alias.resolves_to.clone()))
        .collect();
    // Aliases of `json`, through any chain of aliases.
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
            recursive_aliases,
            newtype_aliases,
            pool: pool.clone(),
            serde,
            json_tags,
            lacks_std_traits,
            bridged,
            crossings: classes
                .iter()
                .map(|(name, class)| ((*name).clone(), class.crossing))
                .collect(),
            json_aliases,
            backend,
            client_mode,
            impl_library_names: HashMap::new(),
            hidden_methods: HashSet::new(),
            interface_traits: BTreeMap::new(),
            interface_refs: BTreeMap::new(),
            native: crate::native::Tables::default(),
        },
        warnings,
    )
}

/// Collect the nominal types a field type references, or the reason the
/// type cannot be represented. `generic_params` are the enclosing generic
/// class's own type parameters, in scope for its fields (a `Ty::TypeVar`
/// naming one is representable). Mirrors the supported subset of
/// `translate_ty` — the two must agree, and the emission path re-checks
/// through `translate_ty` so a disagreement fails codegen loudly rather
/// than emitting broken code.
fn field_deps(
    ty: &Ty,
    generic_params: &[&str],
    native: bool,
    namer: &UnionNamer<'_>,
    deps: &mut Vec<Name>,
) -> Result<(), String> {
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Uint8Array => Ok(()),
        Ty::List(inner) => field_deps(inner, generic_params, native, namer, deps),
        Ty::Map { key, value, .. } => {
            match key.as_ref() {
                Ty::String => {}
                other => return Err(format!("unsupported map key type: {other}")),
            }
            field_deps(value, generic_params, native, namer, deps)
        }
        Ty::Union(items) => {
            // A union is its flat members (aliases and nested unions
            // spliced, `null` taken out), except that `json` is one member.
            let has_json = items.iter().any(|item| is_json_member(item, namer));
            let arms: Vec<Ty> = if has_json {
                crate::unions::strip_null(items).0
            } else {
                namer.shape(ty).members.into_iter().map(|m| m.ty).collect()
            };
            match arms.as_slice() {
                // Pure optionality (or the degenerate all-null union).
                [] => Ok(()),
                [only] => field_deps(only, generic_params, native, namer, deps),
                arms => {
                    if let Some(reason) = crate::unions::shape_error(arms) {
                        return Err(reason);
                    }
                    if has_json {
                        return Err(if native {
                            "native back end: a union with a `json` member and other members"
                                .to_string()
                        } else {
                            "unsupported union member: baml.json.json alongside other members (it \
                             overlaps them on the wire)"
                                .to_string()
                        });
                    }
                    for arm in arms {
                        field_deps(arm, generic_params, native, namer, deps)?;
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
                field_deps(item, generic_params, native, namer, deps)?;
            }
            Ok(())
        }
        // A class reference depends on the class item; its concrete type
        // arguments are themselves types that must be representable (a
        // generic argument referencing a skipped type poisons this field).
        Ty::Class(name, args) => {
            deps.push(name.clone());
            for arg in args {
                field_deps(arg, generic_params, native, namer, deps)?;
            }
            Ok(())
        }
        // An enum-variant type (`Sentiment.Positive`) drops its tag to the
        // enum, so it depends on the same enum item.
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            deps.push(name.clone());
            Ok(())
        }
        // `baml.json.json` is `baml_bridge::Json`, with or without its
        // alias item in the pool.
        Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => Ok(()),
        // Alias references: representable iff the alias item itself is
        // emitted.
        Ty::TypeAlias(name) => {
            deps.push(name.clone());
            Ok(())
        }
        // A TypeVar naming one of the enclosing generic class's own params
        // is representable (it becomes that Rust generic parameter); any
        // other TypeVar is not.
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
        // On the native back end an `unknown` crosses self-describing.
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } if native => Ok(()),
        Ty::Unknown | Ty::AssociatedTypeProjection { .. } => {
            Err("unsupported type: unknown".to_string())
        }
        // On the native back end a function value inside a value is its
        // handle (`BamlFunction`), callable from the host and sent back as
        // itself: its parts must be representable.
        Ty::Function {
            params,
            ret,
            throws,
        } if native => {
            for param in params {
                field_deps(&param.ty, generic_params, native, namer, deps)?;
            }
            field_deps(ret, generic_params, native, namer, deps)?;
            match throws.as_ref() {
                Ty::Never => Ok(()),
                throws => field_deps(throws, generic_params, native, namer, deps),
            }
        }
        Ty::Function { .. } => Err("unsupported type: function".to_string()),
        Ty::Future(val, throws) if native => {
            field_deps(val, generic_params, native, namer, deps)?;
            match throws.as_ref() {
                Ty::Never => Ok(()),
                throws => field_deps(throws, generic_params, native, namer, deps),
            }
        }
        Ty::Future(..) => Err("unsupported type: future handle".to_string()),
        Ty::Interface(..) => Err("unsupported type: interface".to_string()),
        Ty::Type => Err("unsupported type: reflect.Type metatype".to_string()),
        Ty::Resource => Err("unsupported type: resource handle".to_string()),
        Ty::PromptAst => Err("unsupported type: prompt AST".to_string()),
        Ty::Never => Err("unsupported type: never".to_string()),
    }
}

/// What a class's literal fields say about a JSON object: the union member
/// a value is, as the engine picks it in `baml.json`.
#[derive(Clone)]
pub(crate) struct JsonTag {
    /// Each literal field's JSON key and value.
    pub(crate) literals: Vec<(String, baml_base::Literal)>,
    /// A `@json.fallback` class is the member no other member's tag matches.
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

/// The literal `ty` is, through any chain of aliases.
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

/// The key a class field goes by in JSON.
pub(crate) fn json_key(prop: &ClassProperty) -> &str {
    prop.json_rename.as_deref().unwrap_or(prop.name.as_str())
}

pub(crate) const STD_MAX_TUPLE_ARITY: usize = 12;

const SERDE_MAX_TUPLE_ARITY: usize = 16;

fn has_std_traits(ty: &Ty, lacking: &HashSet<Name>, bridged: &HashSet<Name>, native: bool) -> bool {
    let all = |items: &[Ty]| {
        items
            .iter()
            .all(|item| has_std_traits(item, lacking, bridged, native))
    };
    match ty {
        Ty::Tuple(items) => items.len() <= STD_MAX_TUPLE_ARITY && all(items),
        Ty::List(inner) => has_std_traits(inner, lacking, bridged, native),
        Ty::Map { value, .. } => has_std_traits(value, lacking, bridged, native),
        Ty::Union(items) => all(items),
        Ty::Class(name, _) if bridged.contains(name) => true,
        Ty::Class(name, args) => !lacking.contains(name) && all(args),
        Ty::TypeAlias(name) => !lacking.contains(name),
        // The native `BamlFunction` is `Debug`, `Clone` and `PartialEq`
        // (one function value, one handle); the bridge back end's is not.
        Ty::Function { .. } => native,
        _ => true,
    }
}

/// Whether the Rust type `translate_ty` produces for `ty` implements
/// serde's traits in the JSON shape BAML's own `baml.json` uses, given the
/// classes and aliases that do (`serde`).
fn has_serde(ty: &Ty, serde: &HashSet<Name>) -> bool {
    match ty {
        Ty::Int | Ty::Float | Ty::String | Ty::Bool | Ty::Null | Ty::TypeVar(_) => true,
        Ty::Enum(_) | Ty::EnumVariant(..) => true,
        // A literal widens to its base primitive.
        Ty::Literal(literal, ..) => !matches!(literal, baml_base::Literal::Bigint(_)),
        // `uint8array` has no JSON form in BAML. A `bigint` is a JSON
        // number of any size there, but `BigInt`'s own serde form is a
        // `[sign, digits]` pair.
        Ty::Bigint | Ty::Uint8Array => false,
        Ty::List(inner) => has_serde(inner, serde),
        Ty::Map { value, .. } => has_serde(value, serde),
        Ty::Tuple(items) if items.len() > SERDE_MAX_TUPLE_ARITY => false,
        Ty::Union(items) | Ty::Tuple(items) => items.iter().all(|item| has_serde(item, serde)),
        Ty::Class(name, args) => {
            serde.contains(name) && args.iter().all(|arg| has_serde(arg, serde))
        }
        // `baml_bridge::Json` is `serde_json::Value`: its serde form is the
        // JSON value itself.
        Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name) => true,
        Ty::TypeAlias(name) => serde.contains(name),
        // Functions, handles and opaque values have no JSON form.
        Ty::Media(_)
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

/// Collect every `TypeVar` name used in a *non-recursive* position — one
/// not reached solely as a type argument of a `self_name` self-reference.
/// Rust requires a struct type parameter to appear at least once outside
/// the struct's own recursive occurrences to fix its variance; a param
/// seen only inside `self_name<…>` fails that rule.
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
        // A recursive self-reference does not constrain its args' variance,
        // so type vars appearing only there do not count as used. Arguments
        // of a *different* generic class do count (that class's definition
        // pins their variance).
        Ty::Class(name, args) if name != self_name => args
            .iter()
            .for_each(|arg| collect_non_recursive_type_vars(arg, self_name, used)),
        _ => {}
    }
}

/// Collect emitted class and type-alias references reachable without
/// crossing `Vec` / `Map` (heap indirection already breaks the containment
/// cycle there).
fn non_heap_class_refs<'a>(
    ty: &'a Ty,
    emitted: &HashSet<Name>,
    enums: &HashSet<Name>,
    out: &mut Vec<&'a Name>,
) {
    match ty {
        // A class reference is a containment edge whether or not it is
        // generic; a generic instance stores its arguments inline, so those
        // arguments continue the walk (an inline same-SCC argument, e.g.
        // `GenericBox<Self>`, is a cycle too).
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
        // Heap-indirected containers end the walk.
        Ty::List(..) | Ty::Map { .. } => {}
        // An alias is a node of its own; its edges are what its target
        // holds inline.
        Ty::TypeAlias(name) if emitted.contains(name) => out.push(name),
        _ => {}
    }
}

/// Iterative Tarjan SCC over the containment graph. Only classes on an
/// actual cycle matter, but assigning every node an SCC id keeps
/// `needs_box` a plain id comparison (a lone class is its own singleton
/// component, and a self-loop shares its id with itself trivially — the
/// self-loop case is why edges to the owner itself must also be present).
fn compute_sccs(edges: &BTreeMap<&Name, Vec<&Name>>) -> HashMap<Name, usize> {
    // Tarjan needs an explicit stack to avoid recursing on user-sized
    // graphs. State per node: index, lowlink, on-stack flag.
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
    // A singleton component only counts as a cycle when it has a
    // self-loop; give non-self-looping singletons unique ids by default
    // (which `needs_box` compares as inequality anyway) — the id equality
    // test then exactly answers "is there a containment cycle".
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
        // Explicit DFS frame: (node, next child index to visit).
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
                // Node finished: propagate lowlink to the parent frame and
                // pop a component when this node is its root.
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
                    // Multi-member components are cycles; singletons only
                    // with a self-loop. Non-cyclic nodes get no entry, so
                    // `needs_box` is false for them.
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

/// Whether `ty` is `json` as a union member: the alias itself, an alias of
/// it, or a nested union that holds it.
fn is_json_member(ty: &Ty, namer: &UnionNamer<'_>) -> bool {
    fn json(ty: &Ty) -> bool {
        matches!(ty, Ty::TypeAlias(name) if crate::translate_ty::is_canonical_json(name))
    }
    match ty {
        Ty::TypeAlias(_) => json(&namer.canonical(ty)),
        Ty::Union(items) => items.iter().any(|item| is_json_member(item, namer)),
        _ => json(ty),
    }
}

/// Why the recursive alias `name` cannot be a Rust type, if it cannot: a
/// recursive alias reached from its body outside a list or a map would be
/// held inline, with no finite size.
fn inline_recursion(name: &Name, body: &Ty, namer: &UnionNamer<'_>) -> Option<String> {
    fn walk(ty: &Ty, heap: bool, namer: &UnionNamer<'_>, found: &mut Option<String>) {
        match ty {
            Ty::TypeAlias(alias) if namer.is_recursive_alias(alias) => {
                if !heap && found.is_none() {
                    *found = Some(format!(
                        "recursive alias `{alias}` is held inline (outside a list or a map), \
                         which has no finite size"
                    ));
                }
            }
            Ty::List(inner) => walk(inner, true, namer, found),
            Ty::Map { key, value } => {
                walk(key, true, namer, found);
                walk(value, true, namer, found);
            }
            Ty::Union(items) | Ty::Tuple(items) | Ty::Class(_, items) => {
                for item in items {
                    walk(item, heap, namer, found);
                }
            }
            _ => {}
        }
    }
    let mut found = None;
    // A union's members are what its enum holds: a member that is itself a
    // recursive alias is spliced, not held.
    let held: Vec<Ty> = match namer.shape(body) {
        shape if shape.members.len() >= 2 => shape.members.into_iter().map(|m| m.ty).collect(),
        _ => vec![body.clone()],
    };
    for member in &held {
        match member {
            // `type Nested = Nested[]`: the struct holds its body.
            Ty::TypeAlias(alias) if alias == name => {
                found = Some(format!("recursive alias `{alias}` is its own body"));
            }
            member => walk(member, false, namer, &mut found),
        }
    }
    found
}
