//! Unified read-only symbol lookup trait (`BcuLookup`) implemented by both
//! [`crate::ModuleInterner`] and [`crate::BcuResolver`].

use baml_base::{SourceFile, SourceRoot, Span};
use baml_bcu::{BcuFileId, BcuSpan, FuncId, GlobalId, TypeDefId, mir as bcu_mir};
use baml_compiler2_hir::{
    contributions::Definition,
    loc::{DeclRef, FunctionLoc},
};
use baml_compiler2_hir_ty::{
    extern_loc::{
        AliasRef, ClassRef, EnumRef, FunctionRef, GlobalRef as HirGlobalRef, InterfaceRef,
    },
    layout,
};
use baml_type::DeclName;

/// Resolved target of a [`FuncId`] in a [`baml_bcu::BcuModule`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedFunc<'db> {
    Function(FunctionRef<'db>),
    GlobalInit(HirGlobalRef<'db>),
    PackageInit(SourceRoot),
    TestInit(SourceRoot),
    TagThunk {
        root: SourceRoot,
        owner: TypeDefId,
        member: Option<u32>,
        index: u32,
    },
    FunctionTagThunk {
        function: FunctionRef<'db>,
        index: u32,
    },
    /// A foreign function imported via `InlineMirSection::funcs` that is not
    /// publicly listed in its defining package's `PackageInterface` (e.g. a
    /// package-private helper called by an exported `inline function`).
    OpaqueImport,
}

/// Read-only symbol resolution over a package's [`baml_bcu::BcuModule`] tables
/// (either in-progress inside [`crate::ModuleInterner`] or finalized inside
/// [`crate::BcuResolver`]).
pub trait BcuLookup<'db> {
    fn db(&self) -> &'db dyn crate::Db;
    fn root(&self) -> SourceRoot;
    fn resolve_type_def(&self, id: TypeDefId) -> Option<DeclName>;
    fn find_type_def(&self, decl: &DeclName) -> Option<TypeDefId>;
    fn resolve_global_name(&self, id: GlobalId) -> Option<DeclName>;
    fn resolve_global(&self, id: GlobalId) -> Option<HirGlobalRef<'db>>;
    fn resolve_func(&self, id: FuncId) -> Option<ResolvedFunc<'db>>;
    fn resolve_file(&self, file: BcuFileId) -> Option<SourceFile>;
    fn resolve_span(&self, span: BcuSpan) -> Option<Span>;

    fn resolve_class(&self, id: TypeDefId) -> Option<ClassRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::class_ref_of(self.db(), &decl)
    }

    fn resolve_enum(&self, id: TypeDefId) -> Option<EnumRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::enum_ref_of(self.db(), &decl)
    }

    fn resolve_interface(&self, id: TypeDefId) -> Option<InterfaceRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::interface_ref_of(self.db(), &decl)
    }

    fn resolve_alias(&self, id: TypeDefId) -> Option<AliasRef<'db>> {
        let decl = self.resolve_type_def(id)?;
        layout::alias_ref_of(self.db(), &decl)
    }

    fn resolve_function_ref(&self, id: FuncId) -> Option<FunctionRef<'db>> {
        match self.resolve_func(id)? {
            ResolvedFunc::Function(func_ref) => Some(func_ref),
            _ => None,
        }
    }

    /// The declaration `id` names; panics when it is unresolved.
    fn resolve_head(&self, id: &TypeDefId) -> DeclName {
        self.resolve_type_def(*id)
            .unwrap_or_else(|| panic!("unresolved TypeDefId({})", id.raw()))
    }

    fn resolve_runtime_ty(&self, ty: &bcu_mir::RuntimeTy) -> baml_type::RuntimeTy<DeclName> {
        ty.map_heads(&mut |id| self.resolve_head(id))
    }

    fn resolve_template(&self, ty: &bcu_mir::TyTemplate) -> baml_type::TyTemplate<DeclName> {
        ty.map_heads(&mut |id| self.resolve_head(id))
    }

    /// Canonical display name of a [`FuncId`].
    fn func_display_name(&self, id: FuncId) -> String {
        let db = self.db();
        match self.resolve_func(id) {
            Some(ResolvedFunc::Function(func_ref)) => crate::function_display_name(db, func_ref),
            Some(ResolvedFunc::GlobalInit(global_ref)) => {
                format!("$init_let.{}", crate::global_display_name(db, global_ref))
            }
            Some(ResolvedFunc::PackageInit(root)) => format!(
                "{}.$init",
                baml_compiler2_hir_ty::render::Viewpoint::canonical(db).display_package(root)
            ),
            Some(ResolvedFunc::TestInit(root)) => format!(
                "{}.$test_init",
                baml_compiler2_hir_ty::render::Viewpoint::canonical(db).display_package(root)
            ),
            Some(ResolvedFunc::TagThunk {
                owner,
                member,
                index,
                ..
            }) => {
                let owner_name = self.resolve_head(&owner).name().clone();
                match member {
                    Some(m) => format!("{owner_name}.$member_{m}.$tag_{index}"),
                    None => format!("{owner_name}.$tag_{index}"),
                }
            }
            Some(ResolvedFunc::FunctionTagThunk { function, index }) => format!(
                "{}.$tag_{index}",
                crate::function_display_name(db, function)
            ),
            Some(ResolvedFunc::OpaqueImport) => format!("<private_import_{}>", id.raw()),
            None => format!("<unresolved_func_{}>", id.raw()),
        }
    }

    /// Canonical display name of an [`bcu_mir::InlineCallee`].
    fn inline_callee_display_name(&self, callee: &bcu_mir::InlineCallee) -> String {
        match callee {
            bcu_mir::InlineCallee::Func(id) => self.func_display_name(*id),
            bcu_mir::InlineCallee::Inline { name, .. } => name.clone(),
            bcu_mir::InlineCallee::Synthetic { .. } => {
                format!(".{}", self.inline_callee_short_name(callee))
            }
        }
    }

    /// Short name of an [`bcu_mir::InlineCallee`].
    fn inline_callee_short_name(&self, callee: &bcu_mir::InlineCallee) -> String {
        let db = self.db();
        match callee {
            bcu_mir::InlineCallee::Func(id) => match self.resolve_func(*id) {
                Some(ResolvedFunc::Function(DeclRef::Source(func))) => {
                    crate::lower::definition_short_name(db, Definition::Function(func))
                }
                Some(ResolvedFunc::Function(func_ref)) => {
                    crate::function_display_name(db, func_ref)
                }
                Some(ResolvedFunc::GlobalInit(global_ref)) => {
                    format!("$init_let.{}", crate::global_display_name(db, global_ref))
                }
                Some(ResolvedFunc::PackageInit(_)) => "$init".to_string(),
                Some(ResolvedFunc::TestInit(_)) => "$test_init".to_string(),
                Some(ResolvedFunc::TagThunk { member, index, .. }) => match member {
                    Some(m) => format!("$member_{m}.$tag_{index}"),
                    None => format!("$tag_{index}"),
                },
                Some(ResolvedFunc::FunctionTagThunk { index, .. }) => format!("$tag_{index}"),
                Some(ResolvedFunc::OpaqueImport) => format!("<private_import_{}>", id.raw()),
                None => format!("<unresolved_func_{}>", id.raw()),
            },
            bcu_mir::InlineCallee::Inline { name, .. } => name.clone(),
            bcu_mir::InlineCallee::Synthetic {
                parent,
                kind,
                ordinal,
            } => {
                let kind_str = match kind {
                    bcu_mir::SyntheticKind::Lambda => "lambda",
                    bcu_mir::SyntheticKind::Tagged => "tagged",
                };
                format!(
                    "<{kind_str}({}, {ordinal})>",
                    self.inline_callee_owner_short_name(parent)
                )
            }
        }
    }

    /// Short name used when `callee` is the enclosing owner of a synthetic
    /// child (for a global initializer parent, uses the global's short name
    /// rather than `$init_let.<fqn>`).
    fn inline_callee_owner_short_name(&self, callee: &bcu_mir::InlineCallee) -> String {
        let db = self.db();
        match callee {
            bcu_mir::InlineCallee::Func(id) => match self.resolve_func(*id) {
                Some(ResolvedFunc::Function(DeclRef::Source(func))) => {
                    crate::lower::definition_short_name(db, Definition::Function(func))
                }
                Some(ResolvedFunc::Function(func_ref)) => {
                    crate::function_display_name(db, func_ref)
                }
                Some(ResolvedFunc::GlobalInit(DeclRef::Source(binding))) => {
                    crate::lower::definition_short_name(db, Definition::Let(binding))
                }
                Some(ResolvedFunc::GlobalInit(DeclRef::External(ext))) => {
                    ext.head(db).name().to_string()
                }
                Some(ResolvedFunc::PackageInit(_)) => "$init".to_string(),
                Some(ResolvedFunc::TestInit(_)) => "$test_init".to_string(),
                Some(ResolvedFunc::TagThunk { member, index, .. }) => match member {
                    Some(m) => format!("$member_{m}.$tag_{index}"),
                    None => format!("$tag_{index}"),
                },
                Some(ResolvedFunc::FunctionTagThunk { index, .. }) => format!("$tag_{index}"),
                Some(ResolvedFunc::OpaqueImport) => format!("<private_import_{}>", id.raw()),
                None => format!("<unresolved_func_{}>", id.raw()),
            },
            bcu_mir::InlineCallee::Inline { name, .. } => name.clone(),
            bcu_mir::InlineCallee::Synthetic { .. } => self.inline_callee_short_name(callee),
        }
    }

    /// Source file containing `callee`, if any (`None` for `$init`).
    fn inline_callee_file(&self, callee: &bcu_mir::InlineCallee) -> Option<SourceFile> {
        let db = self.db();
        match self.resolve_func(callee.root_func()?)? {
            ResolvedFunc::Function(DeclRef::Source(func)) => Some(func.file(db)),
            ResolvedFunc::GlobalInit(DeclRef::Source(binding)) => Some(binding.file(db)),
            _ => None,
        }
    }

    /// The declared `FunctionLoc` that `callee` is or was lowered inside.
    /// `None` for global initializers, their lambdas, `$init`, and externs.
    fn enclosing_function(&self, callee: &bcu_mir::InlineCallee) -> Option<FunctionLoc<'db>> {
        match self.resolve_func(callee.root_func()?)? {
            ResolvedFunc::Function(DeclRef::Source(func)) => Some(func),
            _ => None,
        }
    }
}
