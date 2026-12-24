use std::collections::HashSet;

use crate::{CodegenTypeError, Ty};

pub type SymbolPool = std::collections::HashMap<super::Name, Symbol>;

#[derive(Clone, Debug, PartialEq)]
pub enum Symbol {
    Function(Function),
    Class(Class),
    Enum(Enum),
    TypeAlias(TypeAlias),
    /// A BAML interface with its associated types and the implementations
    /// the program's packages declare. No generator has to emit it: it is
    /// the table a generator reads to type an associated-type projection
    /// (`T.Item`).
    Interface(Interface),
}

/// Source or deterministic row-order origin of a symbol.
///
/// IDE/AST-backed pools populate `source_file_path` and `span_start` from the
/// defining `.baml` file; `.bmeta`-backed pools (`baml_sdkpool`) omit checkout
/// file paths and byte offsets for reproducibility and instead use `""` with
/// deterministic row ordinals as the secondary sort key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Origin {
    /// Path of the defining `.baml` file relative to `baml_src/` (or `""` for
    /// `.bmeta`-backed pools).
    pub source_file_path: String,
    /// Byte offset of the symbol's definition start within that file (or a
    /// deterministic row ordinal for `.bmeta`-backed pools). Used as the
    /// secondary sort key when ordering symbols inside an emitter leaf.
    pub span_start: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Function {
    pub name: baml_base::Name,
    /// `TypeVar`s declared on this function. Empty for non-generic functions.
    /// Mirrors AST `FunctionDef.generic_params`. Inner `Ty::TypeVar`
    /// references in `arguments` / `return_type` resolve against this list.
    pub generic_params: Vec<baml_base::Name>,
    pub docstring: Option<String>,
    pub arguments: Vec<FunctionArgument>,
    pub return_type: super::Ty,

    /// The function's inferred throws contract as a resolved `Ty`, or `None`
    /// when the function throws nothing (`callable_throws` → `Never`). A
    /// declared `throws` clause, when present, wins over inference; otherwise
    /// this is the inferred escaping-throws set. A `throws A | B` resolves to
    /// `Ty::Union([A, B])`. Generators derive the unqualified leaf names from
    /// this for the `Raises:` docstring block (32d).
    pub throws: Option<super::Ty>,

    // TODO: add other APIs here that impact code-gen
    pub watchers: Vec<(baml_base::Name, super::Ty)>,

    /// Source-origin info: the defining `.baml` file and byte span start.
    /// Used by the emitter to order symbols deterministically within a leaf.
    pub origin: Origin,
}

/// A direct `requires` target on an interface (`interface Child<T> requires Parent<T>`).
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceRequirement {
    pub name: super::Name,
    pub args: Vec<super::Ty>,
}

/// A BAML interface: the table behind an associated-type projection
/// (`T.Item` with `T extends Source`).
#[derive(Clone, Debug, PartialEq)]
pub struct Interface {
    pub name: super::Name,
    /// The interface's own generic parameters (`Converter<T>`), in
    /// declaration order. `Self` is not among them.
    pub generic_params: Vec<baml_base::Name>,
    /// Its associated types, in declaration order.
    pub associated_types: Vec<AssociatedType>,
    /// The name its methods' signatures give the implementing type
    /// (`Self`).
    pub self_param: baml_base::Name,
    /// Direct interfaces that this interface `requires`, with their generic arguments.
    pub requires: Vec<InterfaceRequirement>,
    /// Its methods, required and default, in declaration order; their
    /// signatures over `self_param` and `generic_params`.
    pub methods: Vec<InterfaceMethod>,
    /// Every implementation of it in the program, in package order, then
    /// in each package's order.
    pub implementations: Vec<Implementation>,
    pub origin: Origin,
}

/// An interface's associated type (`type Item;`).
#[derive(Clone, Debug, PartialEq)]
pub struct AssociatedType {
    pub name: baml_base::Name,
    /// The interface its value must implement, when it is bounded.
    pub bound: Option<super::InterfaceBound>,
    pub default: Option<super::Ty>,
}

/// One implementation of an interface: the implementor's pattern and what
/// it binds each associated type to.
#[derive(Clone, Debug, PartialEq)]
pub struct Implementation {
    /// The implementing type. For a generic implementation
    /// (`impl<T> Source for Box<T>`) it holds `Ty::TypeVar`s of
    /// `generic_params`.
    pub for_ty: super::Ty,
    /// The implementation's own generic parameters, in declaration order.
    pub generic_params: Vec<baml_base::Name>,
    /// The interface's generic arguments it implements (`Converter<int>`).
    pub interface_args: Vec<super::Ty>,
    /// Each associated type's binding (`type Item = string`), by name. Over
    /// `generic_params` for a generic implementation.
    pub associated_types: Vec<(baml_base::Name, super::Ty)>,
    /// The implementation's methods: those it writes, then the interface's
    /// defaults it does not write, instantiated for it. How a host reaches
    /// each one is [`ImplementationMethod::access`].
    pub methods: Vec<ImplementationMethod>,
}

/// One method of an interface.
#[derive(Clone, Debug, PartialEq)]
pub struct InterfaceMethod {
    /// The signature; for an instance method `self` is not among the
    /// arguments, as for a class's instance methods.
    pub function: Function,
    pub is_instance: bool,
    /// The interface gives a body (a default method).
    pub default: bool,
}

/// One method of an implementation, as a host may call it on the class.
#[derive(Clone, Debug, PartialEq)]
pub struct ImplementationMethod {
    /// The signature, over the implementation's own type parameters; for an
    /// instance method `self` is not among the arguments.
    pub function: Function,
    pub is_instance: bool,
    /// The body is the interface's default (the implementation does not
    /// write the method).
    pub default: bool,
    /// Whether `obj.method()` reaches it in BAML, so the host offers it as a
    /// plain method of the class; otherwise only through the interface's
    /// view (BAML's `obj.upcast<Interface>().method()`).
    pub access: MethodAccess,
}

/// How a host reaches an implementation's method, by BAML's own rule for
/// `obj.method()` on a class ([`resolve_method_access`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MethodAccess {
    /// A plain method of the class: one interface gives the name and the
    /// class has no own method of it.
    Plain,
    /// Only through the interface's view: the class's own method takes the
    /// plain name.
    ViewOwnMethod,
    /// Only through the interface's view: two or more of the class's
    /// implementations give the name (BAML rejects `obj.method()`, E0121),
    /// whether or not the class has its own method of that name.
    ViewAmbiguous,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FunctionArgument {
    pub name: baml_base::Name,
    pub docstring: Option<String>,
    pub ty: super::Ty,
    pub default: Option<FunctionArgumentDefault>,
    /// True for compiler-injected parameters (`on_event` on LLM functions and
    /// their `@stream` companions; the injected `client` never reaches the
    /// pool). Generators that cannot represent an injected parameter's type
    /// may omit it — its default fills in at the VM boundary — but must never
    /// drop a user-declared parameter, whatever its name or shape.
    pub injected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum FunctionArgumentDefault {
    Null,
    Literal(DefaultLiteral),
    Expression { source: Option<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum DefaultLiteral {
    Scalar(baml_base::Literal),
    EmptyList,
    EmptyMap,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Class {
    pub name: super::Name,
    /// `TypeVar`s declared on this class. Empty for non-generic classes.
    /// Mirrors AST `ClassDef.generic_params`. Inner `Ty::TypeVar`
    /// references in `properties` / methods resolve against this list.
    pub generic_params: Vec<baml_base::Name>,
    pub docstring: Option<String>,
    pub properties: Vec<ClassProperty>,
    /// How an instance crosses the host boundary: a host builds and reads a
    /// `Fields` class as plain data; any other is the engine's own, held by
    /// reference (a capability) or carried as its own wire value (media, a
    /// prompt), and never built by a host.
    pub crossing: baml_type::ClassCrossing,
    /// `@@json.omit_nulls`: optional fields holding `null` are not written. A
    /// `json` field keeps its `null`.
    pub json_omit_nulls: bool,
    /// Static methods on this class. Source-declaration order is
    /// preserved by the pool builder; the emitter sorts at fan-out
    /// time. Static vs. instance is encoded structurally — kind is
    /// implied by which vec the method lives in.
    pub static_methods: Vec<Function>,
    /// Instance methods on this class. The receiver (`self`) is **not**
    /// in `Function::arguments` — it's a Python convention prepended at
    /// render time.
    pub instance_methods: Vec<Function>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassProperty {
    pub name: baml_base::Name,
    pub docstring: Option<String>,
    pub ty: super::Ty,
    /// `@json.rename`: the field's JSON key.
    pub json_rename: Option<String>,
    /// `@json.flatten`: the field holds every key no other field took.
    pub json_flatten: bool,
    /// `@json.fallback`: the field holds the whole object, and its class is
    /// the union member no other member's literals match.
    pub json_fallback: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Enum {
    pub name: super::Name,
    pub docstring: Option<String>,
    pub variants: Vec<EnumVariant>,
    pub origin: Origin,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EnumVariant {
    pub name: baml_base::Name,
    pub docstring: Option<String>,
    pub value: String,
    /// `@json.rename`: the variant's JSON string.
    pub json_rename: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TypeAlias {
    pub name: super::Name,
    pub resolves_to: super::Ty,
    /// Whether this type alias is recursive (i.e., references itself).
    pub recursive: bool,
    pub origin: Origin,
}

impl Symbol {
    pub fn walk_all_unions(&self) -> HashSet<super::Ty> {
        match self {
            Symbol::Function(function) => function.walk_all_unions(),
            Symbol::Class(class) => class.walk_all_unions(),
            Symbol::Enum(_) => HashSet::default(),
            Symbol::TypeAlias(type_alias) => type_alias.walk_all_unions(),
            Symbol::Interface(_) => HashSet::default(),
        }
    }
}

/// Decide, in one place, how a host reaches each implementation's method
/// ([`ImplementationMethod::access`]), by BAML's rule for `obj.method()` on
/// a class (`baml_compiler2_hir_ty`, `concrete_member_ambiguity`):
///
/// 1. A name two or more of the class's implementations give (different
///    interfaces, or one interface at different arguments: `Into<string>`
///    and `Into<int>`) is ambiguous, even when the class has its own method
///    of that name: view only.
/// 2. Otherwise the class's own method takes the plain name: the
///    implementation's is view only.
/// 3. Otherwise the one implementation's method is plain.
///
/// An implementation for a narrower pattern (`Crate<int>` beside
/// `Crate<T>`) counts for the class: BAML rejects the name on that
/// instantiation, so the host makes it view only for the class rather than
/// pick where BAML would refuse.
pub fn resolve_method_access(pool: &mut SymbolPool) {
    use std::collections::{HashMap, HashSet, VecDeque};

    fn subst_type_vars(ty: &super::Ty, bindings: &HashMap<&str, super::Ty>) -> super::Ty {
        match ty {
            super::Ty::TypeVar(p) => bindings
                .get(p.as_str())
                .cloned()
                .unwrap_or_else(|| ty.clone()),
            _ => ty.map_children(&mut |child| subst_type_vars(child, bindings)),
        }
    }

    fn expand_aliases(
        ty: &super::Ty,
        aliases: &HashMap<super::Name, super::Ty>,
        visiting: &mut HashSet<super::Name>,
    ) -> super::Ty {
        match ty {
            super::Ty::TypeAlias(name) => {
                if let Some(target) = aliases.get(name)
                    && visiting.insert(name.clone())
                {
                    let expanded = expand_aliases(target, aliases, visiting);
                    visiting.remove(name);
                    expanded
                } else {
                    ty.clone()
                }
            }
            _ => ty.map_children(&mut |child| expand_aliases(child, aliases, visiting)),
        }
    }

    fn normalize_arg(ty: &super::Ty, aliases: &HashMap<super::Name, super::Ty>) -> super::Ty {
        expand_aliases(ty, aliases, &mut HashSet::new()).canonicalize()
    }

    fn giver_key(name: &super::Name, args: &[super::Ty]) -> String {
        format!("{name}<{args:?}>")
    }

    // Non-recursive type aliases so `requires Parent<P>` (with `type P = int`)
    // produces the same provider key as `implements Parent<int>` without
    // mutating the emitted symbol's alias spellings.
    let alias_targets: HashMap<super::Name, super::Ty> = pool
        .values()
        .filter_map(|symbol| match symbol {
            Symbol::TypeAlias(ta) if !ta.recursive => {
                Some((ta.name.clone(), ta.resolves_to.clone()))
            }
            _ => None,
        })
        .collect();

    // Per interface: `(self_param, generic_params, direct requires)`.
    let iface_defs: HashMap<
        super::Name,
        (
            baml_base::Name,
            Vec<baml_base::Name>,
            Vec<InterfaceRequirement>,
        ),
    > = pool
        .values()
        .filter_map(|symbol| match symbol {
            Symbol::Interface(interface) => Some((
                interface.name.clone(),
                (
                    interface.self_param.clone(),
                    interface.generic_params.clone(),
                    interface.requires.clone(),
                ),
            )),
            _ => None,
        })
        .collect();

    // Compute the transitive set of required `(interface, args)` keys for one
    // concrete implementation `(iface_name, for_ty, iface_args)`.
    let transitive_required = |iface_name: &super::Name,
                               for_ty: &super::Ty,
                               iface_args: &[super::Ty]|
     -> HashSet<String> {
        let mut out = HashSet::new();
        let mut queue = VecDeque::new();
        queue.push_back((iface_name.clone(), iface_args.to_vec()));
        while let Some((cur_name, cur_args)) = queue.pop_front() {
            let Some((self_param, generic_params, reqs)) = iface_defs.get(&cur_name) else {
                continue;
            };
            let mut bindings: HashMap<&str, super::Ty> = HashMap::new();
            bindings.insert(self_param.as_str(), for_ty.clone());
            for (param, arg) in generic_params.iter().zip(&cur_args) {
                bindings.insert(param.as_str(), arg.clone());
            }
            for req in reqs {
                let inst_args: Vec<super::Ty> = req
                    .args
                    .iter()
                    .map(|a| normalize_arg(&subst_type_vars(a, &bindings), &alias_targets))
                    .collect();
                let key = giver_key(&req.name, &inst_args);
                if out.insert(key) {
                    queue.push_back((req.name.clone(), inst_args));
                }
            }
        }
        out
    };

    // Per class: per method name, map from `giver_key` to the set of
    // transitively required instantiation keys of that giver.
    let mut givers: HashMap<super::Name, HashMap<String, HashMap<String, HashSet<String>>>> =
        HashMap::new();
    for symbol in pool.values() {
        let Symbol::Interface(interface) = symbol else {
            continue;
        };
        for implementation in &interface.implementations {
            let super::Ty::Class(class, _) = &implementation.for_ty else {
                continue;
            };
            let norm_args: Vec<super::Ty> = implementation
                .interface_args
                .iter()
                .map(|a| normalize_arg(a, &alias_targets))
                .collect();
            let key = giver_key(&interface.name, &norm_args);
            let reqs = transitive_required(&interface.name, &implementation.for_ty, &norm_args);
            let names = givers.entry(class.clone()).or_default();
            for method in &interface.methods {
                names
                    .entry(method.function.name.to_string())
                    .or_default()
                    .entry(key.clone())
                    .or_default()
                    .extend(reqs.iter().cloned());
            }
        }
    }
    // Root-wins shadowing (matching compiler `method_resolution.rs` /
    // `head_satisfies`): drop a giver instantiation only when another giver of
    // the same `(class, method)` transitively requires that exact instantiation
    // (interface name + substituted arguments).
    for names in givers.values_mut() {
        for providers in names.values_mut() {
            if providers.len() > 1 {
                let snapshot: Vec<(String, HashSet<String>)> = providers
                    .iter()
                    .map(|(k, reqs)| (k.clone(), reqs.clone()))
                    .collect();
                providers.retain(|target, _| {
                    !snapshot
                        .iter()
                        .any(|(other, reqs)| other != target && reqs.contains(target))
                });
            }
        }
    }
    let own: HashMap<super::Name, HashSet<String>> = pool
        .iter()
        .filter_map(|(name, symbol)| match symbol {
            Symbol::Class(class) => Some((
                name.clone(),
                class
                    .static_methods
                    .iter()
                    .chain(&class.instance_methods)
                    .map(|m| m.name.to_string())
                    .collect(),
            )),
            _ => None,
        })
        .collect();
    for symbol in pool.values_mut() {
        let Symbol::Interface(interface) = symbol else {
            continue;
        };
        let iface_name = interface.name.clone();
        for implementation in &mut interface.implementations {
            let super::Ty::Class(class, _) = &implementation.for_ty else {
                continue;
            };
            let key = giver_key(&iface_name, &implementation.interface_args);
            for method in &mut implementation.methods {
                let name = method.function.name.to_string();
                let providers = givers.get(class).and_then(|names| names.get(&name));
                let count = providers.map_or(1, HashMap::len);
                let is_survivor = providers.is_none_or(|ps| ps.contains_key(&key));
                method.access = if count >= 2 || !is_survivor {
                    MethodAccess::ViewAmbiguous
                } else if own.get(class).is_some_and(|names| names.contains(&name)) {
                    MethodAccess::ViewOwnMethod
                } else {
                    MethodAccess::Plain
                };
            }
        }
    }
}

/// The pool as a generator that types no associated-type projection reads
/// it: without the interface tables, and with each projection `unknown`
/// ([`super::Ty::projections_unknown`]), as the pool was before it carried
/// them. Such a generator calls it once at its entry, so neither adds a
/// module, a name, a file or a type.
#[must_use]
pub fn without_projections(pool: &SymbolPool) -> SymbolPool {
    pool.iter()
        .filter(|(_, symbol)| !matches!(symbol, Symbol::Interface(_)))
        .map(|(name, symbol)| (name.clone(), symbol.projections_unknown()))
        .collect()
}

impl Symbol {
    fn projections_unknown(&self) -> Symbol {
        match self {
            Symbol::Function(function) => Symbol::Function(function.projections_unknown()),
            Symbol::Class(class) => Symbol::Class(Class {
                properties: class
                    .properties
                    .iter()
                    .map(|property| ClassProperty {
                        ty: property.ty.projections_unknown(),
                        ..property.clone()
                    })
                    .collect(),
                static_methods: class
                    .static_methods
                    .iter()
                    .map(Function::projections_unknown)
                    .collect(),
                instance_methods: class
                    .instance_methods
                    .iter()
                    .map(Function::projections_unknown)
                    .collect(),
                ..class.clone()
            }),
            Symbol::TypeAlias(alias) => Symbol::TypeAlias(TypeAlias {
                resolves_to: alias.resolves_to.projections_unknown(),
                ..alias.clone()
            }),
            Symbol::Enum(_) | Symbol::Interface(_) => self.clone(),
        }
    }
}

impl Function {
    /// This signature with each projection `unknown`, as
    /// [`without_projections`] gives it.
    #[must_use]
    pub fn projections_unknown(&self) -> Function {
        Function {
            arguments: self
                .arguments
                .iter()
                .map(|argument| FunctionArgument {
                    ty: argument.ty.projections_unknown(),
                    ..argument.clone()
                })
                .collect(),
            return_type: self.return_type.projections_unknown(),
            throws: self.throws.as_ref().map(super::Ty::projections_unknown),
            watchers: self
                .watchers
                .iter()
                .map(|(name, ty)| (name.clone(), ty.projections_unknown()))
                .collect(),
            ..self.clone()
        }
    }
}

/// Validate map keys throughout a complete generator-facing symbol pool.
///
/// This is the authoritative alias-aware check: it follows canonical alias
/// declaration targets by fully-qualified name, rejects missing or cyclic
/// targets, and accepts string-denoting keys. Generic declaration parameters
/// remain open; their actual key values are checked at the host boundary.
pub fn validate_symbol_pool_map_keys(pool: &SymbolPool) -> Result<(), CodegenTypeError> {
    for symbol in pool.values() {
        match symbol {
            Symbol::Function(function) => function.validate_map_keys(pool)?,
            Symbol::Class(class) => class.validate_map_keys(pool)?,
            Symbol::Enum(_) | Symbol::Interface(_) => {}
            Symbol::TypeAlias(alias) => {
                validate_map_keys_ty(&alias.resolves_to, pool, &mut HashSet::new())?;
            }
        }
    }
    Ok(())
}

impl Function {
    fn walk_all_unions(&self) -> HashSet<super::Ty> {
        self.arguments
            .iter()
            .flat_map(|args| args.ty.walk_all_unions().into_iter())
            .chain(self.return_type.walk_all_unions())
            .collect()
    }

    fn validate_map_keys(&self, pool: &SymbolPool) -> Result<(), CodegenTypeError> {
        for argument in &self.arguments {
            validate_map_keys_ty(&argument.ty, pool, &mut HashSet::new())?;
        }
        validate_map_keys_ty(&self.return_type, pool, &mut HashSet::new())?;
        if let Some(throws) = &self.throws {
            validate_map_keys_ty(throws, pool, &mut HashSet::new())?;
        }
        for (_, watcher) in &self.watchers {
            validate_map_keys_ty(watcher, pool, &mut HashSet::new())?;
        }
        Ok(())
    }
}

impl Class {
    fn walk_all_unions(&self) -> HashSet<super::Ty> {
        self.properties
            .iter()
            .flat_map(|prop| prop.ty.walk_all_unions().into_iter())
            .chain(
                self.static_methods
                    .iter()
                    .chain(&self.instance_methods)
                    .flat_map(|m| m.walk_all_unions().into_iter()),
            )
            .collect::<_>()
    }

    fn validate_map_keys(&self, pool: &SymbolPool) -> Result<(), CodegenTypeError> {
        for property in &self.properties {
            validate_map_keys_ty(&property.ty, pool, &mut HashSet::new())?;
        }
        for method in self.static_methods.iter().chain(&self.instance_methods) {
            method.validate_map_keys(pool)?;
        }
        Ok(())
    }
}

impl TypeAlias {
    fn walk_all_unions(&self) -> HashSet<super::Ty> {
        self.resolves_to.walk_all_unions()
    }
}

trait WalkAllUnions {
    fn walk_all_unions(&self) -> HashSet<Ty>;
}

impl WalkAllUnions for Ty {
    fn walk_all_unions(&self) -> HashSet<Ty> {
        let mut unions = HashSet::default();
        if matches!(self, Ty::Union(..)) {
            unions.insert(self.clone());
        }

        match self {
            Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Uint8Array
            | Ty::Media(..)
            | Ty::Enum(..)
            | Ty::EnumVariant(..)
            | Ty::TypeAlias(..)
            | Ty::TypeVar(..)
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
            | Ty::Unknown
            | Ty::AssociatedTypeProjection { .. }
            | Ty::Never
            | Ty::Literal(..) => {}
            Ty::Class(_, args) => {
                for arg in args {
                    unions.extend(arg.walk_all_unions());
                }
            }
            Ty::Interface(_, generics, associated_types) => {
                for generic in generics {
                    unions.extend(generic.walk_all_unions());
                }
                for (_, ty) in associated_types {
                    unions.extend(ty.walk_all_unions());
                }
            }
            Ty::List(ty) => unions.extend(ty.walk_all_unions()),
            Ty::Map { key, value, .. } => {
                unions.extend(key.walk_all_unions());
                unions.extend(value.walk_all_unions());
            }
            Ty::Function {
                params,
                ret,
                throws,
                ..
            } => {
                for param in params {
                    unions.extend(param.ty.walk_all_unions());
                }
                unions.extend(ret.walk_all_unions());
                unions.extend(throws.walk_all_unions());
            }
            Ty::Future(value, error) => {
                unions.extend(value.walk_all_unions());
                unions.extend(error.walk_all_unions());
            }
            // Codegen types are canonical at the compiler boundary, but keep
            // this public symbol traversal total for manually assembled pools.
            Ty::Union(members) | Ty::Tuple(members) => {
                for member in members {
                    unions.extend(member.walk_all_unions());
                }
            }
        }

        unions
    }
}

fn validate_map_keys_ty(
    ty: &Ty,
    pool: &SymbolPool,
    resolving_aliases: &mut HashSet<super::Name>,
) -> Result<(), CodegenTypeError> {
    match ty {
        Ty::Map { key, value, .. } => {
            if !map_key_resolves_to_string(key, pool, resolving_aliases) {
                return Err(CodegenTypeError::InvalidMapKey(key.clone()));
            }
            validate_map_keys_ty(value, pool, resolving_aliases)
        }
        Ty::Class(_, args) => args
            .iter()
            .try_for_each(|arg| validate_map_keys_ty(arg, pool, resolving_aliases)),
        Ty::Interface(_, generics, associated_types) => {
            generics
                .iter()
                .try_for_each(|ty| validate_map_keys_ty(ty, pool, resolving_aliases))?;
            associated_types
                .iter()
                .try_for_each(|(_, ty)| validate_map_keys_ty(ty, pool, resolving_aliases))
        }
        Ty::List(inner) => validate_map_keys_ty(inner, pool, resolving_aliases),
        Ty::Union(members) | Ty::Tuple(members) => members
            .iter()
            .try_for_each(|member| validate_map_keys_ty(member, pool, resolving_aliases)),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                validate_map_keys_ty(&param.ty, pool, resolving_aliases)?;
            }
            validate_map_keys_ty(ret, pool, resolving_aliases)?;
            validate_map_keys_ty(throws, pool, resolving_aliases)
        }
        Ty::Future(value, error) => {
            validate_map_keys_ty(value, pool, resolving_aliases)?;
            validate_map_keys_ty(error, pool, resolving_aliases)
        }
        _ => Ok(()),
    }
}

fn map_key_resolves_to_string(
    key: &Ty,
    pool: &SymbolPool,
    resolving_aliases: &mut HashSet<super::Name>,
) -> bool {
    match key {
        Ty::String | Ty::Literal(baml_base::Literal::String(_), ..) => true,
        // A generic declaration such as `Map<K, V>.from_entries` has no
        // concrete key type yet. Do not reject its entire containing pool.
        Ty::TypeVar(_) => true,
        Ty::Never => true,
        Ty::Union(members) => members
            .iter()
            .all(|member| map_key_resolves_to_string(member, pool, resolving_aliases)),
        Ty::TypeAlias(name) => {
            if !resolving_aliases.insert(name.clone()) {
                return false;
            }
            let valid = matches!(pool.get(name), Some(Symbol::TypeAlias(alias)) if
                map_key_resolves_to_string(&alias.resolves_to, pool, resolving_aliases));
            resolving_aliases.remove(name);
            valid
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;

    use super::*;

    fn name(value: &str) -> crate::Name {
        crate::Name::new(BaseName::new("user"), Vec::new(), BaseName::new(value))
    }

    fn origin() -> Origin {
        Origin {
            source_file_path: "types.baml".to_string(),
            span_start: 0,
        }
    }

    fn alias(name: crate::Name, resolves_to: Ty) -> Symbol {
        Symbol::TypeAlias(TypeAlias {
            name,
            resolves_to,
            recursive: false,
            origin: origin(),
        })
    }

    fn map_with_key(key: Ty) -> Symbol {
        Symbol::Class(Class {
            crossing: crate::ClassCrossing::Fields,
            name: name("Holder"),
            generic_params: Vec::new(),
            docstring: None,
            properties: vec![ClassProperty {
                name: BaseName::new("values"),
                docstring: None,
                ty: Ty::Map {
                    key: Box::new(key),
                    value: Box::new(Ty::Int),
                },
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: origin(),
            json_omit_nulls: false,
        })
    }

    #[test]
    fn map_key_validation_follows_alias_chains() {
        let key = name("Key");
        let key_chain = name("KeyChain");
        let mut pool = SymbolPool::new();
        pool.insert(key.clone(), alias(key.clone(), Ty::String));
        pool.insert(
            key_chain.clone(),
            alias(key_chain.clone(), Ty::TypeAlias(key)),
        );
        pool.insert(name("Holder"), map_with_key(Ty::TypeAlias(key_chain)));

        assert_eq!(validate_symbol_pool_map_keys(&pool), Ok(()));
    }

    #[test]
    fn map_key_validation_defers_generic_keys_but_rejects_concrete_non_string_keys() {
        let key_name = BaseName::new("K");
        let Symbol::Class(mut holder) =
            map_with_key(Ty::TypeVar(crate::ParamTy::new(0, key_name.clone())))
        else {
            unreachable!();
        };
        holder.generic_params.push(key_name);
        let mut pool = SymbolPool::new();
        pool.insert(name("Holder"), Symbol::Class(holder));
        assert_eq!(validate_symbol_pool_map_keys(&pool), Ok(()));

        pool.insert(name("Holder"), map_with_key(Ty::Int));
        assert!(matches!(
            validate_symbol_pool_map_keys(&pool),
            Err(CodegenTypeError::InvalidMapKey(_))
        ));
    }

    #[test]
    fn map_key_validation_rejects_non_string_and_cyclic_aliases() {
        for (label, target) in [
            ("non-string", Ty::Int),
            ("cycle", Ty::TypeAlias(name("Key"))),
        ] {
            let key = name("Key");
            let mut pool = SymbolPool::new();
            pool.insert(key.clone(), alias(key.clone(), target));
            pool.insert(name("Holder"), map_with_key(Ty::TypeAlias(key)));

            assert!(
                matches!(
                    validate_symbol_pool_map_keys(&pool),
                    Err(CodegenTypeError::InvalidMapKey(key))
                        if matches!(key.as_ref(), Ty::TypeAlias(..))
                ),
                "{label} alias key must be rejected"
            );
        }
    }

    #[test]
    fn union_walker_is_total_for_noncanonical_pools() {
        let nested = Ty::Union(Box::new([Ty::String, Ty::Null]));
        let outer = Ty::Union(Box::new([Ty::Int, nested.clone()]));
        let symbol = alias(name("Nested"), outer.clone());

        assert_eq!(symbol.walk_all_unions(), HashSet::from([outer, nested]));
    }

    #[test]
    fn requires_shadows_only_matching_generic_instantiation() {
        let cls_name = name("Item");
        let parent_name = name("Parent");
        let child_name = name("Child");
        let origin = || Origin {
            source_file_path: "main.baml".to_string(),
            span_start: 0,
        };
        let make_fn = |fname: &str| Function {
            name: fname.into(),
            generic_params: Vec::new(),
            docstring: None,
            arguments: Vec::new(),
            return_type: Ty::Int,
            throws: None,
            watchers: Vec::new(),
            origin: origin(),
        };
        let make_impl_method = |fname: &str| ImplementationMethod {
            function: make_fn(fname),
            is_instance: true,
            default: false,
            access: MethodAccess::Plain,
        };
        let mut pool = SymbolPool::new();
        pool.insert(
            parent_name.clone(),
            Symbol::Interface(Interface {
                name: parent_name.clone(),
                generic_params: vec!["T".into()],
                associated_types: Vec::new(),
                self_param: "Self".into(),
                requires: Vec::new(),
                methods: vec![InterfaceMethod {
                    function: make_fn("label"),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![
                    Implementation {
                        for_ty: Ty::Class(cls_name.clone(), Box::new([])),
                        generic_params: Vec::new(),
                        interface_args: vec![Ty::Int],
                        associated_types: Vec::new(),
                        methods: vec![make_impl_method("label")],
                    },
                    Implementation {
                        for_ty: Ty::Class(cls_name.clone(), Box::new([])),
                        generic_params: Vec::new(),
                        interface_args: vec![Ty::String],
                        associated_types: Vec::new(),
                        methods: vec![make_impl_method("label")],
                    },
                ],
                origin: origin(),
            }),
        );
        pool.insert(
            child_name.clone(),
            Symbol::Interface(Interface {
                name: child_name.clone(),
                generic_params: Vec::new(),
                associated_types: Vec::new(),
                self_param: "Self".into(),
                requires: vec![InterfaceRequirement {
                    name: parent_name.clone(),
                    args: vec![Ty::Int],
                }],
                methods: vec![InterfaceMethod {
                    function: make_fn("label"),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![Implementation {
                    for_ty: Ty::Class(cls_name, Box::new([])),
                    generic_params: Vec::new(),
                    interface_args: Vec::new(),
                    associated_types: Vec::new(),
                    methods: vec![make_impl_method("label")],
                }],
                origin: origin(),
            }),
        );

        resolve_method_access(&mut pool);

        // `Parent<int>` is shadowed by `Child`, leaving `Child` and `Parent<string>`
        // competing — so all three implementations must be `ViewAmbiguous` (not `Plain`).
        let Symbol::Interface(child) = &pool[&child_name] else {
            panic!("missing Child");
        };
        assert_eq!(
            child.implementations[0].methods[0].access,
            MethodAccess::ViewAmbiguous
        );
        let Symbol::Interface(parent) = &pool[&parent_name] else {
            panic!("missing Parent");
        };
        assert_eq!(
            parent.implementations[0].methods[0].access,
            MethodAccess::ViewAmbiguous
        );
        assert_eq!(
            parent.implementations[1].methods[0].access,
            MethodAccess::ViewAmbiguous
        );
    }
}
