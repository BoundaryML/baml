//! The symbol pool SDK generators read ([`SymbolPool`]), built from a
//! program's `.bmeta` package interfaces ([`BcuMeta`]) alone: it runs no
//! compiler query, needs no database, and reads no `.bcu` bodies.
//!
//! Every declaration, docstring, `ClassCrossing`, JSON tag attribute, default
//! presence flag, LLM marker, function origin, interface table, and
//! implementation row comes directly from `.bmeta` in deterministic row order.
//!
//! Interfaces reach the pool as tables ([`cg::Interface`]): their associated
//! types, methods, and every implementation in the program, so a generator can
//! type an associated-type projection (`T.Item`) and decide BEP-044 method
//! access in one place.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

use baml_base::{LangPackage, MediaKind, Name};
use baml_bcu::{
    BcuMeta, ExportedEnumVariantAttrs, ExportedFieldAttrs, ExportedFunction, ExportedType,
    mir::FunctionOrigin,
};
use baml_sdkgen_types::{self as cg, SymbolPool};
use baml_type::{
    BuiltinKind, Freshness, FunctionParamMode, Interface, Package, ParamTy, RESERVED_USER_PACKAGE,
    ResolvedAliases, Ty, WireName,
    compiler_aliases::{AliasTarget, by_definition_path},
    normalize::{ProjectionStep, TypeContext, WellKnownHead},
    wire::{DepSlot, Dependencies, Locator},
};

/// One package of a program, as [`pool_from_bmeta`] reads it.
pub struct PoolPackage<'a> {
    pub meta: &'a BcuMeta,
    /// The language package this is, if it is one. The prelude slots of every
    /// `.bmeta` for that language bind to it.
    pub language: Option<LangPackage>,
    /// The package's edges: each name it reaches a package under, with that
    /// package's index in the program. The `.bmeta` slots are bound through
    /// them the way the linker binds them.
    pub edges: Vec<(Name, usize)>,
    /// The package's label as the compiler displays it from the root's
    /// viewpoint (`Viewpoint::display_label`, the linker's `display_name`):
    /// its declared name, else the edge name its nearest dependent reaches it
    /// by. A dependency's symbols are keyed under it; the root's are `Local`.
    pub label: Name,
}

/// Why [`pool_from_bmeta`] could not read a program.
#[derive(Debug, thiserror::Error)]
pub enum PoolError {
    #[error("the root package {root} is not one of the {count} packages")]
    MissingRoot { root: usize, count: usize },
    #[error("package `{package}`: `{head}` names .bmeta slot {slot}, which binds to no package")]
    UnboundSlot {
        package: String,
        head: String,
        slot: usize,
    },
    #[error(
        "package `{package}`: an edge targets package index {target}, which is not in the program"
    )]
    EdgeOutOfRange { package: String, target: usize },
    /// A dependency the compiler could not label (no declared name and no
    /// edge from the root reaches it) would be keyed under the stand-in
    /// `user`, which is the root's own runtime name and a reserved edge name.
    #[error("package index {package} is a dependency with no label")]
    UnlabelledDependency { package: usize },
}

/// The symbol pool of the program `packages`, seen from `root`: the root's
/// symbols are `Local`, every other package's are a dependency under its
/// label.
///
/// # Errors
///
/// [`PoolError`] when `root` or an edge names no package, or when a type the
/// pool reads names a `.bmeta` slot that binds to no package.
pub fn pool_from_bmeta(packages: &[PoolPackage<'_>], root: usize) -> Result<SymbolPool, PoolError> {
    let program = Program::new(packages, root)?;
    let mut pool = SymbolPool::new();
    for index in 0..packages.len() {
        program.scope(index).contribute(&mut pool);
    }
    // Implementations last: one may name an interface of any package.
    for index in 0..packages.len() {
        program.scope(index).contribute_implementations(&mut pool);
    }
    let prelude_packages: HashSet<Package> = packages
        .iter()
        .enumerate()
        .filter_map(|(idx, pkg)| pkg.language.map(|_| program.labels[idx].clone()))
        .collect();
    prune_unreachable_prelude_internals(&mut pool, &prelude_packages);
    cg::resolve_method_access(&mut pool);
    Ok(pool)
}

/// The program with every `.bmeta` slot bound and every package labelled.
struct Program<'p, 'a> {
    packages: &'p [PoolPackage<'a>],
    /// The pool package of each package: `Local` for the root, else a
    /// dependency under its label.
    labels: Vec<Package>,
    /// For each package, the package each slot of its `.bmeta` binds to
    /// (slot 0 is the package itself); `None` for a slot that binds to none,
    /// which no row the pool reads names ([`check_heads`]).
    meta_slots: Vec<Vec<Option<usize>>>,
}

impl<'p, 'a> Program<'p, 'a> {
    fn new(packages: &'p [PoolPackage<'a>], root: usize) -> Result<Self, PoolError> {
        if root >= packages.len() {
            return Err(PoolError::MissingRoot {
                root,
                count: packages.len(),
            });
        }
        for input in packages {
            if let Some(&(_, target)) = input.edges.iter().find(|(_, t)| *t >= packages.len()) {
                return Err(PoolError::EdgeOutOfRange {
                    package: input.label.to_string(),
                    target,
                });
            }
        }
        let labels = labels(packages, root)?;
        let meta_slots: Vec<Vec<Option<usize>>> = (0..packages.len())
            .map(|package| bind_slots(packages, package, &packages[package].meta.dependencies))
            .collect();
        for (package, input) in packages.iter().enumerate() {
            check_heads(&input.label, input.meta, &meta_slots[package])?;
        }
        Ok(Self {
            packages,
            labels,
            meta_slots,
        })
    }

    fn scope(&self, index: usize) -> Scope<'_, 'p, 'a> {
        let package = &self.packages[index];
        let mut aliases = HashMap::new();
        let mut all_bodies = HashMap::new();
        for types in package.meta.rows.types.values() {
            for row in types.values() {
                if let ExportedType::TypeAlias {
                    qtn,
                    generic_params,
                    resolved,
                    ..
                } = row
                {
                    all_bodies.insert(qtn.clone(), resolved.clone());
                    if generic_params.is_empty() {
                        aliases.insert(qtn.clone(), resolved.clone());
                    }
                }
            }
        }
        // Build the recursive-alias set across all alias bodies (including
        // generic aliases) so cycles through generic aliases stay marked
        // `recursive: true`, while keeping `UnitCtx` on non-generic aliases.
        let all_resolved = ResolvedAliases::from_aliases(all_bodies);
        let resolved = ResolvedAliases::from_aliases(aliases);
        let well_known = WellKnownHead::ALL.map(|head| well_known_head(package, head));
        Scope {
            program: self,
            index,
            package,
            unit: UnitCtx {
                aliases: resolved.aliases,
                well_known,
            },
            recursive: all_resolved.recursive,
            generics: RefCell::new(Vec::new()),
        }
    }
}

/// Bind each slot of a `.bmeta` dependency table to a package, matching
/// `baml_type::wire::bind` while allowing an unreferenced edge to an absent
/// empty package to stay `None`.
fn bind_slots(
    packages: &[PoolPackage<'_>],
    owner: usize,
    dependencies: &Dependencies,
) -> Vec<Option<usize>> {
    let edge = |package: usize, name: &Name| {
        packages[package]
            .edges
            .iter()
            .find(|(edge, _)| edge == name)
            .map(|&(_, target)| target)
    };
    let mut bound = vec![None; dependencies.entries.len() + 1];
    bound[0] = Some(owner);
    for (index, locator) in dependencies.entries.iter().enumerate() {
        if let Locator::Prelude(language) = *locator {
            bound[index + 1] = packages
                .iter()
                .position(|package| package.language == Some(language));
        }
    }
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(0usize);
    while let Some(from) = queue.pop_front() {
        let Some(from_pkg) = bound[from] else {
            continue;
        };
        let edges: &[baml_type::wire::Edge] = if from == 0 {
            &dependencies.own
        } else {
            match &dependencies.entries[from - 1] {
                Locator::Package { edges, .. } => edges,
                Locator::Prelude(_) => &[],
            }
        };
        for e in edges {
            let to = e.to.0 as usize;
            if to < bound.len() && bound[to].is_none() {
                if let Some(target) = edge(from_pkg, &e.name) {
                    bound[to] = Some(target);
                    queue.push_back(to);
                }
            }
        }
    }
    bound
}

/// Check that every head in the `.bmeta` rows the pool reads (classes with
/// their methods, enums, aliases and free functions; not interfaces) names a
/// slot that binds to a package, so reading a row never meets an unbound one.
fn check_heads(package: &Name, meta: &BcuMeta, slots: &[Option<usize>]) -> Result<(), PoolError> {
    let mut check = |head: &WireName| -> Result<WireName, PoolError> {
        let slot = head.slot().0 as usize;
        match slots.get(slot) {
            Some(Some(_)) => Ok(head.clone()),
            _ => Err(PoolError::UnboundSlot {
                package: package.to_string(),
                head: dotted(head),
                slot,
            }),
        }
    };
    for types in meta.rows.types.values() {
        for row in types.values() {
            if !matches!(row, ExportedType::Interface { .. }) {
                row.try_map_heads(&mut check)?;
            }
        }
    }
    for functions in meta.rows.functions.values() {
        for row in functions.values() {
            row.try_map_heads(&mut check)?;
        }
    }
    Ok(())
}

/// Each package's pool package, seen from `root`: `Local` for the root
/// itself, else a dependency under the label the compiler gave it.
fn labels(packages: &[PoolPackage<'_>], root: usize) -> Result<Vec<Package>, PoolError> {
    packages
        .iter()
        .enumerate()
        .map(|(index, package)| {
            if index == root {
                Ok(Package::Local)
            } else if package.label.as_str().is_empty()
                || package.label.as_str() == RESERVED_USER_PACKAGE
            {
                Err(PoolError::UnlabelledDependency { package: index })
            } else {
                Ok(Package::Dep(package.label.clone()))
            }
        })
        .collect()
}

/// A head's namespace path and name, dotted: `Name` at the top level,
/// `ns.Name` in a namespace.
fn dotted(head: &WireName) -> String {
    let mut path: Vec<&str> = head.namespace().iter().map(Name::as_str).collect();
    path.push(head.name().as_str());
    path.join(".")
}

/// The head a package's `.bmeta` names the well-known declaration `head` by,
/// if its table reaches the declaring language package.
fn well_known_head(package: &PoolPackage<'_>, head: WellKnownHead) -> Option<WireName> {
    let item = head.item();
    let slot = if package.language == Some(item.package()) {
        DepSlot::SELF
    } else {
        let index = package
            .meta
            .dependencies
            .iter()
            .position(|locator| *locator == Locator::Prelude(item.package()))?;
        DepSlot::of_dependency_index(index)
    };
    Some(WireName::qualified(
        slot,
        item.namespace().to_vec(),
        item.name().clone(),
    ))
}

/// Deterministic row-order origin (source positions are omitted from `.bmeta`).
fn row_origin(index: usize) -> cg::Origin {
    cg::Origin {
        source_file_path: String::new(),
        span_start: u32::try_from(index).unwrap_or(u32::MAX),
    }
}

/// The type context deciding which types are the unit type, with one
/// package's own aliases in view.
struct UnitCtx {
    aliases: HashMap<WireName, Ty<WireName>>,
    well_known: [Option<WireName>; 2],
}

impl TypeContext<WireName> for UnitCtx {
    fn well_known(&self, head: WellKnownHead) -> Option<WireName> {
        let index = WellKnownHead::ALL
            .iter()
            .position(|candidate| *candidate == head)?;
        self.well_known[index].clone()
    }

    fn alias_def(&self, name: &WireName) -> Option<Ty<WireName>> {
        self.aliases.get(name).cloned()
    }

    fn implements_interface(
        &self,
        _concrete: &Ty<WireName>,
        _interface: &Interface<WireName>,
    ) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<WireName>> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface<WireName>, _sup: &Interface<WireName>) -> bool {
        false
    }

    fn enum_variants(&self, _name: &WireName) -> Option<Vec<Name>> {
        None
    }

    fn associated_type_bound(
        &self,
        _interface: &Interface<WireName>,
        _assoc: Name,
    ) -> Vec<Interface<WireName>> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty<WireName>,
        _interface: &Interface<WireName>,
        _member: &Name,
        _fuel: u32,
    ) -> ProjectionStep<WireName> {
        ProjectionStep::Opaque
    }
}

/// One package's contribution to the pool.
struct Scope<'s, 'p, 'a> {
    program: &'s Program<'p, 'a>,
    index: usize,
    package: &'p PoolPackage<'a>,
    unit: UnitCtx,
    recursive: HashSet<WireName>,
    /// The type parameters in scope while a row is converted: an
    /// associated-type projection over one of them stays a projection.
    generics: RefCell<Vec<Name>>,
}

/// Type parameters brought into scope until it is dropped.
struct InScope<'s> {
    generics: &'s RefCell<Vec<Name>>,
    len: usize,
}

impl Drop for InScope<'_> {
    fn drop(&mut self) {
        self.generics.borrow_mut().truncate(self.len);
    }
}

impl Scope<'_, '_, '_> {
    fn label(&self) -> &Package {
        &self.program.labels[self.index]
    }

    /// Bring `params` into scope until the guard drops.
    fn in_scope<'n>(&self, params: impl IntoIterator<Item = &'n Name>) -> InScope<'_> {
        let len = self.generics.borrow().len();
        self.generics
            .borrow_mut()
            .extend(params.into_iter().cloned());
        InScope {
            generics: &self.generics,
            len,
        }
    }

    /// Whether every head `row` names binds to a package. Interface and
    /// implementation rows are not checked when the program is bound
    /// ([`check_heads`]); one that names an unbound slot stays out of the
    /// pool.
    fn binds<R>(
        &self,
        row: impl FnOnce(&mut dyn FnMut(&WireName) -> Result<WireName, ()>) -> Result<R, ()>,
    ) -> bool {
        let slots = &self.program.meta_slots[self.index];
        let mut check = |head: &WireName| match slots.get(head.slot().0 as usize) {
            Some(Some(_)) => Ok(head.clone()),
            _ => Err(()),
        };
        row(&mut check).is_ok()
    }

    /// An interface row as its table, without implementations: `None` when
    /// it names an unbound slot.
    fn interface(&self, row: &ExportedType<WireName>, row_index: usize) -> Option<cg::Interface> {
        let ExportedType::Interface {
            qtn,
            self_param,
            generic_params,
            requires,
            associated_types,
            required_methods,
            default_methods,
            ..
        } = row
        else {
            return None;
        };
        if !self.binds(|check| row.try_map_heads(&mut |head| check(head))) {
            return None;
        }
        let _scope = self.in_scope(
            std::iter::once(self_param.name()).chain(generic_params.iter().map(ParamTy::name)),
        );
        let mut visiting = HashSet::new();
        let mut budget = MAX_ALIAS_EXPANSION_NODES;
        Some(cg::Interface {
            name: self.key(qtn),
            generic_params: generic_params.iter().map(|p| p.name().clone()).collect(),
            associated_types: associated_types
                .iter()
                .map(|assoc| cg::AssociatedType {
                    name: assoc.name.clone(),
                    bound: assoc
                        .bound
                        .as_ref()
                        .map(|bound| self.bound(bound, None, &mut visiting, &mut budget)),
                    default: assoc.default.as_ref().map(|ty| self.convert(ty)),
                })
                .collect(),
            self_param: self_param.name().clone(),
            requires: requires
                .iter()
                .map(|req| cg::InterfaceRequirement {
                    name: self.key(&req.name),
                    args: req.generics.iter().map(|ty| self.convert(ty)).collect(),
                })
                .collect(),
            methods: required_methods
                .iter()
                .map(|row| (row, false))
                .chain(default_methods.iter().map(|row| (row, true)))
                .enumerate()
                .map(|(idx, (row, default))| {
                    let is_instance = is_instance_row(row);
                    cg::InterfaceMethod {
                        function: self.exported_function(row, is_instance, idx),
                        is_instance,
                        default,
                    }
                })
                .collect(),
            implementations: Vec::new(),
            origin: row_origin(row_index),
        })
    }

    /// Add this package's implementations to the tables of the interfaces
    /// they implement.
    fn contribute_implementations(&self, pool: &mut SymbolPool) {
        for row in &self.package.meta.rows.impls {
            if !self.binds(|check| row.try_map_heads(&mut |head| check(head))) {
                continue;
            }
            let Some(cg::Symbol::Interface(interface)) =
                pool.get_mut(&self.key(&row.interface.name))
            else {
                continue;
            };
            let _scope = self.in_scope(row.generic_params.iter().map(ParamTy::name));
            let for_ty = self.convert(&row.for_ty_pattern);
            let interface_args: Vec<cg::Ty> = row
                .interface
                .generics
                .iter()
                .map(|ty| self.convert(ty))
                .collect();
            let associated_types: Vec<(Name, cg::Ty)> = row
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), self.convert(ty)))
                .collect();
            let mut methods: Vec<cg::ImplementationMethod> = row
                .methods
                .iter()
                .enumerate()
                .map(|(idx, method)| {
                    let is_instance = is_instance_row(method);
                    cg::ImplementationMethod {
                        function: self.exported_function(method, is_instance, idx),
                        is_instance,
                        default: false,
                        access: cg::MethodAccess::Plain,
                    }
                })
                .collect();
            let written: HashSet<Name> = row.methods.iter().map(|m| m.name.clone()).collect();
            let instantiate = Instantiate {
                interface: &interface.name,
                self_param: &interface.self_param,
                self_ty: &for_ty,
                params: &interface.generic_params,
                args: &interface_args,
                bindings: &associated_types,
            };
            let defaults: Vec<cg::ImplementationMethod> = interface
                .methods
                .iter()
                .filter(|m| m.default && !written.contains(&m.function.name))
                .map(|m| cg::ImplementationMethod {
                    function: instantiate.function(&m.function),
                    is_instance: m.is_instance,
                    default: true,
                    access: cg::MethodAccess::Plain,
                })
                .collect();
            methods.extend(defaults);
            interface.implementations.push(cg::Implementation {
                for_ty,
                generic_params: row
                    .generic_params
                    .iter()
                    .map(|p| p.name().clone())
                    .collect(),
                interface_args,
                associated_types,
                methods,
            });
        }
    }

    /// A method row of an interface or an implementation as a function.
    fn exported_function(
        &self,
        row: &ExportedFunction<WireName>,
        skip_self: bool,
        row_index: usize,
    ) -> cg::Function {
        let _scope = self.in_scope(row.generic_params.iter().map(ParamTy::name));
        cg::Function {
            name: row.name.clone(),
            generic_params: row
                .generic_params
                .iter()
                .map(ParamTy::name)
                .filter(|param| !cg::is_synthetic_effect_param(param))
                .cloned()
                .collect(),
            docstring: row.docstring.clone(),
            arguments: row
                .params
                .iter()
                .skip(usize::from(skip_self))
                .map(|param| cg::FunctionArgument {
                    name: param.name.clone().unwrap_or_else(|| Name::new("")),
                    docstring: None,
                    ty: self.convert(&param.ty),
                    default: param_default(param.mode),
                    injected: false,
                })
                .collect(),
            return_type: self.convert(&row.return_type),
            throws: match &row.callable_throws {
                Ty::Never => None,
                throws => Some(self.convert(throws)),
            },
            watchers: Vec::new(),
            origin: row_origin(row_index),
        }
    }

    /// An interface constraint (a bound, a projection's interface).
    fn bound(
        &self,
        interface: &Interface<WireName>,
        subst: Option<&HashMap<Name, cg::Ty>>,
        visiting: &mut HashSet<cg::Name>,
        budget: &mut usize,
    ) -> cg::InterfaceBound {
        cg::InterfaceBound::new(
            self.key(&interface.name),
            interface
                .generics
                .iter()
                .map(|ty| self.leaf(ty, subst, visiting, budget).canonicalize())
                .collect(),
            interface
                .associated_types
                .iter()
                .map(|(name, ty)| {
                    (
                        name.clone(),
                        self.leaf(ty, subst, visiting, budget).canonicalize(),
                    )
                })
                .collect(),
        )
    }

    fn contribute(&self, pool: &mut SymbolPool) {
        let mut row_index = 0usize;
        for types in self.package.meta.rows.types.values() {
            for row in types.values() {
                let current_index = row_index;
                row_index += 1;
                let (qtn, symbol) = match row {
                    ExportedType::Class {
                        qtn,
                        docstring,
                        body,
                        methods,
                        generic_params,
                        crossing,
                        json_omit_nulls,
                        ..
                    } => {
                        let key = self.key(qtn);
                        let _scope = self.in_scope(generic_params.iter().map(ParamTy::name));
                        let (static_methods, instance_methods) = self.methods(qtn, methods);
                        let class = cg::Class {
                            name: key,
                            generic_params: generic_params
                                .iter()
                                .map(|param| param.name().clone())
                                .collect(),
                            docstring: docstring.clone(),
                            properties: if matches!(crossing, baml_type::ClassCrossing::Opaque) {
                                Vec::new()
                            } else {
                                body.fields()
                                    .iter()
                                    .map(|(name, ty, attrs)| self.property(name, ty, attrs))
                                    .collect()
                            },
                            crossing: *crossing,
                            json_omit_nulls: *json_omit_nulls,
                            static_methods,
                            instance_methods,
                            origin: row_origin(current_index),
                        };
                        (qtn, cg::Symbol::Class(class))
                    }
                    ExportedType::Enum {
                        qtn,
                        docstring,
                        variants,
                        variant_attrs,
                    } => {
                        let enum_ = cg::Enum {
                            name: self.key(qtn),
                            docstring: docstring.clone(),
                            variants: variants
                                .iter()
                                .enumerate()
                                .map(|(idx, variant)| enum_variant(variant, variant_attrs.get(idx)))
                                .collect(),
                            origin: row_origin(current_index),
                        };
                        (qtn, cg::Symbol::Enum(enum_))
                    }
                    ExportedType::TypeAlias {
                        qtn,
                        generic_params,
                        resolved,
                        ..
                    } => {
                        // Generic type aliases are expanded eagerly at use sites
                        // (`CodegenTy` has no generic alias node).
                        if !generic_params.is_empty() {
                            continue;
                        }
                        let alias = cg::TypeAlias {
                            name: self.key(qtn),
                            resolves_to: self.convert(resolved),
                            recursive: self.recursive.contains(qtn),
                            origin: row_origin(current_index),
                        };
                        (qtn, cg::Symbol::TypeAlias(alias))
                    }
                    ExportedType::Interface { qtn, .. } => match self.interface(row, current_index)
                    {
                        Some(interface) => (qtn, cg::Symbol::Interface(interface)),
                        None => continue,
                    },
                };
                pool.insert(self.key(qtn), symbol);
            }
        }

        for (namespace, functions) in &self.package.meta.rows.functions {
            for (name, row) in functions {
                let current_index = row_index;
                row_index += 1;
                if row.is_language_internal
                    || row.origin == FunctionOrigin::Internal
                    || self.hidden(name, namespace)
                    || row
                        .builtin_kind
                        .is_some_and(BuiltinKind::lowers_at_call_site)
                {
                    continue;
                }
                let qtn = WireName::own(namespace.clone(), name.clone());
                let function = self.function(name, row, false, current_index);
                pool.insert(self.key(&qtn), cg::Symbol::Function(function));
            }
        }
    }

    /// A class's methods a host may call, static and instance, in `.bmeta` row order.
    fn methods(
        &self,
        class: &WireName,
        rows: &[ExportedFunction<WireName>],
    ) -> (Vec<cg::Function>, Vec<cg::Function>) {
        let mut static_methods = Vec::new();
        let mut instance_methods = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            if row.is_language_internal
                || row.origin == FunctionOrigin::AutoDerive
                || self.hidden(&row.name, class.namespace())
                || row
                    .builtin_kind
                    .is_some_and(BuiltinKind::lowers_at_call_site)
            {
                continue;
            }
            let is_instance = is_instance_row(row);
            let method = self.function(&row.name, row, is_instance, idx);
            if is_instance {
                instance_methods.push(method);
            } else {
                static_methods.push(method);
            }
        }
        (static_methods, instance_methods)
    }

    /// Whether a function or method is kept out of every SDK by its name and
    /// namespace: a companion other than `@spec` / `@stream`, or anything in
    /// `baml.sync`, which has no host surface.
    fn hidden(&self, name: &Name, namespace: &[Name]) -> bool {
        let companion_hidden = name
            .as_str()
            .split_once('@')
            .is_some_and(|(_, suffix)| !matches!(suffix, "spec" | "stream"));
        let in_sync = matches!(self.label(), Package::Dep(label) if label.as_str() == "baml")
            && matches!(namespace, [ns] if ns.as_str() == "sync");
        companion_hidden || in_sync
    }

    fn function(
        &self,
        name: &Name,
        row: &ExportedFunction<WireName>,
        skip_self: bool,
        row_index: usize,
    ) -> cg::Function {
        let _scope = self.in_scope(row.generic_params.iter().map(ParamTy::name));
        let injects_client = row.is_llm
            || name.as_str().ends_with("@stream")
            || name.as_str().ends_with("@build_request");
        let arguments = row
            .params
            .iter()
            .skip(usize::from(skip_self))
            .filter(|param| {
                !(injects_client && param.name.as_ref().is_some_and(|n| n.as_str() == "client"))
            })
            .map(|param| {
                let ty = self.convert(&param.ty);
                let name = param.name.clone().unwrap_or_else(|| Name::new(""));
                cg::FunctionArgument {
                    injected: injects_client
                        && name.as_str() == "on_event"
                        && is_function_shaped(&ty),
                    name,
                    docstring: None,
                    ty,
                    default: param_default(param.mode),
                }
            })
            .collect();
        cg::Function {
            name: name.clone(),
            generic_params: row
                .generic_params
                .iter()
                .map(ParamTy::name)
                .filter(|param| !cg::is_synthetic_effect_param(param))
                .cloned()
                .collect(),
            docstring: row.docstring.clone(),
            arguments,
            return_type: self.convert(&row.return_type),
            throws: match &row.callable_throws {
                Ty::Never => None,
                throws => Some(self.convert(throws)),
            },
            watchers: Vec::new(),
            origin: row_origin(row_index),
        }
    }

    fn property(
        &self,
        name: &Name,
        ty: &Ty<WireName>,
        attrs: &ExportedFieldAttrs,
    ) -> cg::ClassProperty {
        cg::ClassProperty {
            name: name.clone(),
            docstring: attrs.docstring.clone(),
            ty: self.convert(ty),
            json_rename: attrs.json_rename.clone(),
            json_flatten: attrs.json_flatten,
            json_fallback: attrs.json_fallback,
        }
    }

    /// The package a head of this package's `.bmeta` names. Every head of a
    /// row the pool reads was checked to bind ([`check_heads`]).
    fn target(&self, head: &WireName) -> usize {
        self.program.meta_slots[self.index]
            .get(head.slot().0 as usize)
            .copied()
            .flatten()
            .unwrap_or_else(|| unreachable!("{head:?} was checked to bind"))
    }

    /// The pool key of a head.
    fn key(&self, head: &WireName) -> cg::Name {
        cg::Name::qualified(
            self.program.labels[self.target(head)].clone(),
            head.namespace().clone(),
            head.name().clone(),
        )
    }

    /// The media kind of a class head, when it is one of the `baml.media`
    /// classes.
    fn media(&self, head: &WireName) -> Option<MediaKind> {
        let language = self.program.packages[self.target(head)].language?;
        let path: Vec<&str> = head
            .namespace()
            .iter()
            .chain(std::iter::once(head.name()))
            .map(Name::as_str)
            .collect();
        match by_definition_path(language, &path)?.target {
            AliasTarget::Media(kind) => Some(kind),
            _ => None,
        }
    }

    /// A `.bmeta` type as generators read it. Non-generic alias references stay
    /// nominal; generic type aliases expand eagerly; any type equivalent to the
    /// unit type becomes `Null`; unions are canonical.
    fn convert(&self, ty: &Ty<WireName>) -> cg::Ty {
        let mut visiting = HashSet::new();
        let mut budget = MAX_ALIAS_EXPANSION_NODES;
        self.leaf(ty, None, &mut visiting, &mut budget)
            .canonicalize()
    }

    fn leaf(
        &self,
        ty: &Ty<WireName>,
        subst: Option<&HashMap<Name, cg::Ty>>,
        visiting: &mut HashSet<cg::Name>,
        budget: &mut usize,
    ) -> cg::Ty {
        if *budget == 0 {
            return cg::Ty::Unknown;
        }
        *budget -= 1;

        if matches!(ty, Ty::TypeAlias(_)) && self.unit.equivalent(ty, &Ty::Null) {
            return cg::Ty::Null;
        }
        if subst.is_none() && matches!(ty, Ty::Union(_)) && self.unit.equivalent(ty, &Ty::Null) {
            return cg::Ty::Null;
        }
        match ty {
            Ty::Int => cg::Ty::Int,
            Ty::Bigint => cg::Ty::Bigint,
            Ty::Float => cg::Ty::Float,
            Ty::String => cg::Ty::String,
            Ty::Bool => cg::Ty::Bool,
            Ty::Null => cg::Ty::Null,
            Ty::Uint8Array => cg::Ty::Uint8Array,
            Ty::Literal(literal, _) => cg::Ty::Literal(literal.clone(), Freshness::Regular),
            Ty::Class(head, _) if let Some(kind) = self.media(head) => cg::Ty::Media(kind),
            Ty::Class(head, args) => cg::Ty::Class(
                self.key(head),
                args.iter()
                    .map(|a| self.leaf(a, subst, visiting, budget))
                    .collect(),
            ),
            Ty::Interface(head, generics, associated) => cg::Ty::Interface(
                self.key(head),
                generics
                    .iter()
                    .map(|g| self.leaf(g, subst, visiting, budget))
                    .collect(),
                associated
                    .iter()
                    .map(|(name, ty)| (name.clone(), self.leaf(ty, subst, visiting, budget)))
                    .collect(),
            ),
            Ty::Enum(head) => cg::Ty::Enum(self.key(head)),
            Ty::EnumVariant(head, variant) => cg::Ty::EnumVariant(self.key(head), variant.clone()),
            Ty::TypeAlias(head) => cg::Ty::TypeAlias(self.key(head)),
            Ty::GenericTypeAlias(head, args) => {
                let alias_key = self.key(head);
                // Convert intermediate arguments with an independent per-arg
                // budget so discarded intermediate trees do not double-charge
                // the outer materialized output budget (only substituted
                // occurrences in the resulting tree are charged against
                // `budget`).
                let converted_args: Vec<cg::Ty> = args
                    .iter()
                    .map(|arg| {
                        let mut arg_budget = MAX_ALIAS_EXPANSION_NODES;
                        self.leaf(arg, subst, visiting, &mut arg_budget)
                            .canonicalize()
                    })
                    .collect();
                if *budget == 0 || !visiting.insert(alias_key.clone()) {
                    return cg::Ty::Unknown;
                }
                let target_idx = self.target(head);
                let target_pkg = &self.program.packages[target_idx];
                let result = if let Some(ExportedType::TypeAlias {
                    generic_params,
                    resolved,
                    ..
                }) = target_pkg
                    .meta
                    .rows
                    .lookup_type(head.namespace(), head.name())
                {
                    let sub_map: HashMap<Name, cg::Ty> = generic_params
                        .iter()
                        .zip(converted_args)
                        .map(|(param, arg)| (param.name().clone(), arg))
                        .collect();
                    let target_scope = self.program.scope(target_idx);
                    // Preserve any outer type params still in scope when checking
                    // whether a substituted projection's base is a valid TypeVar.
                    let _outer = target_scope.in_scope(self.generics.borrow().iter());
                    target_scope
                        .leaf(resolved, Some(&sub_map), visiting, budget)
                        .canonicalize()
                } else {
                    cg::Ty::Unknown
                };
                visiting.remove(&alias_key);
                result
            }
            Ty::List(inner) => cg::Ty::List(Box::new(self.leaf(inner, subst, visiting, budget))),
            Ty::Map { key, value, .. } => cg::Ty::Map {
                key: Box::new(self.leaf(key, subst, visiting, budget)),
                value: Box::new(self.leaf(value, subst, visiting, budget)),
            },
            Ty::Union(members) => {
                let converted: Vec<cg::Ty> = members
                    .iter()
                    .map(|m| self.leaf(m, subst, visiting, budget))
                    .collect();
                if is_unit_cg_members(&converted) {
                    cg::Ty::Null
                } else {
                    cg::Ty::Union(converted.into())
                }
            }
            Ty::Tuple(elements) => cg::Ty::Tuple(
                elements
                    .iter()
                    .map(|e| self.leaf(e, subst, visiting, budget))
                    .collect(),
            ),
            Ty::Function {
                params,
                ret,
                throws,
                ..
            } => cg::Ty::Function {
                params: params
                    .iter()
                    .map(|param| cg::CallableParam {
                        name: param.name.clone(),
                        ty: self.leaf(&param.ty, subst, visiting, budget),
                        mode: param.mode,
                        pass_mode: param.pass_mode,
                    })
                    .collect(),
                ret: Box::new(self.leaf(ret, subst, visiting, budget)),
                throws: Box::new(self.leaf(throws, subst, visiting, budget)),
            },
            Ty::Future(value, error) => cg::Ty::Future(
                Box::new(self.leaf(value, subst, visiting, budget)),
                Box::new(self.leaf(error, subst, visiting, budget)),
            ),
            Ty::ReadOnly(inner) => self.leaf(inner, subst, visiting, budget),
            Ty::Type => cg::Ty::Type,
            Ty::Resource => cg::Ty::Resource,
            Ty::PromptAst => cg::Ty::PromptAst,
            Ty::TypeVar(param) => match subst.and_then(|map| map.get(param.name())) {
                Some(bound_ty) => {
                    let cost = ty_node_count(bound_ty);
                    if cost > *budget {
                        *budget = 0;
                        cg::Ty::Unknown
                    } else {
                        *budget -= cost;
                        bound_ty.clone()
                    }
                }
                None => cg::Ty::TypeVar(param.clone()),
            },
            Ty::Unknown => cg::Ty::Unknown,
            Ty::Never => cg::Ty::Never,
            Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => {
                let converted_base = self.leaf(base, subst, visiting, budget);
                if matches!(&converted_base, cg::Ty::TypeVar(param)
                    if self.generics.borrow().contains(param.name()))
                {
                    cg::Ty::AssociatedTypeProjection {
                        base: Box::new(converted_base),
                        interface: Box::new(self.bound(interface, subst, visiting, budget)),
                        member: member.clone(),
                    }
                } else {
                    cg::Ty::Unknown
                }
            }
            Ty::Error => cg::Ty::Unknown,
        }
    }
}

/// Hard node-count ceiling when materializing a [`cg::Ty`] through generic
/// alias expansion. Matches `MAX_PLAIN_TY_NODES` in `baml_compiler2_hir_ty`
/// to prevent exponential doubling chains from exhausting memory.
const MAX_ALIAS_EXPANSION_NODES: usize = 16_384;

fn ty_node_count(ty: &cg::Ty) -> usize {
    let mut count = 1usize;
    let mut stack = vec![ty];
    while let Some(cur) = stack.pop() {
        match cur {
            cg::Ty::List(inner) => {
                count += 1;
                stack.push(inner);
            }
            cg::Ty::Map { key, value } => {
                count += 2;
                stack.push(key);
                stack.push(value);
            }
            cg::Ty::Future(v, e) => {
                count += 2;
                stack.push(v);
                stack.push(e);
            }
            cg::Ty::Class(_, args) | cg::Ty::Tuple(args) | cg::Ty::Union(args) => {
                count += args.len();
                stack.extend(args.iter());
            }
            cg::Ty::Interface(_, generics, assoc) => {
                count += generics.len() + assoc.len();
                stack.extend(generics.iter());
                stack.extend(assoc.iter().map(|(_, t)| t));
            }
            cg::Ty::Function {
                params,
                ret,
                throws,
            } => {
                count += params.len() + 2;
                stack.extend(params.iter().map(|p| &p.ty));
                stack.push(ret);
                stack.push(throws);
            }
            cg::Ty::AssociatedTypeProjection {
                base, interface, ..
            } => {
                count += 1 + interface.generics.len() + interface.associated_types.len();
                stack.push(base);
                stack.extend(interface.generics.iter());
                stack.extend(interface.associated_types.iter().map(|(_, t)| t));
            }
            _ => {}
        }
        if count > MAX_ALIAS_EXPANSION_NODES {
            return count;
        }
    }
    count
}

fn is_unit_cg(ty: &cg::Ty) -> bool {
    match ty {
        cg::Ty::Null => true,
        cg::Ty::Union(members) => is_unit_cg_members(members),
        _ => false,
    }
}

fn is_unit_cg_members(members: &[cg::Ty]) -> bool {
    !members.is_empty()
        && members
            .iter()
            .all(|m| matches!(m, cg::Ty::Never) || is_unit_cg(m))
        && members.iter().any(is_unit_cg)
}

/// Whether a method row is an instance method (its first parameter is `self`).
fn is_instance_row(row: &ExportedFunction<WireName>) -> bool {
    row.params
        .first()
        .and_then(|param| param.name.as_ref())
        .is_some_and(|param| param.as_str() == "self")
}

/// Default representation derived from `.bmeta` (`has_default` only; exact
/// default expressions are omitted from `.bmeta`).
fn param_default(mode: FunctionParamMode) -> Option<cg::FunctionArgumentDefault> {
    match mode {
        FunctionParamMode::Optional => {
            Some(cg::FunctionArgumentDefault::Expression { source: None })
        }
        FunctionParamMode::Required => None,
    }
}

/// An interface's default method instantiated for one implementation.
struct Instantiate<'a> {
    interface: &'a cg::Name,
    self_param: &'a Name,
    self_ty: &'a cg::Ty,
    params: &'a [Name],
    args: &'a [cg::Ty],
    bindings: &'a [(Name, cg::Ty)],
}

impl Instantiate<'_> {
    fn ty(&self, ty: &cg::Ty) -> cg::Ty {
        match ty {
            cg::Ty::TypeVar(param) if param.name() == self.self_param => self.self_ty.clone(),
            cg::Ty::TypeVar(param) => match self.params.iter().position(|p| p == param.name()) {
                Some(i) => self.args.get(i).cloned().unwrap_or(cg::Ty::Unknown),
                None => ty.clone(),
            },
            cg::Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } if matches!(base.as_ref(), cg::Ty::TypeVar(p) if p.name() == self.self_param) => {
                if &interface.name == self.interface {
                    self.bindings
                        .iter()
                        .find(|(name, _)| name == member)
                        .map_or(cg::Ty::Unknown, |(_, ty)| ty.clone())
                } else {
                    cg::Ty::AssociatedTypeProjection {
                        base: Box::new(self.self_ty.clone()),
                        interface: Box::new(cg::InterfaceBound::new(
                            interface.name.clone(),
                            interface.generics.iter().map(|g| self.ty(g)).collect(),
                            interface
                                .associated_types
                                .iter()
                                .map(|(n, t)| (n.clone(), self.ty(t)))
                                .collect(),
                        )),
                        member: member.clone(),
                    }
                }
            }
            _ => ty.map_children(&mut |child| self.ty(child)),
        }
        .canonicalize()
    }

    fn function(&self, function: &cg::Function) -> cg::Function {
        cg::Function {
            arguments: function
                .arguments
                .iter()
                .map(|argument| cg::FunctionArgument {
                    ty: self.ty(&argument.ty),
                    ..argument.clone()
                })
                .collect(),
            return_type: self.ty(&function.return_type),
            throws: function.throws.as_ref().map(|t| self.ty(t)),
            ..function.clone()
        }
    }
}

fn enum_variant(name: &Name, attrs: Option<&ExportedEnumVariantAttrs>) -> cg::EnumVariant {
    cg::EnumVariant {
        name: name.clone(),
        docstring: attrs.and_then(|a| a.docstring.clone()),
        value: name.to_string(),
        json_rename: attrs.and_then(|a| a.json_rename.clone()),
    }
}

fn is_prelude_internal(name: &cg::Name, prelude_packages: &HashSet<Package>) -> bool {
    let ident = name.name().as_str();
    prelude_packages.contains(name.key()) && ident.starts_with('_') && !ident.starts_with("__")
}

fn collect_ty_names(ty: &cg::Ty, out: &mut Vec<cg::Name>) {
    cg::visit_type(ty, &mut |node| match node {
        cg::Ty::Class(name, _)
        | cg::Ty::Enum(name)
        | cg::Ty::TypeAlias(name)
        | cg::Ty::Interface(name, _, _)
        | cg::Ty::EnumVariant(name, _) => out.push(name.clone()),
        cg::Ty::AssociatedTypeProjection { interface, .. } => out.push(interface.name.clone()),
        _ => {}
    });
}

fn collect_fn_names(function: &cg::Function, out: &mut Vec<cg::Name>) {
    for arg in &function.arguments {
        collect_ty_names(&arg.ty, out);
    }
    collect_ty_names(&function.return_type, out);
    if let Some(throws) = &function.throws {
        collect_ty_names(throws, out);
    }
    for (_, watcher) in &function.watchers {
        collect_ty_names(watcher, out);
    }
}

/// Remove `_`-prefixed stdlib implementation helpers that no public symbol in
/// the pool references (directly or transitively).
///
/// Pure-BAML stdlib modules define internal `_`-prefixed state classes and
/// functions (for example `baml.json._SchemaAnalysis`, which holds
/// `map<reflect.Type, int>`). Keeping unreachable stdlib internals in the SDK
/// symbol pool leaks non-host-representable helper types into generated SDKs
/// and fails host map-key validation. Any `_`-prefixed stdlib type that IS
/// referenced by a public signature (such as `baml.http._ResponseBody` or
/// `baml.stream._StreamValue`) remains reachable and is retained.
fn prune_unreachable_prelude_internals(pool: &mut SymbolPool, prelude_packages: &HashSet<Package>) {
    let mut reachable: HashSet<cg::Name> = pool
        .keys()
        .filter(|name| !is_prelude_internal(name, prelude_packages))
        .cloned()
        .collect();
    let mut queue: Vec<cg::Name> = reachable.iter().cloned().collect();
    let mut activated_impls: HashSet<(cg::Name, usize)> = HashSet::new();

    loop {
        while let Some(name) = queue.pop() {
            let Some(symbol) = pool.get(&name) else {
                continue;
            };
            let mut refs = Vec::new();
            match symbol {
                cg::Symbol::Function(function) => collect_fn_names(function, &mut refs),
                cg::Symbol::Class(class) => {
                    for prop in &class.properties {
                        collect_ty_names(&prop.ty, &mut refs);
                    }
                    for method in class.static_methods.iter().chain(&class.instance_methods) {
                        collect_fn_names(method, &mut refs);
                    }
                }
                cg::Symbol::Enum(_) => {}
                cg::Symbol::TypeAlias(alias) => collect_ty_names(&alias.resolves_to, &mut refs),
                cg::Symbol::Interface(interface) => {
                    for req in &interface.requires {
                        refs.push(req.name.clone());
                        for arg in &req.args {
                            collect_ty_names(arg, &mut refs);
                        }
                    }
                    for assoc in &interface.associated_types {
                        if let Some(bound) = &assoc.bound {
                            refs.push(bound.name.clone());
                            for generic in &bound.generics {
                                collect_ty_names(generic, &mut refs);
                            }
                            for (_, ty) in &bound.associated_types {
                                collect_ty_names(ty, &mut refs);
                            }
                        }
                        if let Some(default) = &assoc.default {
                            collect_ty_names(default, &mut refs);
                        }
                    }
                    for method in &interface.methods {
                        collect_fn_names(&method.function, &mut refs);
                    }
                }
            }
            for target in refs {
                if pool.contains_key(&target) && reachable.insert(target.clone()) {
                    queue.push(target);
                }
            }
        }

        // Activate interface implementations whose `for_ty` only names
        // already-reachable symbols. This avoids keeping an internal helper
        // class alive solely because it implements a public interface (e.g.
        // `baml.ops.Display`), while still tracing implementations for
        // reachable types.
        let mut newly_found = Vec::new();
        for (iface_name, symbol) in pool.iter() {
            if !reachable.contains(iface_name) {
                continue;
            }
            let cg::Symbol::Interface(interface) = symbol else {
                continue;
            };
            for (idx, imp) in interface.implementations.iter().enumerate() {
                if activated_impls.contains(&(iface_name.clone(), idx)) {
                    continue;
                }
                let mut for_names = Vec::new();
                collect_ty_names(&imp.for_ty, &mut for_names);
                if for_names
                    .iter()
                    .all(|n| !is_prelude_internal(n, prelude_packages) || reachable.contains(n))
                {
                    activated_impls.insert((iface_name.clone(), idx));
                    for arg in &imp.interface_args {
                        collect_ty_names(arg, &mut newly_found);
                    }
                    for (_, ty) in &imp.associated_types {
                        collect_ty_names(ty, &mut newly_found);
                    }
                    for method in &imp.methods {
                        collect_fn_names(&method.function, &mut newly_found);
                    }
                }
            }
        }
        for target in newly_found {
            if pool.contains_key(&target) && reachable.insert(target.clone()) {
                queue.push(target);
            }
        }
        if queue.is_empty() {
            break;
        }
    }

    pool.retain(|name, _| reachable.contains(name));
    for symbol in pool.values_mut() {
        if let cg::Symbol::Interface(interface) = symbol {
            interface.implementations.retain(|imp| {
                let mut for_names = Vec::new();
                collect_ty_names(&imp.for_ty, &mut for_names);
                for_names
                    .iter()
                    .all(|n| !is_prelude_internal(n, prelude_packages) || reachable.contains(n))
            });
        }
    }
}

/// Whether a type is function-shaped, directly or through a union arm.
fn is_function_shaped(ty: &cg::Ty) -> bool {
    match ty {
        cg::Ty::Function { .. } => true,
        cg::Ty::Union(members) => members.iter().any(is_function_shaped),
        _ => false,
    }
}
