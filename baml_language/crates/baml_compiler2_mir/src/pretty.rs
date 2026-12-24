//! Human-readable MIR pretty printer.
//!
//! Outputs MIR in a format similar to Rust's MIR dumps:
//!
//! ```text
//! fn example(x: int) -> string {
//!     let _0: string;
//!     let _1: int;
//!
//!     bb0: {
//!         _2 = _1 > const 0;
//!         branch _2 -> bb1, bb2;
//!     }
//!
//!     bb1: {
//!         _0 = const "positive";
//!         goto -> bb3;
//!     }
//!     ...
//! }
//! ```
//!
//! The syntax is [`baml_bcu::mir::text`] in [`MirTextStyle::Dump`]; this
//! module names ids through [`BcuLookup`].

use std::fmt;

use baml_bcu::mir::text::{MirNames, MirPrinter, MirTextStyle};
use baml_compiler2_hir_ty::render::Viewpoint;

use crate::{
    BcuLookup, CallLayout, DeclRuntimeTy, FuncId, GlobalId, InlineCallee, InlineScope, MirFunction,
    MirFunctionBody, Operand, Place, RealizedTy, ResolvedFunc, RuntimeTy, TyTemplate,
    TyTemplateInterface, TypeDefId,
};

/// MIR's heads are module-local [`TypeDefId`]s; a dump resolves them to
/// [`baml_type::DeclName`] via [`BcuLookup`] and names them canonically
/// ([`Viewpoint::wire_head`]).
struct Names<'a, 'db, L: BcuLookup<'db> + ?Sized> {
    viewpoint: Viewpoint<'db>,
    lookup: &'a L,
}

impl<'a, 'db, L: BcuLookup<'db> + ?Sized> Names<'a, 'db, L> {
    fn of(lookup: &'a L) -> Self {
        Self {
            viewpoint: Viewpoint::canonical(lookup.db()),
            lookup,
        }
    }

    fn head(&self, id: TypeDefId) -> baml_type::TypeName {
        self.viewpoint.wire_head(&self.lookup.resolve_head(&id))
    }

    fn named_template(&self, template: &TyTemplate) -> baml_type::TyTemplate {
        template.map_heads(&mut |id| self.head(*id))
    }

    fn print(&self, write: impl FnOnce(&mut MirPrinter<'_, Self>) -> fmt::Result) -> String {
        let mut out = String::new();
        let _ = write(&mut MirPrinter {
            f: &mut out,
            names: self,
            style: MirTextStyle::Dump,
        });
        out
    }
}

impl<'db, L: BcuLookup<'db> + ?Sized> MirNames for Names<'_, 'db, L> {
    fn ty(&self, ty: &RuntimeTy) -> String {
        ty.map_heads(&mut |id| self.head(*id)).to_string()
    }

    fn realized(&self, ty: &RealizedTy) -> String {
        ty.map_heads(&mut |id| self.head(*id)).to_string()
    }

    fn template(&self, template: &TyTemplate) -> String {
        self.named_template(template).to_string()
    }

    fn narrow_test(&self, template: &TyTemplate) -> String {
        format!("{:?}", self.named_template(template))
    }

    fn interface(&self, iface: &TyTemplateInterface) -> String {
        baml_type::TyTemplateInterface {
            name: self.head(iface.name),
            generics: iface
                .generics
                .iter()
                .map(|generic| self.named_template(generic))
                .collect(),
            associated_types: iface
                .associated_types
                .iter()
                .map(|(name, binding)| (name.clone(), self.named_template(binding)))
                .collect(),
        }
        .to_string()
    }

    fn class(&self, class: TypeDefId) -> String {
        self.lookup
            .resolve_class(class)
            .map(|c| crate::class_display_name(self.lookup.db(), c))
            .unwrap_or_else(|| format!("<unresolved_class_{}>", class.raw()))
    }

    fn enum_variant(&self, enum_ref: TypeDefId, index: u32) -> String {
        let db = self.lookup.db();
        let Some(resolved_enum) = self.lookup.resolve_enum(enum_ref) else {
            return format!("<unresolved_enum_{}>.#{index}", enum_ref.raw());
        };
        let variants = baml_compiler2_hir_ty::layout::enum_variants(db, resolved_enum);
        let variant = variants
            .get(usize::try_from(index).expect("u32 fits usize"))
            .map_or_else(|| format!("#{index}"), ToString::to_string);
        format!(
            "{}.{variant}",
            crate::lower::enum_display_name(db, resolved_enum)
        )
    }

    fn func(&self, func: FuncId) -> String {
        self.lookup.func_display_name(func)
    }

    fn global_init(&self, func: FuncId) -> String {
        match self.lookup.resolve_func(func) {
            Some(ResolvedFunc::GlobalInit(g)) => {
                crate::lower::global_display_name(self.lookup.db(), g)
            }
            _ => self.lookup.func_display_name(func),
        }
    }

    fn global(&self, global: GlobalId) -> String {
        self.lookup
            .resolve_global(global)
            .map(|g| crate::lower::global_display_name(self.lookup.db(), g))
            .unwrap_or_else(|| format!("<unresolved_global_{}>", global.raw()))
    }

    fn callee(&self, callee: &InlineCallee) -> String {
        self.lookup.inline_callee_display_name(callee)
    }

    fn call_layout(&self, func: FuncId) -> CallLayout {
        self.lookup
            .resolve_function_ref(func)
            .map(|f| crate::function_layout(self.lookup.db(), f))
            .unwrap_or_default()
    }

    /// The types a value changes between, after the instruction that changes
    /// it: `unknown -> int`. A side no declaration types is `?`.
    fn type_change(
        &self,
        body: &MirFunctionBody,
        source: &Operand,
        destination: &Place,
    ) -> Option<String> {
        let declared = body.declared();
        let name = |ty: Option<DeclRuntimeTy>| {
            ty.map_or_else(
                || "?".to_string(),
                |ty| {
                    ty.map_heads(&mut |decl| self.viewpoint.wire_head(decl))
                        .to_string()
                },
            )
        };
        Some(format!(
            "{} -> {}",
            name(crate::dispatch::operand_ty(self.lookup, declared, source)),
            name(crate::dispatch::place_ty(
                self.lookup,
                declared,
                destination
            )),
        ))
    }
}

/// Pretty print a MIR function.
pub fn display_function<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
    func: &MirFunction,
) -> String {
    Names::of(lookup).print(|p| p.function(callee, func, 0))
}

/// Pretty print a function body on its own: its locals and blocks, without
/// the signature header.
pub fn display_body<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    arity: usize,
) -> String {
    Names::of(lookup).print(|p| p.body(body, inline_scopes, arity, MirTextStyle::Dump.step()))
}
