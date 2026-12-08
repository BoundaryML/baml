//! The symbol pool SDK generators read ([`SymbolPool`]), built from a
//! program's compiled BCU files alone: it runs no compiler query and needs no
//! database.
//!
//! Each package of the program brings its `.bmeta` ([`BcuMeta`]) and its
//! `.bcu` ([`BcuModule`]). Types and signatures come from the `.bmeta`, where
//! type aliases stay nominal. The rest comes from the `.bcu`: docstrings, JSON
//! attributes, how a class crosses the boundary, the LLM flag, a function's
//! origin, source positions and parameter defaults. The two files are joined
//! by namespace and name: a type by its row key and its `LocalTypeDef`, a free
//! function by `FuncKey::Free`, a method by its name among its class's
//! methods.
//!
//! The filters and type rules are those of the compiler-side builder
//! (`baml_ide::build_symbol_pool`, which this builder replaced), with the
//! same meaning.
//!
//! Interfaces reach the pool as tables ([`cg::Interface`]): their associated
//! types and every implementation in the program, so a generator can type an
//! associated-type projection (`T.Item`). A projection reaches the pool only
//! when its base is a type parameter in scope: the function's, the method's
//! or its class's (an interface's own and an implementation's own, in their
//! tables). Any other projection is `unknown`, as before the pool carried
//! projections; the compiler resolves those before they are written.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::PathBuf,
};

use baml_base::{LangPackage, MediaKind, Name};
use baml_bcu::{
    BcuFileId, BcuMeta, BcuModule, ExportedFunction, ExportedType, FuncKey, LocalClassDecl,
    LocalEnumDecl, LocalFunc, LocalTypeDecl, LocalTypeSpan,
    mir::{FunctionMeta, FunctionOrigin, MirFunctionKind, ParamDefault},
};
use baml_sdkgen_types::{self as cg, SymbolPool};
use baml_type::{
    BuiltinKind, Freshness, Interface, Package, ParamTy, RESERVED_USER_PACKAGE, ResolvedAliases,
    Ty, WireName,
    compiler_aliases::{AliasTarget, by_definition_path},
    normalize::{ProjectionStep, TypeContext, WellKnownHead},
    wire::{DepSlot, Locator},
};

/// One package of a program, as [`pool_from_bcu`] reads it.
pub struct PoolPackage<'a> {
    pub meta: &'a BcuMeta,
    pub module: &'a BcuModule,
    /// The language package this is, if it is one. The prelude slots of every
    /// `.bmeta` for that language bind to it.
    pub language: Option<LangPackage>,
    /// The package's edges: each name it reaches a package under, with that
    /// package's index in the program. The `.bmeta` slots are bound through
    /// them the way the linker binds them.
    pub edges: Vec<(Name, usize)>,
    /// The directory the `.bcu`'s package-relative file paths are relative
    /// to, as the compiler spells it; `None` when the paths are already whole
    /// (a standard-library package's are `<builtin>/...`). A symbol's origin
    /// path is this joined with its file. Generators only sort by it.
    pub source_dir: Option<PathBuf>,
    /// The package's label as the compiler displays it from the root's
    /// viewpoint (`Viewpoint::display_label`, the linker's `display_name`):
    /// its declared name, else the edge name its nearest dependent reaches it
    /// by. A dependency's symbols are keyed under it; the root's are `Local`.
    pub label: Name,
}

/// Why [`pool_from_bcu`] could not read a program.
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
    #[error("package `{package}`: `{item}` has no {missing}")]
    MissingDeclaration {
        package: String,
        item: String,
        missing: &'static str,
    },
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
/// [`PoolError`] when `root` or an edge names no package, when a type the
/// pool reads names a `.bmeta` slot that binds to no package, or when a
/// `.bmeta` row has no counterpart in its `.bcu`. A slot that binds to no
/// package is not an error by itself: an edge to a package with no files
/// has a slot and nothing that names it, as in the linker.
pub fn pool_from_bcu(packages: &[PoolPackage<'_>], root: usize) -> Result<SymbolPool, PoolError> {
    let program = Program::new(packages, root)?;
    let mut pool = SymbolPool::new();
    for index in 0..packages.len() {
        program.scope(index).contribute(&mut pool)?;
    }
    // Implementations last: one may name an interface of any package.
    for index in 0..packages.len() {
        program.scope(index).contribute_implementations(&mut pool);
    }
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
        for types in package.meta.rows.types.values() {
            for row in types.values() {
                if let ExportedType::TypeAlias { qtn, resolved } = row {
                    aliases.insert(qtn.clone(), resolved.clone());
                }
            }
        }
        // A type alias resolves only within its own package, as in the
        // compiler-side builder: these are the package's own aliases.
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
            recursive: resolved.recursive,
            generics: RefCell::new(Vec::new()),
        }
    }
}

/// Bind each slot of a `.bmeta` dependency table to a package, the way the
/// linker does: a prelude slot to the language package of its kind, a direct
/// slot through the owner's edge of its name, a transitive slot through the
/// named edge of the package an earlier slot bound. A slot whose package is
/// not in the program (an edge to a package with no files) stays `None`.
fn bind_slots(
    packages: &[PoolPackage<'_>],
    owner: usize,
    dependencies: &[Locator],
) -> Vec<Option<usize>> {
    let edge = |package: usize, name: &Name| {
        packages[package]
            .edges
            .iter()
            .find(|(edge, _)| edge == name)
            .map(|&(_, target)| target)
    };
    let mut bound = vec![Some(owner)];
    for locator in dependencies {
        let target = match locator {
            Locator::Prelude(language) => packages
                .iter()
                .position(|package| package.language == Some(*language)),
            Locator::Direct { edge: name, .. } => edge(owner, name),
            Locator::Transitive { via, edge: name } => bound
                .get(via.0 as usize)
                .copied()
                .flatten()
                .and_then(|via| edge(via, name)),
        };
        bound.push(target);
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
/// itself, else a dependency under the label the compiler gave it. A
/// dependency labelled `user` is one the compiler could not label: `user` is
/// a reserved edge name and a package's stand-in, never a dependency's own.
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

/// The type context deciding which types are the unit type, with one
/// package's own aliases in view. Every question but alias expansion is
/// answered opaquely, as by the compiler's `AliasEquivCtx`.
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
    fn interface(
        &self,
        row: &ExportedType<WireName>,
        spans: &HashMap<(&[Name], &Name), &LocalTypeSpan>,
    ) -> Option<cg::Interface> {
        let ExportedType::Interface {
            qtn,
            self_param,
            generic_params,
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
        Some(cg::Interface {
            name: self.key(qtn),
            generic_params: generic_params.iter().map(|p| p.name().clone()).collect(),
            associated_types: associated_types
                .iter()
                .map(|assoc| cg::AssociatedType {
                    name: assoc.name.clone(),
                    bound: assoc.bound.as_ref().map(|bound| self.bound(bound)),
                    default: assoc.default.as_ref().map(|ty| self.convert(ty)),
                })
                .collect(),
            self_param: self_param.name().clone(),
            methods: required_methods
                .iter()
                .map(|row| (row, false))
                .chain(default_methods.iter().map(|row| (row, true)))
                .map(|(row, default)| {
                    let is_instance = is_instance_row(row);
                    cg::InterfaceMethod {
                        function: self.exported_function(row, is_instance),
                        is_instance,
                        default,
                    }
                })
                .collect(),
            implementations: Vec::new(),
            origin: spans
                .get(&(qtn.namespace().as_slice(), qtn.name()))
                .map_or_else(
                    || cg::Origin {
                        source_file_path: String::new(),
                        span_start: 0,
                    },
                    |span| cg::Origin {
                        source_file_path: self.source_path(Some(span.span.file)),
                        span_start: span.span.start,
                    },
                ),
        })
    }

    /// Add this package's implementations to the tables of the interfaces
    /// they implement. One whose interface is not in the pool, or that names
    /// an unbound slot, is left out.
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
            // The methods it writes, then the interface's defaults it does
            // not write, instantiated for it.
            let mut methods: Vec<cg::ImplementationMethod> = row
                .methods
                .iter()
                .map(|method| {
                    let is_instance = is_instance_row(method);
                    cg::ImplementationMethod {
                        function: self.exported_function(method, is_instance),
                        is_instance,
                        default: false,
                        access: cg::MethodAccess::Plain,
                    }
                })
                .collect();
            let written: HashSet<Name> = row.methods.iter().map(|m| m.name.clone()).collect();
            let instantiate = Instantiate {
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

    /// A method row of an interface or an implementation as a function. Its
    /// `.bcu` body is not looked up: no docstring and no parameter defaults
    /// (the `.bmeta` row has neither).
    fn exported_function(&self, row: &ExportedFunction<WireName>, skip_self: bool) -> cg::Function {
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
            docstring: None,
            arguments: row
                .params
                .iter()
                .skip(usize::from(skip_self))
                .map(|param| cg::FunctionArgument {
                    name: param.name.clone().unwrap_or_else(|| Name::new("")),
                    docstring: None,
                    ty: self.convert(&param.ty),
                    default: None,
                    injected: false,
                })
                .collect(),
            return_type: self.convert(&row.return_type),
            throws: match &row.callable_throws {
                Ty::Never => None,
                throws => Some(self.convert(throws)),
            },
            watchers: Vec::new(),
            origin: cg::Origin {
                source_file_path: String::new(),
                span_start: 0,
            },
        }
    }

    /// An interface constraint (a bound, a projection's interface).
    fn bound(&self, interface: &Interface<WireName>) -> cg::InterfaceBound {
        cg::InterfaceBound::new(
            self.key(&interface.name),
            interface
                .generics
                .iter()
                .map(|ty| self.convert(ty))
                .collect(),
            interface
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), self.convert(ty)))
                .collect(),
        )
    }

    fn contribute(&self, pool: &mut SymbolPool) -> Result<(), PoolError> {
        let module = self.package.module;
        let type_defs: HashMap<(&[Name], &Name), &LocalTypeDecl> = module
            .type_defs
            .locals()
            .iter()
            .map(|def| ((def.namespace.as_slice(), &def.name), &def.decl))
            .collect();
        let type_spans: HashMap<(&[Name], &Name), &LocalTypeSpan> = module
            .type_spans
            .iter()
            .map(|span| ((span.namespace.as_slice(), &span.name), span))
            .collect();

        for types in self.package.meta.rows.types.values() {
            for row in types.values() {
                let (qtn, symbol) = match row {
                    ExportedType::Class {
                        qtn,
                        body,
                        methods,
                        generic_params,
                        ..
                    } => {
                        let Some(LocalTypeDecl::Class(decl)) =
                            type_defs.get(&(qtn.namespace().as_slice(), qtn.name()))
                        else {
                            return Err(self.missing(qtn, "class declaration in its .bcu"));
                        };
                        let key = self.key(qtn);
                        let _scope = self.in_scope(generic_params.iter().map(ParamTy::name));
                        let (static_methods, instance_methods) =
                            self.methods(qtn, decl, methods)?;
                        let class = cg::Class {
                            name: key,
                            generic_params: generic_params
                                .iter()
                                .map(|param| param.name().clone())
                                .collect(),
                            docstring: decl.docstring.clone(),
                            properties: body
                                .fields()
                                .iter()
                                .map(|(name, ty, _)| self.property(decl, name, ty))
                                .collect(),
                            crossing: decl.declared_crossing,
                            json_omit_nulls: decl.json_omit_nulls,
                            static_methods,
                            instance_methods,
                            origin: self.type_origin(&type_spans, qtn)?,
                        };
                        (qtn, cg::Symbol::Class(class))
                    }
                    ExportedType::Enum { qtn, variants } => {
                        let Some(LocalTypeDecl::Enum(decl)) =
                            type_defs.get(&(qtn.namespace().as_slice(), qtn.name()))
                        else {
                            return Err(self.missing(qtn, "enum declaration in its .bcu"));
                        };
                        let enum_ = cg::Enum {
                            name: self.key(qtn),
                            docstring: decl.docstring.clone(),
                            variants: variants
                                .iter()
                                .map(|variant| enum_variant(decl, variant))
                                .collect(),
                            origin: self.type_origin(&type_spans, qtn)?,
                        };
                        (qtn, cg::Symbol::Enum(enum_))
                    }
                    ExportedType::TypeAlias { qtn, resolved } => {
                        let alias = cg::TypeAlias {
                            name: self.key(qtn),
                            resolves_to: self.convert(resolved),
                            recursive: self.recursive.contains(qtn),
                            origin: self.type_origin(&type_spans, qtn)?,
                        };
                        (qtn, cg::Symbol::TypeAlias(alias))
                    }
                    // An interface is a table for generators; they still emit
                    // erased tokens from the type references that name it.
                    ExportedType::Interface { qtn, .. } => match self.interface(row, &type_spans) {
                        Some(interface) => (qtn, cg::Symbol::Interface(interface)),
                        None => continue,
                    },
                };
                pool.insert(self.key(qtn), symbol);
            }
        }

        let free_funcs: HashMap<&FuncKey, &LocalFunc> = module
            .funcs
            .locals()
            .iter()
            .filter(|func| matches!(func.key, FuncKey::Free(_)))
            .map(|func| (&func.key, func))
            .collect();
        for (namespace, functions) in &self.package.meta.rows.functions {
            for (name, row) in functions {
                let qtn = WireName::own(namespace.clone(), name.clone());
                // A function that owns no slot (a builtin lowered at its call
                // site) has no `.bcu` entry, and no host can call it.
                let Some(local) = free_funcs.get(&FuncKey::Free(qtn.clone())) else {
                    if row
                        .builtin_kind
                        .is_some_and(BuiltinKind::lowers_at_call_site)
                    {
                        continue;
                    }
                    return Err(self.missing(&qtn, "function in its .bcu"));
                };
                // Internal-origin functions (`<Client>$new`, test registrars —
                // the only language-internal functions) are runtime plumbing.
                if local.body.origin == FunctionOrigin::Internal
                    || self.hidden(name, namespace)
                    || lowers_at_call_site(row, local)
                {
                    continue;
                }
                let function = self.function(name, row, local, false);
                pool.insert(self.key(&qtn), cg::Symbol::Function(function));
            }
        }
        Ok(())
    }

    fn missing(&self, qtn: &WireName, missing: &'static str) -> PoolError {
        PoolError::MissingDeclaration {
            package: self.package.label.to_string(),
            item: dotted(qtn),
            missing,
        }
    }

    /// A class's methods a host may call, static and instance, in
    /// declaration order.
    fn methods(
        &self,
        class: &WireName,
        decl: &LocalClassDecl,
        rows: &[ExportedFunction<WireName>],
    ) -> Result<(Vec<cg::Function>, Vec<cg::Function>), PoolError> {
        let module = self.package.module;
        let mut static_methods = Vec::new();
        let mut instance_methods = Vec::new();
        for (name, func_id) in &decl.methods {
            let Some(local) = module.local_func(*func_id) else {
                return Err(self.missing(class, "method function in its .bcu"));
            };
            let Some(row) = rows.iter().find(|row| &row.name == name) else {
                return Err(self.missing(class, "method row in its .bmeta"));
            };
            // Auto-derived methods (`to_json` / `from_json`) are language
            // plumbing, not API.
            if local.body.origin == FunctionOrigin::AutoDerive
                || self.hidden(name, class.namespace())
                || lowers_at_call_site(row, local)
            {
                continue;
            }
            let is_instance = row
                .params
                .first()
                .and_then(|param| param.name.as_ref())
                .is_some_and(|param| param.as_str() == "self");
            let method = self.function(name, row, local, is_instance);
            if is_instance {
                instance_methods.push(method);
            } else {
                static_methods.push(method);
            }
        }
        Ok((static_methods, instance_methods))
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
        local: &LocalFunc,
        skip_self: bool,
    ) -> cg::Function {
        let signature = local.body.signature.as_ref();
        let _scope = self.in_scope(row.generic_params.iter().map(ParamTy::name));
        // The compiler injects a `client` override on LLM functions and on
        // their `@build_request` / `@stream` companions, typed as an
        // interface no host can represent: it never reaches the pool. The
        // injected `on_event` listener stays, marked as injected.
        let injects_client = local.body.body_meta == Some(FunctionMeta::Llm)
            || name.as_str().ends_with("@stream")
            || name.as_str().ends_with("@build_request");
        let arguments = row
            .params
            .iter()
            .enumerate()
            .skip(usize::from(skip_self))
            .filter(|(_, param)| {
                !(injects_client && param.name.as_ref().is_some_and(|n| n.as_str() == "client"))
            })
            .map(|(index, param)| {
                let ty = self.convert(&param.ty);
                let name = param.name.clone().unwrap_or_else(|| Name::new(""));
                cg::FunctionArgument {
                    injected: injects_client
                        && name.as_str() == "on_event"
                        && is_function_shaped(&ty),
                    name,
                    docstring: None,
                    ty,
                    default: signature
                        .and_then(|signature| signature.param_defaults.get(index))
                        .and_then(Option::as_ref)
                        .map(argument_default),
                }
            })
            .collect();
        cg::Function {
            name: name.clone(),
            // Synthetic effect parameters are inferred from callbacks, not
            // bound by a user: no SDK sees them as generics.
            generic_params: row
                .generic_params
                .iter()
                .map(ParamTy::name)
                .filter(|param| !cg::is_synthetic_effect_param(param))
                .cloned()
                .collect(),
            docstring: signature.and_then(|signature| signature.docstring.clone()),
            arguments,
            return_type: self.convert(&row.return_type),
            throws: match &row.callable_throws {
                Ty::Never => None,
                throws => Some(self.convert(throws)),
            },
            watchers: Vec::new(),
            origin: cg::Origin {
                source_file_path: self.source_path(local.file),
                span_start: local.body.span.map_or(0, |span| span.start),
            },
        }
    }

    fn property(&self, decl: &LocalClassDecl, name: &Name, ty: &Ty<WireName>) -> cg::ClassProperty {
        let field = decl.fields.iter().find(|field| &field.name == name);
        cg::ClassProperty {
            name: name.clone(),
            docstring: field.and_then(|field| field.docstring.clone()),
            ty: self.convert(ty),
            json_rename: field.and_then(|field| field.json_rename.clone()),
            json_flatten: field.is_some_and(|field| field.json_flatten),
            json_fallback: field.is_some_and(|field| field.json_fallback),
        }
    }

    fn type_origin(
        &self,
        spans: &HashMap<(&[Name], &Name), &LocalTypeSpan>,
        qtn: &WireName,
    ) -> Result<cg::Origin, PoolError> {
        let Some(span) = spans.get(&(qtn.namespace().as_slice(), qtn.name())) else {
            return Err(self.missing(qtn, "declaration span in its .bcu"));
        };
        Ok(cg::Origin {
            source_file_path: self.source_path(Some(span.span.file)),
            span_start: span.span.start,
        })
    }

    fn source_path(&self, file: Option<BcuFileId>) -> String {
        let relative = file
            .and_then(|file| self.package.module.files.get(file.as_usize()))
            .map_or("", String::as_str);
        match &self.package.source_dir {
            Some(dir) => dir.join(relative).to_string_lossy().into_owned(),
            None => relative.to_owned(),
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

    /// A `.bmeta` type as generators read it. Alias references stay nominal;
    /// any type equivalent to the unit type becomes `Null`; unions are
    /// canonical.
    fn convert(&self, ty: &Ty<WireName>) -> cg::Ty {
        self.leaf(ty).canonicalize()
    }

    fn leaf(&self, ty: &Ty<WireName>) -> cg::Ty {
        let convert = |ty: &Ty<WireName>| self.leaf(ty);
        // Only an alias or a union can denote the unit type without being
        // spelled `null`.
        if matches!(ty, Ty::TypeAlias(_) | Ty::Union(_)) && self.unit.equivalent(ty, &Ty::Null) {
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
            // A host knows a `baml.media` class's values as media.
            Ty::Class(head, _) if let Some(kind) = self.media(head) => cg::Ty::Media(kind),
            Ty::Class(head, args) => {
                cg::Ty::Class(self.key(head), args.iter().map(convert).collect())
            }
            Ty::Interface(head, generics, associated) => cg::Ty::Interface(
                self.key(head),
                generics.iter().map(convert).collect(),
                associated
                    .iter()
                    .map(|(name, ty)| (name.clone(), convert(ty)))
                    .collect(),
            ),
            Ty::Enum(head) => cg::Ty::Enum(self.key(head)),
            Ty::EnumVariant(head, variant) => cg::Ty::EnumVariant(self.key(head), variant.clone()),
            Ty::TypeAlias(head) => cg::Ty::TypeAlias(self.key(head)),
            Ty::List(inner) => cg::Ty::List(Box::new(convert(inner))),
            Ty::Map { key, value, .. } => cg::Ty::Map {
                key: Box::new(convert(key)),
                value: Box::new(convert(value)),
            },
            Ty::Union(members) => cg::Ty::Union(members.iter().map(convert).collect()),
            Ty::Tuple(elements) => cg::Ty::Tuple(elements.iter().map(convert).collect()),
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
                        ty: convert(&param.ty),
                        mode: param.mode,
                    })
                    .collect(),
                ret: Box::new(convert(ret)),
                throws: Box::new(convert(throws)),
            },
            Ty::Future(value, error) => {
                cg::Ty::Future(Box::new(convert(value)), Box::new(convert(error)))
            }
            Ty::Type => cg::Ty::Type,
            Ty::Resource => cg::Ty::Resource,
            Ty::PromptAst => cg::Ty::PromptAst,
            Ty::TypeVar(param) => cg::Ty::TypeVar(param.clone()),
            Ty::Unknown => cg::Ty::Unknown,
            Ty::Never => cg::Ty::Never,
            // `T.Item` with `T` a type parameter in scope; the node's
            // invariant (`baml_type::CodegenTy`).
            Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
            } if matches!(base.as_ref(), Ty::TypeVar(param)
                if self.generics.borrow().contains(param.name())) =>
            {
                cg::Ty::AssociatedTypeProjection {
                    base: Box::new(convert(base)),
                    interface: Box::new(self.bound(interface)),
                    member: member.clone(),
                }
            }
            // Any other projection the compiler resolves before writing it,
            // and `Error` is a recovery state: neither is in a checked
            // program's artifacts. Both stay `unknown`, as they were.
            Ty::AssociatedTypeProjection { .. } | Ty::Error => cg::Ty::Unknown,
        }
    }
}

/// Whether a method row is an instance method (its first parameter is
/// `self`).
fn is_instance_row(row: &ExportedFunction<WireName>) -> bool {
    row.params
        .first()
        .and_then(|param| param.name.as_ref())
        .is_some_and(|param| param.as_str() == "self")
}

/// An interface's default method instantiated for one implementation:
/// `Self` is the implementor, the interface's type parameters its
/// arguments, and `Self.X` the implementation's binding of `X`.
struct Instantiate<'a> {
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
            cg::Ty::AssociatedTypeProjection { base, member, .. }
                if matches!(base.as_ref(), cg::Ty::TypeVar(p) if p.name() == self.self_param) =>
            {
                self.bindings
                    .iter()
                    .find(|(name, _)| name == member)
                    .map_or(cg::Ty::Unknown, |(_, ty)| ty.clone())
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

fn enum_variant(decl: &LocalEnumDecl, name: &Name) -> cg::EnumVariant {
    let variant = decl.variants.iter().find(|variant| &variant.name == name);
    cg::EnumVariant {
        name: name.clone(),
        docstring: variant.and_then(|variant| variant.docstring.clone()),
        value: name.to_string(),
        json_rename: variant.and_then(|variant| variant.json_rename.clone()),
    }
}

/// Whether a function is a builtin lowered where it is called (an
/// intrinsic, `$await_any`, the spawn terminal): it has no function a host
/// could call by name.
fn lowers_at_call_site(row: &ExportedFunction<WireName>, local: &LocalFunc) -> bool {
    row.builtin_kind
        .is_some_and(BuiltinKind::lowers_at_call_site)
        || matches!(
            local.body.kind,
            MirFunctionKind::Builtin { kind, .. } if kind.lowers_at_call_site()
        )
}

/// Whether a type is function-shaped, directly or through a union arm: the
/// injected `on_event` listener always is, so a user parameter that only
/// shares the name is not marked injected.
fn is_function_shaped(ty: &cg::Ty) -> bool {
    match ty {
        cg::Ty::Function { .. } => true,
        cg::Ty::Union(members) => members.iter().any(is_function_shaped),
        _ => false,
    }
}

fn argument_default(default: &ParamDefault) -> cg::FunctionArgumentDefault {
    match default {
        ParamDefault::Null => cg::FunctionArgumentDefault::Null,
        ParamDefault::Literal(literal) => {
            cg::FunctionArgumentDefault::Literal(cg::DefaultLiteral::Scalar(literal.clone()))
        }
        ParamDefault::EmptyList => {
            cg::FunctionArgumentDefault::Literal(cg::DefaultLiteral::EmptyList)
        }
        ParamDefault::EmptyMap => {
            cg::FunctionArgumentDefault::Literal(cg::DefaultLiteral::EmptyMap)
        }
        ParamDefault::Expression(source) => cg::FunctionArgumentDefault::Expression {
            source: Some(source.clone()),
        },
    }
}
