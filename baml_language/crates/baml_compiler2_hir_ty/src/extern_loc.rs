use std::borrow::Cow;

use baml_base::{Name, SourceRoot};
use baml_compiler2_hir::{
    contributions::Definition,
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, ImplLoc, InterfaceLoc, TypeAliasLoc},
};
use baml_type::{
    DeclName, ParamTy,
    interned::{ClosedInterface, ClosedTy},
};
use rustc_hash::FxHashMap;

use crate::{
    callable::{ExternalCallTarget, FunctionSignatureTy},
    impls::ImplHeader,
    package_interface::{
        ExportedAssociatedType, ExportedClassBody, ExportedFieldAttrs, ExportedFunction,
        ExportedImpl, ExportedType, package_interface,
    },
    render::{Spell, Viewpoint},
};

pub type FunctionRef<'db> = DeclRef<FunctionLoc<'db>, ExternFunctionLoc<'db>>;
pub type ClassRef<'db> = DeclRef<ClassLoc<'db>, ExternClassLoc<'db>>;
pub type EnumRef<'db> = DeclRef<EnumLoc<'db>, ExternEnumLoc<'db>>;
pub type InterfaceRef<'db> = DeclRef<InterfaceLoc<'db>, ExternInterfaceLoc<'db>>;
pub type AliasRef<'db> = DeclRef<TypeAliasLoc<'db>, ExternTypeAliasLoc<'db>>;
pub type GlobalRef<'db> = DeclRef<baml_compiler2_hir::loc::LetLoc<'db>, ExternLetLoc<'db>>;
pub type ImplRef<'db> = DeclRef<ImplLoc<'db>, ExternImplLoc<'db>>;

pub type DefinitionRef<'db> = DeclRef<Definition<'db>, ExternDefinition<'db>>;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum ExternDefinition<'db> {
    Class(ExternClassLoc<'db>),
    Enum(ExternEnumLoc<'db>),
    Interface(ExternInterfaceLoc<'db>),
    TypeAlias(ExternTypeAliasLoc<'db>),
    Function(ExternFunctionLoc<'db>),
}

impl std::fmt::Debug for ExternDefinition<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Class(_) => f.write_str("ExternDefinition::Class(..)"),
            Self::Enum(_) => f.write_str("ExternDefinition::Enum(..)"),
            Self::Interface(_) => f.write_str("ExternDefinition::Interface(..)"),
            Self::TypeAlias(_) => f.write_str("ExternDefinition::TypeAlias(..)"),
            Self::Function(_) => f.write_str("ExternDefinition::Function(..)"),
        }
    }
}

impl<'db> ExternDefinition<'db> {
    pub fn name(self, db: &'db dyn baml_compiler2_hir::Db) -> Name {
        match self {
            Self::Class(loc) => loc.head(db).name().clone(),
            Self::Enum(loc) => loc.head(db).name().clone(),
            Self::Interface(loc) => loc.head(db).name().clone(),
            Self::TypeAlias(loc) => loc.head(db).name().clone(),
            Self::Function(loc) => extern_function_row(db, loc).name.clone(),
        }
    }

    pub fn declared_at(self, db: &'db dyn baml_compiler2_hir::Db) -> DeclName {
        match self {
            Self::Class(loc) => loc.head(db).clone(),
            Self::Enum(loc) => loc.head(db).clone(),
            Self::Interface(loc) => loc.head(db).clone(),
            Self::TypeAlias(loc) => loc.head(db).clone(),
            Self::Function(loc) => match &extern_function_row(db, loc).target {
                ExternalCallTarget::Free { function } => function.clone(),
                ExternalCallTarget::Method { class, .. } => class.clone(),
                ExternalCallTarget::Interface { interface, .. } => interface.clone(),
            },
        }
    }
}

pub fn extern_definition_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternDefinition<'db>> {
    if !served(db, root) {
        return None;
    }
    let head = crate::package_interface::defining_head(
        db,
        DeclName::in_root(root, namespace.to_vec(), name.clone()),
    );
    extern_class_loc(db, &head)
        .map(ExternDefinition::Class)
        .or_else(|| extern_enum_loc(db, &head).map(ExternDefinition::Enum))
        .or_else(|| extern_interface_loc(db, &head).map(ExternDefinition::Interface))
        .or_else(|| extern_alias_loc(db, &head).map(ExternDefinition::TypeAlias))
        .or_else(|| {
            extern_function_named(db, root, namespace, name).map(ExternDefinition::Function)
        })
}

#[salsa::interned]
pub struct ExternClassLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

#[salsa::interned]
pub struct ExternEnumLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

#[salsa::interned]
pub struct ExternInterfaceLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

#[salsa::interned]
pub struct ExternTypeAliasLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

#[salsa::interned]
pub struct ExternLetLoc<'db> {
    #[returns(ref)]
    pub head: DeclName,
}

impl std::fmt::Debug for ExternLetLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternLetLoc(..)")
    }
}

pub fn mounted_let_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternLetLoc<'db>> {
    if !served(db, root) {
        return None;
    }
    package_interface(db, root).lookup_value(namespace, name)?;
    Some(ExternLetLoc::new(
        db,
        DeclName::in_root(root, namespace.to_vec(), name.clone()),
    ))
}

pub fn extern_let_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: ExternLetLoc<'db>,
) -> &'db crate::package_interface::ExportedValue {
    let head = binding.head(db);
    package_interface(db, head.root())
        .lookup_value(head.namespace(), head.name())
        .unwrap_or_else(|| {
            panic!(
                "internal error: no exported value row for `{}`; an `ExternLetLoc` is minted \
                 only from a row in the current revision's package interface",
                head.name()
            )
        })
}

impl std::fmt::Debug for ExternClassLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternClassLoc(..)")
    }
}

impl std::fmt::Debug for ExternEnumLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternEnumLoc(..)")
    }
}

impl std::fmt::Debug for ExternInterfaceLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternInterfaceLoc(..)")
    }
}

impl std::fmt::Debug for ExternTypeAliasLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternTypeAliasLoc(..)")
    }
}

#[derive(Clone, Copy)]
pub struct ClassRow<'db> {
    pub body: ClassRowBody<'db>,
    pub methods: &'db [ExportedFunction],
    pub generic_params: &'db [ParamTy],
    pub generic_param_bounds: &'db [Vec<baml_type::Interface>],
    pub is_panic: bool,
}

#[derive(Clone, Copy)]
pub enum ClassRowBody<'db> {
    Fields(&'db [(Name, baml_type::Ty, ExportedFieldAttrs)]),
    RustType(baml_base::RustPayloadKind),
}

impl<'db> ClassRowBody<'db> {
    pub fn fields(self) -> &'db [(Name, baml_type::Ty, ExportedFieldAttrs)] {
        match self {
            Self::Fields(fields) => fields,
            Self::RustType(_) => &[],
        }
    }
}

#[derive(Clone, Copy)]
pub struct EnumRow<'db> {
    pub variants: &'db [Name],
}

#[derive(Clone, Copy)]
pub struct InterfaceRow<'db> {
    pub self_param: &'db ParamTy,
    pub generic_params: &'db [ParamTy],
    pub param_bounds: &'db [Vec<baml_type::Interface>],
    pub requires: &'db [baml_type::Interface],
    pub associated_types: &'db [ExportedAssociatedType],
    pub fields: &'db [(Name, baml_type::Ty, ExportedFieldAttrs)],
    pub required_methods: &'db [ExportedFunction],
    pub default_methods: &'db [ExportedFunction],
    pub in_class_only: bool,
}

fn no_type_row(db: &dyn baml_compiler2_hir::Db, kind: &str, head: &DeclName) -> ! {
    panic!(
        "internal error: no exported {kind} row for `{}`; an extern type loc is minted only from \
         a row in the current revision's package interface",
        head.spell(&Viewpoint::canonical(db))
    )
}

pub fn extern_class_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ExternClassLoc<'db>,
) -> ClassRow<'db> {
    let head = class.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::Class {
            qtn: _,
            body,
            methods,
            generic_params,
            generic_param_bounds,
            is_panic,
        }) => ClassRow {
            body: match body {
                ExportedClassBody::Fields(fields) => ClassRowBody::Fields(fields),
                ExportedClassBody::RustType(kind) => ClassRowBody::RustType(*kind),
            },
            methods,
            generic_params,
            generic_param_bounds,
            is_panic: *is_panic,
        },
        Some(
            ExportedType::Enum { .. }
            | ExportedType::Interface { .. }
            | ExportedType::TypeAlias { .. },
        )
        | None => no_type_row(db, "class", head),
    }
}

pub fn extern_enum_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enum_loc: ExternEnumLoc<'db>,
) -> EnumRow<'db> {
    let head = enum_loc.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::Enum { qtn: _, variants }) => EnumRow { variants },
        Some(
            ExportedType::Class { .. }
            | ExportedType::Interface { .. }
            | ExportedType::TypeAlias { .. },
        )
        | None => no_type_row(db, "enum", head),
    }
}

pub fn extern_interface_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: ExternInterfaceLoc<'db>,
) -> InterfaceRow<'db> {
    let head = interface.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::Interface {
            qtn: _,
            self_param,
            generic_params,
            param_bounds,
            requires,
            associated_types,
            fields,
            required_methods,
            default_methods,
            in_class_only,
        }) => InterfaceRow {
            self_param,
            generic_params,
            param_bounds,
            requires,
            associated_types,
            fields,
            required_methods,
            default_methods,
            in_class_only: *in_class_only,
        },
        Some(
            ExportedType::Class { .. } | ExportedType::Enum { .. } | ExportedType::TypeAlias { .. },
        )
        | None => no_type_row(db, "interface", head),
    }
}

pub fn extern_alias_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: ExternTypeAliasLoc<'db>,
) -> &'db baml_type::Ty {
    let head = alias.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::TypeAlias { resolved, .. }) => resolved,
        Some(
            ExportedType::Class { .. } | ExportedType::Enum { .. } | ExportedType::Interface { .. },
        )
        | None => no_type_row(db, "type alias", head),
    }
}

pub fn extern_alias_generic_params<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    alias: ExternTypeAliasLoc<'db>,
) -> &'db [ParamTy] {
    let head = alias.head(db);
    match type_row_at(db, head) {
        Some(ExportedType::TypeAlias { generic_params, .. }) => generic_params,
        Some(
            ExportedType::Class { .. } | ExportedType::Enum { .. } | ExportedType::Interface { .. },
        )
        | None => no_type_row(db, "type alias", head),
    }
}

pub(crate) fn extern_class_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternClassLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::Class { .. })
        .then(|| ExternClassLoc::new(db, head.clone()))
}

pub(crate) fn extern_enum_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternEnumLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::Enum { .. })
        .then(|| ExternEnumLoc::new(db, head.clone()))
}

pub(crate) fn extern_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternInterfaceLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::Interface { .. })
        .then(|| ExternInterfaceLoc::new(db, head.clone()))
}

pub(crate) fn extern_alias_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternTypeAliasLoc<'db>> {
    matches!(type_row_at(db, head)?, ExportedType::TypeAlias { .. })
        .then(|| ExternTypeAliasLoc::new(db, head.clone()))
}

pub fn mounted_class_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternClassLoc<'db>> {
    served(db, head.root()).then(|| extern_class_loc(db, head))?
}

pub fn mounted_enum_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternEnumLoc<'db>> {
    served(db, head.root()).then(|| extern_enum_loc(db, head))?
}

pub fn mounted_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternInterfaceLoc<'db>> {
    served(db, head.root()).then(|| extern_interface_loc(db, head))?
}

pub fn mounted_alias_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Option<ExternTypeAliasLoc<'db>> {
    served(db, head.root()).then(|| extern_alias_loc(db, head))?
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, salsa::SalsaValue)]
pub struct ImplIdentity {
    pub interface: DeclName,
    pub interface_args: Vec<ClosedTy>,
    pub for_ty_pattern: ClosedTy,
    pub bounds: Vec<Vec<ClosedInterface>>,
}

impl ImplIdentity {
    pub fn frame(&self) -> Vec<ParamTy> {
        if cfg!(debug_assertions) {
            let arity = self.bounds.len();
            let check = |ty: &baml_type::Ty| {
                baml_type::unify::rewrite_ty(ty, &mut |ty| {
                    if let baml_type::Ty::TypeVar(param) = ty {
                        debug_assert!(
                            (param.index() as usize) < arity,
                            "impl frame parameter {param} has index {} outside 0..{arity}",
                            param.index()
                        );
                    }
                    None
                });
            };
            check(&self.for_ty_pattern.to_plain());
            for ty in &self.interface_args {
                check(&ty.to_plain());
            }
            for bound in self.bounds.iter().flatten() {
                check(&bound.to_plain().to_ty());
            }
        }
        (0..self.bounds.len())
            .map(|index| canonical_param(u32::try_from(index).expect("impl frames fit u32")))
            .collect()
    }
}

pub fn exported_impl_identity(row: &ExportedImpl) -> ImplIdentity {
    impl_identity(&crate::impls::exported_impl_facts(row))
}

pub fn impl_identity(
    ImplHeader {
        interface,
        for_ty_pattern,
        generic_params,
        ..
    }: &ImplHeader,
) -> ImplIdentity {
    debug_assert!(
        interface.associated_types.is_empty(),
        "an impl header carries no associated-type pins (E0001), so the identity drops none"
    );
    ImplIdentity {
        interface: interface.name.clone(),
        interface_args: interface
            .generics
            .iter()
            .map(|arg| {
                let arg = ClosedTy::try_from(arg).unwrap_or_else(|_| {
                    unreachable!("ClosedInterface invariant: every carried type is closed")
                });
                canonical_closed_ty(&arg)
            })
            .collect(),
        for_ty_pattern: canonical_closed_ty(for_ty_pattern),
        bounds: generic_params
            .iter()
            .map(|(_, bounds)| {
                let mut bounds: Vec<ClosedInterface> =
                    bounds.iter().map(canonical_closed_interface).collect();
                bounds.sort();
                bounds
            })
            .collect(),
    }
}

fn canonical_param(index: u32) -> ParamTy {
    ParamTy::new(index, Name::new(format!("#{index}")))
}

fn canonical_plain(ty: &baml_type::Ty) -> baml_type::Ty {
    baml_type::unify::rewrite_ty(ty, &mut |ty| match ty {
        baml_type::Ty::TypeVar(param) => {
            Some(baml_type::Ty::TypeVar(canonical_param(param.index())))
        }
        _ => None,
    })
}

fn canonical_closed_ty(ty: &ClosedTy) -> ClosedTy {
    ClosedTy::from_plain(&canonical_plain(&ty.to_plain()))
}

fn canonical_closed_interface(interface: &ClosedInterface) -> ClosedInterface {
    ClosedInterface::from_constraint(&interface.to_plain().map_tys(canonical_plain))
}

#[salsa::interned]
pub struct ExternImplLoc<'db> {
    #[returns(clone)]
    pub package: SourceRoot,
    #[returns(ref)]
    pub identity: ImplIdentity,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ExternRowAddr {
    Declared(ExternalCallTarget),
    ImplProvided {
        package: SourceRoot,
        identity: ImplIdentity,
        method: Name,
    },
}

#[salsa::interned]
pub struct ExternFunctionLoc<'db> {
    #[returns(ref)]
    pub addr: ExternRowAddr,
}

impl<'db> ExternFunctionLoc<'db> {
    pub fn package(self, db: &'db dyn baml_compiler2_hir::Db) -> SourceRoot {
        match self.addr(db) {
            ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => function.root(),
            ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => class.root(),
            ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
                interface.root()
            }
            ExternRowAddr::ImplProvided { package, .. } => *package,
        }
    }

    pub fn slot(self, db: &'db dyn baml_compiler2_hir::Db) -> ExternalCallTarget {
        match self.addr(db) {
            ExternRowAddr::Declared(target) => target.clone(),
            ExternRowAddr::ImplProvided {
                identity, method, ..
            } => ExternalCallTarget::Interface {
                interface: identity.interface.clone(),
                method: method.clone(),
            },
        }
    }

    pub fn impl_block(self, db: &'db dyn baml_compiler2_hir::Db) -> Option<ExternImplLoc<'db>> {
        match self.addr(db) {
            ExternRowAddr::Declared(_) => None,
            ExternRowAddr::ImplProvided {
                package, identity, ..
            } => Some(
                extern_impl_block(db, *package, identity.clone()).unwrap_or_else(|| {
                    panic!(
                        "internal error: no exported impl row for {}; an impl-provided \
                         `ExternFunctionLoc` is minted only from a block in the current \
                         revision's package interface",
                        spell_impl(db, *package, identity)
                    )
                }),
            ),
        }
    }
}

impl std::fmt::Debug for ExternImplLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternImplLoc(..)")
    }
}

impl std::fmt::Debug for ExternFunctionLoc<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ExternFunctionLoc(..)")
    }
}

fn type_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<&'db ExportedType> {
    package_interface(db, qtn.root()).lookup_type(qtn.namespace(), qtn.name())
}

fn extern_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    addr: &ExternRowAddr,
) -> Option<&'db ExportedFunction> {
    match addr {
        ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => {
            package_interface(db, function.root())
                .lookup_function(function.namespace(), function.name())
        }
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, name }) => {
            let ExportedType::Class { methods, .. } = type_row_at(db, class)? else {
                return None;
            };
            methods.iter().find(|method| method.name == *name)
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, method }) => {
            let ExportedType::Interface {
                required_methods,
                default_methods,
                ..
            } = type_row_at(db, interface)?
            else {
                return None;
            };
            required_methods
                .iter()
                .chain(default_methods)
                .find(|row| row.name == *method)
        }
        ExternRowAddr::ImplProvided {
            package,
            identity,
            method,
        } => impl_row_at(db, *package, identity)?
            .methods
            .iter()
            .find(|row| row.name == *method),
    }
}

pub fn extern_function_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> &'db ExportedFunction {
    let addr = function.addr(db);
    extern_row_at(db, addr).unwrap_or_else(|| {
        panic!(
            "internal error: no exported function row for {}; an `ExternFunctionLoc` is minted \
             only from a row in the current revision's package interface",
            spell_addr(db, addr)
        )
    })
}

fn spell_addr(db: &dyn baml_compiler2_hir::Db, addr: &ExternRowAddr) -> String {
    let viewpoint = Viewpoint::canonical(db);
    match addr {
        ExternRowAddr::Declared(ExternalCallTarget::Free { function }) => {
            format!("function `{}`", function.spell(&viewpoint))
        }
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, name }) => {
            format!("method `{}.{name}`", class.spell(&viewpoint))
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, method }) => {
            format!(
                "interface method `{}.{method}`",
                interface.spell(&viewpoint)
            )
        }
        ExternRowAddr::ImplProvided {
            package,
            identity,
            method,
        } => format!(
            "method `{method}` of {}",
            spell_impl(db, *package, identity)
        ),
    }
}

fn spell_impl(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> String {
    let viewpoint = Viewpoint::canonical(db);
    format!(
        "{} in package `{}`",
        spell_impl_identity(identity, &viewpoint),
        viewpoint.display_package(package),
    )
}

pub(crate) fn spell_impl_identity(identity: &ImplIdentity, viewpoint: &Viewpoint) -> String {
    format!(
        "`implement {} for {}`",
        identity.interface.spell(viewpoint),
        identity.for_ty_pattern.to_plain().spell(viewpoint),
    )
}

#[salsa::tracked(returns(ref))]
fn package_impl_index(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
) -> FxHashMap<ImplIdentity, u32> {
    let mut index = FxHashMap::default();
    for (row, exported) in package_interface(db, package).impls.iter().enumerate() {
        let row = u32::try_from(row).expect("impl row count fits in u32");
        let identity = exported_impl_identity(exported);
        if let Some(earlier) = index.insert(identity.clone(), row) {
            let viewpoint = Viewpoint::canonical(db);
            unreachable!(
                "package `{}` was mounted with two impl rows of one identity ({}; rows {earlier} \
                 and {row}), which `import_interface` refuses",
                viewpoint.display_package(package),
                spell_impl_identity(&identity, &viewpoint),
            );
        }
    }
    index
}

fn impl_row_at<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: &ImplIdentity,
) -> Option<&'db ExportedImpl> {
    let row = *package_impl_index(db, package).get(identity)?;
    Some(&package_interface(db, package).impls[usize::try_from(row).expect("u32 fits in usize")])
}

pub fn extern_impl_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
) -> &'db ExportedImpl {
    let package = block.package(db);
    let identity = block.identity(db);
    impl_row_at(db, package, identity).unwrap_or_else(|| {
        panic!(
            "internal error: no exported impl row for {}; an `ExternImplLoc` is minted only from \
             a row in the current revision's package interface",
            spell_impl(db, package, identity)
        )
    })
}

#[salsa::tracked(returns(ref))]
pub fn extern_impl_facts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
) -> ImplHeader {
    crate::impls::exported_impl_facts(extern_impl_row(db, block))
}

#[salsa::tracked(returns(ref))]
pub fn extern_signature_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> FunctionSignatureTy {
    let row = extern_function_row(db, function);
    FunctionSignatureTy {
        params: row.params.clone(),
        return_type: row.return_type.clone(),
        generic_params: row.generic_params.clone(),
        builtin_kind: row.builtin_kind,
    }
}

pub fn extern_owner_generics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: ExternFunctionLoc<'db>,
) -> (Cow<'db, [ParamTy]>, Cow<'db, [Vec<baml_type::Interface>]>) {
    match function.addr(db) {
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => {
            match type_row_at(db, class) {
                Some(ExportedType::Class {
                    generic_params,
                    generic_param_bounds,
                    ..
                }) => (
                    Cow::Borrowed(generic_params.as_slice()),
                    Cow::Borrowed(generic_param_bounds.as_slice()),
                ),
                Some(
                    ExportedType::Enum { .. }
                    | ExportedType::Interface { .. }
                    | ExportedType::TypeAlias { .. },
                )
                | None => panic!(
                    "internal error: the class row of {} is gone from the interface that minted \
                     the method row",
                    spell_addr(db, function.addr(db))
                ),
            }
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
            match type_row_at(db, interface) {
                Some(ExportedType::Interface {
                    self_param,
                    generic_params,
                    param_bounds,
                    ..
                }) => {
                    let args: Box<[baml_type::Ty]> = generic_params
                        .iter()
                        .map(|param| baml_type::Ty::TypeVar(param.clone()))
                        .collect();
                    let mut params = Vec::with_capacity(1 + generic_params.len());
                    params.push(self_param.clone());
                    params.extend(generic_params.iter().cloned());
                    let mut bounds = Vec::with_capacity(params.len());
                    bounds.push(vec![baml_type::Interface::new(
                        interface.clone(),
                        args,
                        Box::new([]),
                    )]);
                    bounds.extend(param_bounds.iter().cloned());
                    (Cow::Owned(params), Cow::Owned(bounds))
                }
                Some(
                    ExportedType::Class { .. }
                    | ExportedType::Enum { .. }
                    | ExportedType::TypeAlias { .. },
                )
                | None => panic!(
                    "internal error: the interface row of {} is gone from the interface that \
                     minted the method row",
                    spell_addr(db, function.addr(db))
                ),
            }
        }
        ExternRowAddr::ImplProvided { identity, .. } => (
            Cow::Owned(identity.frame()),
            Cow::Owned(
                identity
                    .bounds
                    .iter()
                    .map(|bounds| bounds.iter().map(ClosedInterface::to_plain).collect())
                    .collect(),
            ),
        ),
        ExternRowAddr::Declared(ExternalCallTarget::Free { .. }) => {
            (Cow::Borrowed(&[]), Cow::Borrowed(&[]))
        }
    }
}

fn mint_declared(
    db: &dyn baml_compiler2_hir::Db,
    target: ExternalCallTarget,
) -> Option<ExternFunctionLoc<'_>> {
    let addr = ExternRowAddr::Declared(target);
    extern_row_at(db, &addr)?;
    Some(ExternFunctionLoc::new(db, addr))
}

fn served(db: &dyn baml_compiler2_hir::Db, root: SourceRoot) -> bool {
    baml_compiler2_hir::package::is_served_from_interface(db, root)
}

pub fn mounted_function_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    served(db, root).then(|| extern_function_named(db, root, namespace, name))?
}

pub fn mounted_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    served(db, class.root()).then(|| extern_class_method(db, class, name))?
}

pub fn mounted_interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    served(db, interface.root()).then(|| extern_interface_method(db, interface, name))?
}

pub fn extern_function_named<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
    namespace: &[Name],
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let function = crate::package_interface::exported_function_head(db, root, namespace, name)?;
    mint_declared(db, ExternalCallTarget::Free { function })
}

pub fn extern_class_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: &DeclName,
    name: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint_declared(
        db,
        ExternalCallTarget::Method {
            class: class.clone(),
            name: name.clone(),
        },
    )
}

pub fn extern_interface_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    mint_declared(
        db,
        ExternalCallTarget::Interface {
            interface: interface.clone(),
            method: method.clone(),
        },
    )
}

pub fn extern_interface_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let ExportedType::Interface {
        default_methods, ..
    } = type_row_at(db, interface)?
    else {
        return None;
    };
    default_methods
        .iter()
        .any(|row| row.name == *method)
        .then(|| {
            ExternFunctionLoc::new(
                db,
                ExternRowAddr::Declared(ExternalCallTarget::Interface {
                    interface: interface.clone(),
                    method: method.clone(),
                }),
            )
        })
}

pub fn extern_impl_method<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ExternImplLoc<'db>,
    method: &Name,
) -> Option<ExternFunctionLoc<'db>> {
    let addr = ExternRowAddr::ImplProvided {
        package: block.package(db),
        identity: block.identity(db).clone(),
        method: method.clone(),
    };
    extern_row_at(db, &addr)?;
    Some(ExternFunctionLoc::new(db, addr))
}

pub fn extern_impl_block(
    db: &dyn baml_compiler2_hir::Db,
    package: SourceRoot,
    identity: ImplIdentity,
) -> Option<ExternImplLoc<'_>> {
    package_impl_index(db, package)
        .contains_key(&identity)
        .then(|| ExternImplLoc::new(db, package, identity))
}
