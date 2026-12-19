use std::collections::{BTreeMap, BTreeSet};

use baml_base::{Name, SourceFile};
pub use baml_bcu::{
    BcuMeta, COMPILER_VERSION, ExportedAssociatedType, ExportedClassBody, ExportedFieldAttrs,
    ExportedFunction, ExportedImpl, ExportedImplOrigin, ExportedType, ExportedValue,
    FunctionThrowSets, PackageInterface, ReExport, ThrowFact, throw_set_key,
};
use baml_compiler2_ast::BuiltinKind;
use baml_compiler2_hir::{
    contributions::Definition,
    file_package,
    loc::{ClassLoc, EnumLoc, FunctionLoc, InterfaceLoc, TypeAliasLoc},
    package::{
        DependencyTable, PackageItems, PathHead, edge_table, is_precompiled_stdlib,
        is_served_from_interface,
    },
};
use baml_type::{
    DeclName, FunctionParamMode, FunctionParamTy, Head, ParamTy, Ty, WireName,
    wire::{Dependencies, Digest},
};
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    callable::{ExternalCallTarget, ExternalLinkability},
    extern_loc::{ExternFunctionLoc, ExternLetLoc, extern_function_named, mounted_let_named},
    lower::qualify_def,
    render::{Spell, Viewpoint},
};

#[derive(Debug, Clone, PartialEq)]
pub struct FileInterfaceFragment {
    pub ns_path: Vec<Name>,
    pub types: IndexMap<Name, ExportedType>,
    pub functions: IndexMap<Name, ExportedFunction>,
    pub values: IndexMap<Name, ExportedValue>,
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct CallableThrowsFragment<N: Head = DeclName> {
    pub by_id: BTreeMap<u32, Ty<N>>,
}

impl<N: Head> CallableThrowsFragment<N> {
    pub fn map_heads<M: Head>(&self, f: &mut impl FnMut(&N) -> M) -> CallableThrowsFragment<M> {
        CallableThrowsFragment {
            by_id: self
                .by_id
                .iter()
                .map(|(id, ty)| (*id, ty.map_heads(f)))
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedSource {
    Item,
    Builtin,
}

pub enum ResolvedValue<'db> {
    Source(Definition<'db>),
    External(ExternFunctionLoc<'db>),
    ExternalLet(ExternLetLoc<'db>),
}

pub fn exported_takes_self(function: &ExportedFunction) -> bool {
    function
        .params
        .first()
        .and_then(|param| param.name.as_ref())
        .is_some_and(|name| name.as_str() == "self")
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackageResolutionContext<'db> {
    pub own_items: PackageItems<'db>,
    pub dep_interfaces: Vec<(Name, baml_base::SourceRoot, PackageInterface)>,
    pub own: baml_base::SourceRoot,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for PackageResolutionContext<'_> {}

pub fn exported_type_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    namespace: &[Name],
    item: &Name,
) -> Option<&'db ExportedType> {
    let interface = package_interface(db, root);
    if let Some(row) = interface.lookup_type(namespace, item) {
        return Some(row);
    }
    match interface.lookup_reexport(namespace, item)? {
        ReExport::Type(of) => exported_type_row(db, of.root(), of.namespace(), of.name()),
        ReExport::Function(_) => None,
    }
}

pub fn exported_function_head(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    namespace: &[Name],
    item: &Name,
) -> Option<DeclName> {
    let interface = package_interface(db, root);
    if interface.lookup_function(namespace, item).is_some() {
        return Some(DeclName::in_root(root, namespace.to_vec(), item.clone()));
    }
    match interface.lookup_reexport(namespace, item)? {
        ReExport::Function(of) => exported_function_head(db, of.root(), of.namespace(), of.name()),
        ReExport::Type(_) => None,
    }
}

pub fn defining_head(db: &dyn baml_compiler2_hir::Db, head: DeclName) -> DeclName {
    let mut head = head;
    while is_served_from_interface(db, head.root())
        && let Some(reexport) =
            package_interface(db, head.root()).lookup_reexport(head.namespace(), head.name())
    {
        head = reexport.of().clone();
    }
    head
}

#[salsa::tracked(returns(ref))]
pub fn reexport_paths(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> IndexMap<DeclName, (Vec<Name>, Name)> {
    let mut paths = IndexMap::new();
    for (namespace, items) in &package_interface(db, root).reexports {
        for (name, reexport) in items {
            let of = defining_head(db, reexport.of().clone());
            paths
                .entry(of)
                .or_insert_with(|| (namespace.clone(), name.clone()));
        }
    }
    paths
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportError {
    Bind(baml_type::wire::BindError),
    SlotOutOfRange { slot: u32, name: Name },
    RowIdentity {
        kind: &'static str,
        key: String,
        claimed: String,
    },
    DuplicateRow { kind: &'static str, key: String },
    UnpairedBounds {
        kind: &'static str,
        key: String,
        params: usize,
        bound_lists: usize,
    },
    DanglingImplOrigin { interface: String, class: String },
    InterfaceSelfParam { interface: String, claimed: String },
    DuplicateImpl { identity: String },
    ImplHeaderPins { interface: String },
    UnexportedImplInterface { interface: String },
    UndeclaredImplMethod { interface: String, method: String },
    MissingImplMethod { interface: String, method: String },
    UnlistedNamespace { kind: &'static str, key: String },
    RowAndReExport { key: String },
    SelfReExport { key: String },
    DanglingReExport { key: String, of: String },
}

impl std::fmt::Display for ImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Bind(error) => write!(f, "{error}"),
            Self::SlotOutOfRange { slot, name } => write!(
                f,
                "the interface names `{name}` in dependency slot {slot}, which its dependency table \
                 does not have"
            ),
            Self::RowIdentity { kind, key, claimed } => {
                write!(
                    f,
                    "the {kind} row exported as `{key}` claims to be `{claimed}`"
                )
            }
            Self::DuplicateRow { kind, key } => {
                write!(f, "the interface exports two {kind} rows as `{key}`")
            }
            Self::UnpairedBounds {
                kind,
                key,
                params,
                bound_lists,
            } => write!(
                f,
                "the {kind} row `{key}` declares {params} generic parameter(s) but {bound_lists} bound list(s)"
            ),
            Self::DuplicateImpl { identity } => {
                write!(f, "the interface exports two impl rows for {identity}")
            }
            Self::ImplHeaderPins { interface } => write!(
                f,
                "an impl of `{interface}` pins associated types in its header; a header names the \
                 interface and its arguments only"
            ),
            Self::UnexportedImplInterface { interface } => write!(
                f,
                "an impl row implements `{interface}`, which its package does not export as an interface"
            ),
            Self::UndeclaredImplMethod { interface, method } => write!(
                f,
                "an impl of `{interface}` provides `{method}`, which the interface does not declare"
            ),
            Self::MissingImplMethod { interface, method } => write!(
                f,
                "an impl of `{interface}` does not provide `{method}`, which the interface requires"
            ),
            Self::UnlistedNamespace { kind, key } => write!(
                f,
                "the {kind} row `{key}` is exported under a namespace the interface does not list"
            ),
            Self::InterfaceSelfParam { interface, claimed } => write!(
                f,
                "the interface row exported as `{interface}` frames `Self` as `{claimed}`; `Self` is \
                 frame slot 0 in every lane"
            ),
            Self::DanglingImplOrigin { interface, class } => write!(
                f,
                "an impl of `{interface}` claims the body of `{class}`, which this package does not export as a class"
            ),
            Self::RowAndReExport { key } => {
                write!(
                    f,
                    "the interface exports `{key}` both as a row and as a re-export"
                )
            }
            Self::SelfReExport { key } => {
                write!(
                    f,
                    "the re-export `{key}` names a declaration of the package itself"
                )
            }
            Self::DanglingReExport { key, of } => write!(
                f,
                "the re-export `{key}` names `{of}`, which its package does not export as that kind"
            ),
        }
    }
}

pub fn import_interface(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    wire: &BcuMeta,
) -> Result<PackageInterface, ImportError> {
    let bound =
        baml_type::wire::bind(&Roots(db), root, &wire.dependencies).map_err(ImportError::Bind)?;
    let interface = wire.rows.try_map_heads(&mut |name: &WireName| {
        let Some(&declaring) = bound.get(name.slot().0 as usize) else {
            return Err(ImportError::SlotOutOfRange {
                slot: name.slot().0,
                name: name.name().clone(),
            });
        };
        let head = DeclName::in_root(declaring, name.namespace().clone(), name.name().clone());
        Ok(if declaring == root {
            head
        } else {
            defining_head(db, head)
        })
    })?;
    validate_row_identities(db, root, &interface)?;
    Ok(interface)
}

pub struct Roots<'db>(pub &'db dyn baml_compiler2_hir::Db);

impl baml_type::wire::PackageGraph for Roots<'_> {
    type Package = baml_base::SourceRoot;

    fn language(&self, language: baml_base::LangPackage) -> Option<Self::Package> {
        baml_compiler2_hir::package::lang_roots(self.0).get(language)
    }

    fn edge(&self, from: Self::Package, edge: &Name) -> Option<Self::Package> {
        let lang = baml_compiler2_hir::package::lang_roots(self.0);
        edge_table(self.0, from)
            .iter()
            .find_map(|(name, target)| (name == edge).then_some(*target))
            .filter(|target| lang.package_of(*target).is_none())
    }

    fn interface(&self, package: Self::Package) -> baml_type::wire::InterfaceCheck {
        baml_type::wire::InterfaceCheck::Digest(interface_digest(self.0, package))
    }
}

pub fn dependencies_of(db: &dyn baml_compiler2_hir::Db, table: &DependencyTable) -> Dependencies {
    table.locators(
        db,
        |root| interface_digest(db, root),
        |root| passed_on(db, root).clone(),
    )
}

#[salsa::tracked(returns(ref))]
pub fn passed_on(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Vec<baml_compiler2_hir::package::PassedOn> {
    match root.interface(db) {
        Some(bytes) if root.kind(db) != baml_base::SourceRootKind::Stdlib => {
            let wire = BcuMeta::decode_artifact(bytes).unwrap_or_else(|error| {
                unreachable!("a served root's interface is a valid artifact: {error}")
            });
            edges_of_table(db, root, &wire.dependencies)
        }
        Some(_) | None => edges_of_table(db, root, &export_interface_ref(db, root).dependencies),
    }
}

struct Edges<'db>(Roots<'db>);

impl baml_type::wire::PackageGraph for Edges<'_> {
    type Package = baml_base::SourceRoot;

    fn language(&self, language: baml_base::LangPackage) -> Option<Self::Package> {
        self.0.language(language)
    }

    fn edge(&self, from: Self::Package, edge: &Name) -> Option<Self::Package> {
        self.0.edge(from, edge)
    }

    fn interface(&self, _package: Self::Package) -> baml_type::wire::InterfaceCheck {
        baml_type::wire::InterfaceCheck::Unstored
    }
}

pub fn edges_of_table(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    table: &Dependencies,
) -> Vec<baml_compiler2_hir::package::PassedOn> {
    let bound = baml_type::wire::bind(&Edges(Roots(db)), root, table);
    debug_assert!(bound.is_ok(), "a table of this database's binds: {bound:?}");
    let Ok(bound) = &bound else {
        return Vec::new();
    };
    table
        .slots()
        .flat_map(|from| {
            table
                .edges_of(from)
                .iter()
                .map(move |edge| baml_compiler2_hir::package::PassedOn {
                    from: bound[from.0 as usize],
                    edge: edge.name.clone(),
                    to: bound[edge.to.0 as usize],
                })
        })
        .collect()
}

fn validate_row_identities(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    interface: &PackageInterface,
) -> Result<(), ImportError> {
    let viewpoint = Viewpoint::canonical(db);
    let spell = |head: &DeclName| head.spell(&viewpoint);
    let spell_target = |target: &ExternalCallTarget| match target {
        ExternalCallTarget::Free { function } => spell(function),
        ExternalCallTarget::Method { class, name } => format!("{}.{}", spell(class), name.as_str()),
        ExternalCallTarget::Interface { interface, method } => {
            format!("{}.{}", spell(interface), method.as_str())
        }
    };
    let check_callable = |kind: &'static str,
                          row: &ExportedFunction,
                          expected: &ExternalCallTarget|
     -> Result<(), ImportError> {
        if row.generic_params.len() != row.generic_param_bounds.len() {
            return Err(ImportError::UnpairedBounds {
                kind,
                key: spell_target(expected),
                params: row.generic_params.len(),
                bound_lists: row.generic_param_bounds.len(),
            });
        }
        if row.target != *expected {
            return Err(ImportError::RowIdentity {
                kind,
                key: spell_target(expected),
                claimed: spell_target(&row.target),
            });
        }
        Ok(())
    };
    let check_callables = |kind: &'static str,
                           rows: &mut dyn Iterator<Item = &ExportedFunction>,
                           expected: &dyn Fn(&Name) -> ExternalCallTarget|
     -> Result<(), ImportError> {
        let mut seen = FxHashSet::default();
        for row in rows {
            let expected = expected(&row.name);
            check_callable(kind, row, &expected)?;
            if !seen.insert(&row.name) {
                return Err(ImportError::DuplicateRow {
                    kind,
                    key: spell_target(&expected),
                });
            }
        }
        Ok(())
    };
    let unique_members = |kind: &'static str,
                          owner: &DeclName,
                          names: &mut dyn Iterator<Item = &Name>|
     -> Result<(), ImportError> {
        let mut seen = FxHashSet::default();
        for member in names {
            if !seen.insert(member) {
                return Err(ImportError::DuplicateRow {
                    kind,
                    key: format!("{}.{}", spell(owner), member.as_str()),
                });
            }
        }
        Ok(())
    };
    let listed = |kind: &'static str, namespace: &[Name], key: &DeclName| {
        if interface.namespaces.contains(namespace) {
            Ok(())
        } else {
            Err(ImportError::UnlistedNamespace {
                kind,
                key: spell(key),
            })
        }
    };
    for (namespace, types) in &interface.types {
        for (name, row) in types {
            let key = DeclName::in_root(root, namespace.clone(), name.clone());
            let (kind, claimed) = match row {
                ExportedType::Class { qtn, .. } => ("class", qtn),
                ExportedType::Enum { qtn, .. } => ("enum", qtn),
                ExportedType::TypeAlias { qtn, .. } => ("type alias", qtn),
                ExportedType::Interface { qtn, .. } => ("interface", qtn),
            };
            if *claimed != key {
                return Err(ImportError::RowIdentity {
                    kind,
                    key: spell(&key),
                    claimed: spell(claimed),
                });
            }
            listed(kind, namespace, &key)?;
            match row {
                ExportedType::Class { body, .. } => {
                    unique_members(
                        "class field",
                        &key,
                        &mut body.fields().iter().map(|(field, ..)| field),
                    )?;
                }
                ExportedType::Enum { variants, .. } => {
                    unique_members("enum variant", &key, &mut variants.iter())?;
                }
                ExportedType::Interface {
                    associated_types,
                    fields,
                    ..
                } => {
                    unique_members(
                        "associated type",
                        &key,
                        &mut associated_types.iter().map(|associated| &associated.name),
                    )?;
                    unique_members(
                        "interface field",
                        &key,
                        &mut fields.iter().map(|(field, ..)| field),
                    )?;
                }
                ExportedType::TypeAlias { .. } => {}
            }
            let (params, bound_lists) = match row {
                ExportedType::Class {
                    generic_params,
                    generic_param_bounds,
                    ..
                } => (generic_params.len(), generic_param_bounds.len()),
                ExportedType::Interface {
                    generic_params,
                    param_bounds,
                    ..
                } => (generic_params.len(), param_bounds.len()),
                ExportedType::TypeAlias {
                    generic_params,
                    generic_param_bounds,
                    ..
                } => (generic_params.len(), generic_param_bounds.len()),
                ExportedType::Enum { .. } => (0, 0),
            };
            if params != bound_lists {
                return Err(ImportError::UnpairedBounds {
                    kind,
                    key: spell(&key),
                    params,
                    bound_lists,
                });
            }
            if let ExportedType::Interface { self_param, .. } = row
                && *self_param != ParamTy::new(0, Name::new("Self"))
            {
                return Err(ImportError::InterfaceSelfParam {
                    interface: spell(&key),
                    claimed: format!("`{}` at slot {}", self_param.as_str(), self_param.index()),
                });
            }
            match row {
                ExportedType::Class { methods, .. } => {
                    check_callables("class method", &mut methods.iter(), &|name| {
                        ExternalCallTarget::Method {
                            class: key.clone(),
                            name: name.clone(),
                        }
                    })?;
                }
                ExportedType::Interface {
                    required_methods,
                    default_methods,
                    ..
                } => {
                    check_callables(
                        "interface method",
                        &mut required_methods.iter().chain(default_methods),
                        &|name| ExternalCallTarget::Interface {
                            interface: key.clone(),
                            method: name.clone(),
                        },
                    )?;
                }
                ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
            }
        }
    }
    for (namespace, reexports) in &interface.reexports {
        for (name, reexport) in reexports {
            let key = DeclName::in_root(root, namespace.clone(), name.clone());
            listed("re-export", namespace, &key)?;
            if interface.lookup_type(namespace, name).is_some()
                || interface.lookup_function(namespace, name).is_some()
            {
                return Err(ImportError::RowAndReExport { key: spell(&key) });
            }
            let of = reexport.of();
            if of.root() == root {
                return Err(ImportError::SelfReExport { key: spell(&key) });
            }
            let defined = match reexport {
                ReExport::Type(of) => {
                    exported_type_row(db, of.root(), of.namespace(), of.name()).is_some()
                }
                ReExport::Function(of) => {
                    exported_function_head(db, of.root(), of.namespace(), of.name()).is_some()
                }
            };
            if !defined {
                return Err(ImportError::DanglingReExport {
                    key: spell(&key),
                    of: spell(of),
                });
            }
        }
    }
    for (namespace, functions) in &interface.functions {
        for (name, row) in functions {
            let key = DeclName::in_root(root, namespace.clone(), name.clone());
            listed("function", namespace, &key)?;
            if row.name != *name {
                return Err(ImportError::RowIdentity {
                    kind: "function",
                    key: spell(&key),
                    claimed: spell(&DeclName::in_root(
                        root,
                        namespace.clone(),
                        row.name.clone(),
                    )),
                });
            }
            check_callable("function", row, &ExternalCallTarget::Free { function: key })?;
        }
    }
    let mut impl_identities = FxHashSet::default();
    for exported in &interface.impls {
        let slot_owner = &exported.interface.name;
        if exported.generic_params.len() != exported.param_bounds.len() {
            return Err(ImportError::UnpairedBounds {
                kind: "impl",
                key: spell(slot_owner),
                params: exported.generic_params.len(),
                bound_lists: exported.param_bounds.len(),
            });
        }
        check_callables("impl method", &mut exported.methods.iter(), &|name| {
            ExternalCallTarget::Interface {
                interface: slot_owner.clone(),
                method: name.clone(),
            }
        })?;
        if !exported.interface.associated_types.is_empty() {
            return Err(ImportError::ImplHeaderPins {
                interface: spell(slot_owner),
            });
        }
        let own = slot_owner.root() == root;
        let declaring = if own {
            interface.lookup_type(slot_owner.namespace(), slot_owner.name())
        } else {
            package_interface(db, slot_owner.root())
                .lookup_type(slot_owner.namespace(), slot_owner.name())
        };
        let declared = match declaring {
            Some(ExportedType::Interface {
                required_methods,
                default_methods,
                ..
            }) => Some((required_methods, default_methods)),
            Some(
                ExportedType::Class { .. }
                | ExportedType::Enum { .. }
                | ExportedType::TypeAlias { .. },
            ) => {
                return Err(ImportError::UnexportedImplInterface {
                    interface: spell(slot_owner),
                });
            }
            None if own => {
                return Err(ImportError::UnexportedImplInterface {
                    interface: spell(slot_owner),
                });
            }
            None => None,
        };
        if let Some((required_methods, default_methods)) = declared {
            if let Some(undeclared) = exported.methods.iter().find(|provided| {
                !required_methods
                    .iter()
                    .chain(default_methods)
                    .any(|declared| declared.name == provided.name)
            }) {
                return Err(ImportError::UndeclaredImplMethod {
                    interface: spell(slot_owner),
                    method: undeclared.name.to_string(),
                });
            }
            if let Some(missing) = required_methods.iter().find(|required| {
                !exported
                    .methods
                    .iter()
                    .any(|provided| provided.name == required.name)
            }) {
                return Err(ImportError::MissingImplMethod {
                    interface: spell(slot_owner),
                    method: missing.name.to_string(),
                });
            }
        }
        if let ExportedImplOrigin::InBodyClass { class_qtn } = &exported.origin
            && !(class_qtn.root() == root
                && matches!(
                    interface.lookup_type(class_qtn.namespace(), class_qtn.name()),
                    Some(ExportedType::Class { .. })
                ))
        {
            return Err(ImportError::DanglingImplOrigin {
                interface: spell(slot_owner),
                class: spell(class_qtn),
            });
        }
        let identity = crate::extern_loc::exported_impl_identity(exported);
        if !impl_identities.insert(identity.clone()) {
            return Err(ImportError::DuplicateImpl {
                identity: crate::extern_loc::spell_impl_identity(&identity, &viewpoint),
            });
        }
    }
    Ok(())
}

#[salsa::tracked(returns(ref))]
pub fn export_interface_ref(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> BcuMeta {
    export(db, root, package_interface(db, root), |dependency| {
        interface_digest(db, dependency)
    })
}

fn export(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    interface: &PackageInterface,
    digest: impl Fn(baml_base::SourceRoot) -> Digest,
) -> BcuMeta {
    let mut table = DependencyTable::new(root);
    for &(_, dependency) in edge_table(db, root) {
        if dependency.kind(db) != baml_base::SourceRootKind::Stdlib {
            table.slot(db, dependency);
        }
    }
    let rows = interface
        .try_map_heads::<_, std::convert::Infallible>(&mut |decl| {
            Ok(decl.map_key(|declaring| table.slot(db, *declaring)))
        })
        .unwrap_or_else(|never| match never {});
    let dependencies = table.locators(db, digest, |root| passed_on(db, root).clone());
    BcuMeta {
        claimed: root.claim(db).identity,
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies,
        rows,
    }
    .in_deterministic_form()
}

pub fn export_interface(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> BcuMeta {
    export_interface_ref(db, root).clone()
}

#[salsa::tracked(returns(clone))]
pub fn interface_digest(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> Digest {
    use sha2::Digest as _;
    if let Some(bytes) = root.interface(db) {
        if root.kind(db) == baml_base::SourceRootKind::Stdlib {
            return sha2::Sha256::digest(bytes).into();
        }
        return baml_artifact::payload_digest(baml_artifact::ArtifactKind::PackageInterface, bytes)
            .unwrap_or_else(|error| {
                unreachable!("a served root's interface is a valid artifact: {error}")
            });
    }
    export_interface_ref(db, root).payload_digest()
}

#[salsa::tracked(returns(clone))]
pub fn rust_interface_digest(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Digest {
    let mut interface = package_interface(db, root).clone();
    let tests = TestDeclarations::of(db, root);
    for (namespace, name) in tests.names {
        if let Some(functions) = interface.functions.get_mut(&namespace) {
            functions.shift_remove(&name);
        }
        if let Some(values) = interface.values.get_mut(&namespace) {
            values.shift_remove(&name);
        }
        let key = throw_set_key(&namespace, &name);
        interface.throw_sets.direct.remove(&key);
        interface.throw_sets.transitive.remove(&key);
    }
    interface.functions.retain(|_, names| !names.is_empty());
    interface.values.retain(|_, names| !names.is_empty());
    interface.types.sort_unstable_keys();
    interface.functions.sort_unstable_keys();
    interface.values.sort_unstable_keys();
    interface
        .namespaces
        .retain(|namespace| !tests.namespaces.contains(namespace));
    export(db, root, &interface, |dependency| {
        rust_interface_digest(db, dependency)
    })
    .payload_digest()
}

struct TestDeclarations {
    names: Vec<(Vec<Name>, Name)>,
    namespaces: BTreeSet<Vec<Name>>,
}

impl TestDeclarations {
    fn of(db: &dyn baml_compiler2_hir::Db, root: baml_base::SourceRoot) -> Self {
        use baml_compiler2_ast::{FunctionOrigin, LetOrigin};
        use baml_compiler2_hir::item_data::{function_data, let_data};
        let driver = root.test_driver(db);
        let mut names = Vec::new();
        let mut namespaces = BTreeSet::new();
        let mut others = BTreeSet::new();
        for &file in root.files(db) {
            let namespace = file_package::file_package(db, file).namespace_path;
            let symbols = baml_compiler2_hir::file_symbol_contributions(db, file);
            let mut has_others = !symbols.types.is_empty();
            for (name, contribution) in &symbols.values {
                let is_for_tests = match contribution.definition {
                    _ if driver == Some(file) => true,
                    Definition::Function(function) => {
                        function_data(db, function).metadata.origin
                            == FunctionOrigin::TestInitializer
                    }
                    Definition::Let(binding) => matches!(
                        let_data(db, binding).origin,
                        LetOrigin::TestFile | LetOrigin::TestList
                    ),
                    _ => false,
                };
                if is_for_tests {
                    names.push((namespace.clone(), name.clone()));
                } else {
                    has_others = true;
                }
            }
            if has_others {
                others.insert(namespace);
            } else {
                namespaces.insert(namespace);
            }
        }
        namespaces.retain(|namespace| !others.contains(namespace));
        Self { names, namespaces }
    }
}

pub fn export_callable_throws_fragment(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> CallableThrowsFragment<baml_type::PathName> {
    let root = baml_compiler2_hir::file_package::file_package(db, file).root;
    file_callable_throws_fragment(db, file)
        .map_heads(&mut |decl| baml_compiler2_hir::package::located_head(db, root, decl))
}

pub fn mounted_interface(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> Option<&'_ PackageInterface> {
    is_served_from_interface(db, package).then(|| package_interface(db, package))
}

pub fn mounted_type_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<&'db ExportedType> {
    mounted_interface(db, qtn.root())?.lookup_type(qtn.namespace(), qtn.name())
}

pub(crate) fn plain_bounds(
    params: &[ParamTy],
    bounds: &FxHashMap<ParamTy, Vec<baml_type::Interface>>,
) -> Vec<Vec<baml_type::Interface>> {
    params
        .iter()
        .map(|param| bounds.get(param).into_iter().flatten().cloned().collect())
        .collect()
}

fn external_target<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    frame: &[ParamTy],
) -> ExternalCallTarget {
    use baml_compiler2_hir::item_data::MethodOwner;

    let package = file_package::file_package(db, function.file(db));
    let name = baml_compiler2_hir::item_data::function_data(db, function)
        .name
        .clone();
    let free = || ExternalCallTarget::Free {
        function: DeclName::in_root(package.root, package.namespace_path.clone(), name.clone()),
    };
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(MethodOwner::Class(class)) => ExternalCallTarget::Method {
            class: DeclName::in_root(
                package.root,
                package.namespace_path.clone(),
                baml_compiler2_hir::item_data::class_data(db, class)
                    .name
                    .clone(),
            ),
            name,
        },
        Some(MethodOwner::Interface(interface)) => ExternalCallTarget::Interface {
            interface: crate::lower::interface_qualified_name(db, interface),
            method: name,
        },
        Some(MethodOwner::Impl(_)) => crate::lower::owner_impl_target(db, function, frame)
            .map(|target| ExternalCallTarget::Interface {
                interface: target.name,
                method: name.clone(),
            })
            .unwrap_or_else(free),
        None => free(),
    }
}

fn exported_field_attrs(
    attrs: &baml_compiler2_hir::item_tree::ClassFieldAttrs,
    docstring: Option<&str>,
) -> ExportedFieldAttrs {
    ExportedFieldAttrs {
        alias: attrs.schema.alias.clone(),
        description: attrs.schema.description.clone(),
        docstring: docstring.map(str::to_owned),
    }
}

pub fn reduce_ground_projections(db: &dyn baml_compiler2_hir::Db, ty: &Ty, fuel: u32) -> Ty {
    use baml_type::normalize::{ProjectionStep, TypeContext as _};
    let recurse = |t: &Ty| reduce_ground_projections(db, t, fuel);
    match ty {
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            let base_reduced = recurse(base);
            if fuel > 0 && !baml_type_runtime::contains_typevar(&base_reduced) {
                let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
                if let ProjectionStep::Reduced(reduced) =
                    facts.project(&base_reduced, interface, member, fuel)
                {
                    return reduce_ground_projections(db, &reduced, fuel - 1);
                }
            }
            Ty::AssociatedTypeProjection {
                base: Box::new(base_reduced),
                interface: Box::new(interface.map_tys(|t| recurse(t))),
                member: member.clone(),
            }
        }
        Ty::List(inner) => Ty::List(Box::new(recurse(inner))),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(recurse(key)),
            value: Box::new(recurse(value)),
        },
        Ty::Future(value, error) => Ty::Future(Box::new(recurse(value)), Box::new(recurse(error))),
        Ty::Union(members) => Ty::Union(members.iter().map(recurse).collect()),
        Ty::Tuple(elements) => Ty::Tuple(elements.iter().map(recurse).collect()),
        Ty::Class(name, args) => Ty::Class(name.clone(), args.iter().map(recurse).collect()),
        Ty::Interface(name, args, pins) => Ty::Interface(
            name.clone(),
            args.iter().map(recurse).collect(),
            pins.iter()
                .map(|(pin, t)| (pin.clone(), recurse(t)))
                .collect(),
        ),
        Ty::Function {
            params,
            ret,
            throws,
        } => Ty::Function {
            params: params
                .iter()
                .map(|param| FunctionParamTy {
                    name: param.name.clone(),
                    ty: recurse(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(recurse(ret)),
            throws: Box::new(recurse(throws)),
        },
        other => other.clone(),
    }
}

fn exported_function_param(name: Name, ty: Ty, has_default: bool) -> FunctionParamTy {
    FunctionParamTy {
        name: Some(name),
        ty,
        mode: if has_default {
            FunctionParamMode::Optional
        } else {
            FunctionParamMode::Required
        },
    }
}

fn exported_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    name: &Name,
    enclosing_param_count: usize,
) -> ExportedFunction {
    let sig = crate::lower::function_signature(db, func_loc);
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let params = sig
        .params
        .iter()
        .map(|param| {
            exported_function_param(
                param.name.clone(),
                crate::impls::reduce_ground_projections_plain(db, &param.ty, 8),
                param.has_default,
            )
        })
        .collect();
    let callable_throws =
        if baml_compiler2_hir::item_data::is_required_interface_method(db, func_loc) {
            sig.throws.clone()
        } else {
            crate::callable::callable_throws(db, func_loc).0
        };
    let builtin_kind = match body.as_ref() {
        baml_compiler2_hir::body::FunctionBody::Builtin(kind) => Some(*kind),
        _ => None,
    };
    let own_generic_params =
        sig.generic_params[enclosing_param_count.min(sig.generic_params.len())..].to_vec();
    let all_bounds = crate::lower::function_generic_bounds(db, func_loc);
    ExportedFunction {
        name: name.clone(),
        params,
        return_type: crate::impls::reduce_ground_projections_plain(db, &sig.ret, 8),
        callable_throws,
        generic_param_bounds: plain_bounds(&own_generic_params, &all_bounds),
        generic_params: own_generic_params,
        builtin_kind,
        target: external_target(db, func_loc, &sig.generic_params),
        linkability: if builtin_kind.is_some() {
            ExternalLinkability::ReservedBuiltin
        } else {
            ExternalLinkability::Linkable
        },
    }
}

fn lower_class_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _pkg_items: &PackageItems<'db>,
    class_loc: ClassLoc<'db>,
    name: &Name,
) -> ExportedType {
    let class_data = baml_compiler2_hir::item_data::class_data(db, class_loc);
    let class_frame = crate::lower::class_generic_frame(db, class_loc);

    let fields = class_data
        .fields
        .iter()
        .zip(crate::lower::resolve_class_fields(db, class_loc))
        .map(|(field, (name, field_ty, _))| {
            (
                name.clone(),
                field_ty.clone(),
                exported_field_attrs(&field.attrs, field.docstring.as_deref()),
            )
        })
        .collect();

    let mut methods = Vec::new();
    for &method_loc in &class_data.methods {
        let method_data = baml_compiler2_hir::item_data::function_data(db, method_loc);
        methods.push(exported_function(
            db,
            method_loc,
            &method_data.name,
            class_frame.len(),
        ));
    }

    let qtn = qualify_def(db, Definition::Class(class_loc), name);
    let body = match class_data.rust_type {
        Some(kind) => ExportedClassBody::RustType(kind),
        None => ExportedClassBody::Fields(fields),
    };
    ExportedType::Class {
        qtn,
        body,
        methods,
        generic_param_bounds: plain_bounds(
            &class_frame,
            &crate::lower::class_generic_bounds(db, class_loc),
        ),
        generic_params: class_frame,
        is_panic: crate::layout::class_is_panic(db, crate::extern_loc::ClassRef::Source(class_loc)),
    }
}

fn lower_enum_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: EnumLoc<'db>,
    name: &Name,
) -> ExportedType {
    let enum_data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
    let qtn = qualify_def(db, Definition::Enum(enum_loc), name);
    ExportedType::Enum {
        qtn,
        variants: enum_data.variants.iter().map(|v| v.name.clone()).collect(),
    }
}

fn lower_alias_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ta_loc: TypeAliasLoc<'db>,
    name: &Name,
) -> ExportedType {
    let _ = pkg_items;
    let generic_params = crate::lower::type_alias_generic_frame(db, ta_loc);
    let generic_param_bounds = plain_bounds(
        &generic_params,
        &crate::lower::type_alias_generic_bounds(db, ta_loc),
    );
    let resolved = crate::lower::type_alias_value(db, ta_loc);
    let qtn = qualify_def(db, Definition::TypeAlias(ta_loc), name);
    ExportedType::TypeAlias {
        qtn,
        generic_params,
        generic_param_bounds,
        resolved,
    }
}

fn lower_interface_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface_loc: InterfaceLoc<'db>,
    name: &Name,
) -> ExportedType {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface_loc);
    let qtn = qualify_def(db, Definition::Interface(interface_loc), name);
    let frame = crate::lower::interface_frame(db, interface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    debug_assert_eq!(self_param, ParamTy::new(0, Name::new("Self")));
    let generic_params = crate::lower::interface_declared_params(db, interface_loc);
    let bounds = crate::lower::interface_scope_bounds(db, interface_loc);
    let ctx = crate::lower::lower_ctx_for_file(db, interface_loc.file(db))
        .with_frame(frame.clone())
        .with_bounds(bounds.clone());

    let self_ty = baml_type::Ty::TypeVar(self_param.clone());
    let mut requires: Vec<baml_type::Interface> = Vec::new();
    for &required in &data.requires {
        let Some(root) = crate::lower::reject_holes(&ctx.lower_type_ref_at(
            &data.type_refs,
            required,
            crate::lower::TypePosition::ConstraintHead,
        ))
        .as_interface() else {
            continue;
        };
        if !requires.contains(&root) {
            requires.push(root.clone());
        }
        for inherited in crate::impls::direct_requires_closure_plain(
            db,
            &root,
            &self_ty,
            crate::impls::REQUIRES_CLOSURE_FUEL,
        ) {
            if !requires.contains(&inherited) {
                requires.push(inherited);
            }
        }
    }

    let associated_types = data
        .associated_types
        .iter()
        .map(|assoc| ExportedAssociatedType {
            name: assoc.name.clone(),
            bound: assoc.bound.and_then(|bound| {
                crate::lower::reject_holes(&ctx.lower_type_ref_at(
                    &data.type_refs,
                    bound,
                    crate::lower::TypePosition::ConstraintHead,
                ))
                .as_interface()
            }),
            default: crate::interfaces::interface_associated_type_default(
                db,
                interface_loc,
                assoc.name.clone(),
            )
            .map(|(ty, _)| ty),
        })
        .collect();

    let fields = crate::interfaces::resolve_interface_fields(db, interface_loc)
        .fields
        .iter()
        .zip(&data.fields)
        .map(|((field, ty), field_data)| {
            let exported = ExportedFieldAttrs {
                docstring: field_data.docstring.clone(),
                ..Default::default()
            };
            (field.clone(), ty.clone(), exported)
        })
        .collect();

    let mut required_methods = Vec::new();
    let mut default_methods = Vec::new();
    for &method in &data.methods {
        let method_data = baml_compiler2_hir::item_data::function_data(db, method);
        let exported = exported_function(db, method, &method_data.name, frame.len());
        if baml_compiler2_hir::item_data::is_required_interface_method(db, method) {
            required_methods.push(exported);
        } else {
            default_methods.push(exported);
        }
    }

    ExportedType::Interface {
        qtn,
        self_param,
        generic_params,
        param_bounds: plain_bounds(
            &crate::lower::interface_declared_params(db, interface_loc),
            &bounds,
        ),
        requires,
        associated_types,
        fields,
        required_methods,
        default_methods,
        in_class_only: data.in_class_only,
    }
}

fn lower_function_export<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func_loc: FunctionLoc<'db>,
    name: &Name,
) -> ExportedFunction {
    exported_function(db, func_loc, name, 0)
}

#[salsa::tracked(returns(ref))]
pub fn file_callable_throws_fragment(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> CallableThrowsFragment {
    let by_id = baml_compiler2_hir::item_data::file_functions(db, file)
        .iter()
        .filter(|&&func_loc| {
            !baml_compiler2_hir::item_data::is_required_interface_method(db, func_loc)
        })
        .map(|&func_loc| {
            (
                func_loc.id(db).as_u32(),
                crate::callable::callable_throws(db, func_loc).0,
            )
        })
        .collect();
    CallableThrowsFragment { by_id }
}

#[salsa::tracked(returns(ref))]
pub fn file_interface_fragment(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
) -> FileInterfaceFragment {
    let pkg_info = file_package::file_package(db, file);
    let ns_path = pkg_info.namespace_path.clone();
    let pkg_id = pkg_info.root;
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    let contributions = baml_compiler2_hir::file_symbol_contributions(db, file);

    let mut types: IndexMap<Name, ExportedType> = IndexMap::new();
    let mut claimed_types: FxHashSet<Name> = FxHashSet::default();
    for (name, contrib) in &contributions.types {
        if !claimed_types.insert(name.clone()) {
            continue;
        }
        let exported = match contrib.definition {
            Definition::Class(class_loc) => lower_class_export(db, pkg_items, class_loc, name),
            Definition::Enum(enum_loc) => lower_enum_export(db, enum_loc, name),
            Definition::TypeAlias(ta_loc) => lower_alias_export(db, pkg_items, ta_loc, name),
            Definition::Interface(interface_loc) => lower_interface_export(db, interface_loc, name),
            _ => continue,
        };
        types.insert(name.clone(), exported);
    }

    let mut functions: IndexMap<Name, ExportedFunction> = IndexMap::new();
    let mut values: IndexMap<Name, ExportedValue> = IndexMap::new();
    let mut claimed_values: FxHashSet<Name> = FxHashSet::default();
    for (name, contrib) in &contributions.values {
        if !claimed_values.insert(name.clone()) {
            continue;
        }
        match contrib.definition {
            Definition::Function(func_loc) => {
                functions.insert(name.clone(), lower_function_export(db, func_loc, name));
            }
            Definition::Let(let_loc) => {
                values.insert(
                    name.clone(),
                    ExportedValue {
                        name: name.clone(),
                        ty: crate::globals::global_value_type(db, let_loc).unwrap_or(Ty::Unknown),
                    },
                );
            }
            _ => {}
        }
    }

    FileInterfaceFragment {
        ns_path,
        types,
        functions,
        values,
    }
}

#[salsa::tracked(returns(ref))]
pub fn package_interface(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageInterface {
    let is_stdlib = pkg_id.kind(db) == baml_base::SourceRootKind::Stdlib;

    if is_stdlib
        && let Some(name) = pkg_id.self_name(db)
        && let Some(seeds) = db.seeded_stdlib_interface()
        && let Some(bytes) = seeds.by_package(db).get(name.as_str())
    {
        let wire = borsh::from_slice::<BcuMeta>(bytes).unwrap_or_else(|error| {
            panic!(
                "seeded interface for stdlib package `{}` does not decode: {error}",
                name.as_str()
            )
        });
        return import_interface(db, pkg_id, &wire).unwrap_or_else(|error| {
            panic!(
                "seeded interface for stdlib package `{}` is not a faithful export of its root: {error}",
                name.as_str()
            )
        });
    }

    if let Some(bytes) = pkg_id.interface(db) {
        let precompiled = is_precompiled_stdlib(db, pkg_id);
        let spelled = crate::render::Viewpoint::canonical(db).display_label(pkg_id);
        let wire = if precompiled {
            borsh::from_slice::<BcuMeta>(bytes).unwrap_or_else(|error| {
                panic!("compiler-built package `{spelled}` has an invalid interface: {error}")
            })
        } else {
            BcuMeta::decode_artifact(bytes).unwrap_or_else(|error| {
                panic!("mounted package `{spelled}` has an invalid interface artifact: {error}")
            })
        };
        let mut interface = import_interface(db, pkg_id, &wire).unwrap_or_else(|error| {
            panic!("package `{spelled}`'s interface does not resolve from its root: {error}")
        });
        if precompiled {
            mark_precompiled_callables_linkable(&mut interface);
        }
        return interface;
    }

    fold_package_interface(db, pkg_id)
}

fn mark_precompiled_callables_linkable(interface: &mut PackageInterface) {
    let mark = |function: &mut ExportedFunction| {
        if matches!(
            function.builtin_kind,
            Some(BuiltinKind::Vm | BuiltinKind::Io)
        ) {
            function.linkability = ExternalLinkability::Linkable;
        }
    };
    for function in interface
        .functions
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
    {
        mark(function);
    }
    for exported in interface
        .types
        .values_mut()
        .flat_map(|namespace| namespace.values_mut())
    {
        match exported {
            ExportedType::Class { methods, .. } => {
                for function in methods {
                    mark(function);
                }
            }
            ExportedType::Interface {
                required_methods,
                default_methods,
                ..
            } => {
                for function in required_methods.iter_mut().chain(default_methods) {
                    mark(function);
                }
            }
            ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
        }
    }
    for implementation in &mut interface.impls {
        for function in &mut implementation.methods {
            mark(function);
        }
    }
}

pub fn sorted_package_impl_locs(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<baml_compiler2_hir::loc::ImplLoc<'_>> {
    exported_impl_pairs(db, pkg_id)
        .into_iter()
        .map(|(block, _)| block)
        .collect()
}

fn exported_impls(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<ExportedImpl> {
    exported_impl_pairs(db, pkg_id)
        .into_iter()
        .map(|(_, row)| row)
        .collect()
}

fn exported_impl_pairs(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> Vec<(baml_compiler2_hir::loc::ImplLoc<'_>, ExportedImpl)> {
    let mut rows = Vec::new();
    for &block in crate::impls::package_impl_locs(db, pkg_id) {
        let Some(facts) = crate::impls::impl_facts(db, block).resolved() else {
            continue;
        };
        let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
        let generic_params: Vec<ParamTy> = facts
            .generic_params
            .iter()
            .map(|(param, _)| param.clone())
            .collect();
        let param_bounds = facts
            .generic_params
            .iter()
            .map(|(_, bounds)| {
                bounds
                    .iter()
                    .map(baml_type::interned::ClosedInterface::to_plain)
                    .collect()
            })
            .collect();
        let methods = facts
            .methods
            .iter()
            .map(|&method| {
                let name = baml_compiler2_hir::item_data::function_data(db, method)
                    .name
                    .clone();
                exported_function(db, method, &name, generic_params.len())
            })
            .collect();
        let origin = match (
            data.origin,
            baml_compiler2_hir::item_data::impl_enclosing_class(db, block),
        ) {
            (baml_compiler2_ast::ImplOrigin::InBody, Some(class)) => {
                ExportedImplOrigin::InBodyClass {
                    class_qtn: crate::lower::class_qualified_name(db, class),
                }
            }
            (baml_compiler2_ast::ImplOrigin::InBody, None)
            | (baml_compiler2_ast::ImplOrigin::OutOfBody, _) => ExportedImplOrigin::OutOfBody,
        };
        rows.push((
            block,
            ExportedImpl {
                interface: facts.interface.to_plain(),
                for_ty_pattern: facts.for_ty_pattern.to_plain(),
                generic_params,
                param_bounds,
                associated_types: facts
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.to_plain()))
                    .collect(),
                field_links: data
                    .field_links
                    .iter()
                    .map(|link| (link.interface_field.clone(), link.class_field.clone()))
                    .collect(),
                origin,
                methods,
            },
        ));
    }
    rows.sort_by_cached_key(|(_, row)| {
        let located = row
            .try_map_heads::<_, std::convert::Infallible>(&mut |decl| {
                Ok(baml_compiler2_hir::package::located_head(db, pkg_id, decl))
            })
            .unwrap_or_else(|never| match never {});
        borsh::to_vec(&located).expect("ExportedImpl serializes")
    });
    rows
}

fn fold_package_interface(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageInterface {
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);

    let mut types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType>> = IndexMap::new();
    let mut functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction>> = IndexMap::new();
    let mut values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue>> = IndexMap::new();

    for (ns_path, ns_items) in &pkg_items.namespaces {
        for (name, def) in &ns_items.types {
            let frag = file_interface_fragment(db, def.file(db));
            if let Some(exported) = frag.types.get(name) {
                types
                    .entry(ns_path.clone())
                    .or_default()
                    .insert(name.clone(), exported.clone());
            }
        }
        for (name, def) in &ns_items.values {
            match def {
                Definition::Function(func_loc) => {
                    let frag = file_interface_fragment(db, func_loc.file(db));
                    if let Some(exported) = frag.functions.get(name) {
                        functions
                            .entry(ns_path.clone())
                            .or_default()
                            .insert(name.clone(), exported.clone());
                    }
                }
                Definition::Let(let_loc) => {
                    let frag = file_interface_fragment(db, let_loc.file(db));
                    if let Some(exported) = frag.values.get(name) {
                        values
                            .entry(ns_path.clone())
                            .or_default()
                            .insert(name.clone(), exported.clone());
                    }
                }
                _ => {}
            }
        }
    }

    let throw_sets = function_throw_sets(db, pkg_id).clone();
    PackageInterface {
        types,
        functions,
        values,
        throw_sets,
        namespaces: pkg_items.namespaces.keys().cloned().collect(),
        impls: exported_impls(db, pkg_id),
        reexports: IndexMap::new(),
    }
}

pub fn flatten_ty_to_facts(ty: &Ty) -> BTreeSet<ThrowFact> {
    let mut out = BTreeSet::new();
    collect_leaf_types(ty, &mut out);
    out
}

fn collect_leaf_types(ty: &Ty, out: &mut BTreeSet<Ty>) {
    match ty {
        Ty::Union(members) => {
            for member in members {
                collect_leaf_types(member, out);
            }
        }
        Ty::Never => {}
        other => {
            out.insert(other.clone());
        }
    }
}

#[salsa::tracked(returns(ref))]
pub fn function_throw_sets(
    db: &dyn baml_compiler2_hir::Db,
    package_id: baml_base::SourceRoot,
) -> FunctionThrowSets {
    let pkg_items = baml_compiler2_hir::package::package_items(db, package_id);
    let mut sets = FunctionThrowSets::default();
    for (ns_path, ns_items) in &pkg_items.namespaces {
        for def in ns_items.values.values() {
            let Definition::Function(func_loc) = def else {
                continue;
            };
            if baml_compiler2_hir::item_data::is_required_interface_method(db, *func_loc) {
                continue;
            }
            let data = baml_compiler2_hir::item_data::function_data(db, *func_loc);
            let key = throw_set_key(ns_path, &data.name);
            let facts = runtime_throw_facts(db, *func_loc);
            sets.direct.insert(key.clone(), facts.clone());
            sets.transitive.insert(key, facts);
        }
    }
    sets
}

pub fn runtime_throw_facts(
    db: &dyn baml_compiler2_hir::Db,
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'_>,
) -> BTreeSet<ThrowFact> {
    crate::throw_facts::flatten_declared_ty_to_facts(
        &crate::callable::callable_throws(db, func_loc).0,
    )
    .into_iter()
    .filter(|fact| {
        !matches!(
            fact,
            Ty::TypeVar(param)
                if !param.is_scoped() && baml_type::is_synthetic_effect_param(param.name())
        )
    })
    .collect()
}

#[salsa::tracked(returns(ref))]
pub fn package_resolution_context(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> PackageResolutionContext<'_> {
    let own_items = baml_compiler2_hir::package::package_items(db, pkg_id).clone();
    let dep_interfaces: Vec<(Name, baml_base::SourceRoot, PackageInterface)> = pkg_id
        .dependencies(db)
        .iter()
        .map(|dependency| {
            let iface = package_interface(db, dependency.root).clone();
            (dependency.name.clone(), dependency.root, iface)
        })
        .collect();
    PackageResolutionContext {
        own_items,
        dep_interfaces,
        own: pkg_id,
    }
}

impl<'db> PackageResolutionContext<'db> {
    pub fn resolve_type(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        path: &[Name],
        ns_context: &[Name],
    ) -> Option<(ResolvedSource, Ty)> {
        match baml_compiler2_hir::package::path_head(db, self.own, ns_context, path) {
            PathHead::Package(package) | PathHead::Lang(package) => {
                let (item, namespace) = path[1..].split_last()?;
                if package == self.own {
                    let def = self.own_items.lookup_type(namespace, item)?;
                    return def_to_ty(db, def).map(|ty| (ResolvedSource::Item, ty));
                }
                let dependency = self
                    .dep_interfaces
                    .iter()
                    .any(|(_, dependency, _)| *dependency == package);
                let exported = dependency
                    .then(|| exported_type_row(db, package, namespace, item))
                    .flatten()?;
                let ty = match exported {
                    ExportedType::Class {
                        qtn,
                        generic_params,
                        ..
                    } => crate::lower::reject_holes(&crate::lower::class_lowering_ty(
                        baml_compiler2_hir::package::lang_roots(db),
                        qtn.clone(),
                        generic_params
                            .iter()
                            .cloned()
                            .map(baml_type::LoweringTy::TypeVar)
                            .collect(),
                    )),
                    _ => exported.to_ty(),
                };
                Some((ResolvedSource::Builtin, ty))
            }
            PathHead::Plain => {
                let [item] = path else {
                    return None;
                };
                let def = self.own_items.lookup_type(ns_context, item)?;
                def_to_ty(db, def).map(|ty| (ResolvedSource::Item, ty))
            }
        }
    }

    pub fn resolve_value(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        path: &[Name],
        ns_context: &[Name],
    ) -> Option<ResolvedValue<'db>> {
        match baml_compiler2_hir::package::path_head(db, self.own, ns_context, path) {
            PathHead::Package(package) | PathHead::Lang(package) => {
                let (item, namespace) = path[1..].split_last()?;
                if package == self.own {
                    return self
                        .own_items
                        .lookup_value(namespace, item)
                        .map(ResolvedValue::Source);
                }
                if !self
                    .dep_interfaces
                    .iter()
                    .any(|(_, dependency, _)| *dependency == package)
                {
                    return None;
                }
                if is_served_from_interface(db, package) {
                    return extern_function_named(db, package, namespace, item)
                        .map(ResolvedValue::External)
                        .or_else(|| {
                            mounted_let_named(db, package, namespace, item)
                                .map(ResolvedValue::ExternalLet)
                        });
                }
                baml_compiler2_hir::package::package_items(db, package)
                    .lookup_value(namespace, item)
                    .map(ResolvedValue::Source)
            }
            PathHead::Plain => {
                let [item] = path else {
                    return None;
                };
                self.own_items
                    .lookup_value(ns_context, item)
                    .map(ResolvedValue::Source)
            }
        }
    }
}

fn def_to_ty<'db>(db: &'db dyn baml_compiler2_hir::Db, def: Definition<'db>) -> Option<Ty> {
    use baml_compiler2_hir::item_data::{enum_data, interface_data, type_alias_data};
    let qtn = |name: &Name| qualify_def(db, def, name);
    match def {
        Definition::Class(loc) => Some(crate::lower::class_self_ty(db, loc)),
        Definition::Interface(loc) => Some(Ty::Interface(
            qtn(&interface_data(db, loc).name),
            Box::new([]),
            Box::new([]),
        )),
        Definition::Enum(loc) => Some(Ty::Enum(qtn(&enum_data(db, loc).name))),
        Definition::TypeAlias(loc) => Some(Ty::TypeAlias(qtn(&type_alias_data(db, loc).name))),
        Definition::Function(_) | Definition::Let(_) => None,
    }
}
