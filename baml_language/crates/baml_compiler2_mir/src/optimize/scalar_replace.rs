//! The compiler's side of scalar replacement
//! ([`baml_bcu::mir::passes::scalar_replace`]): class and field types from the
//! declarations.

use baml_bcu::mir::passes::scalar_replace::{self, Instance, InstanceTypes};
use baml_compiler2_hir_ty::{facts::Facts, layout};

use super::contract;
use crate::{
    BcuLookup, DeclRuntimeTy, Declared, MirFunctionBody, ModuleInterner, Operand, Place, RuntimeTy,
    Rvalue, TypeDefId, escape,
};

/// Replace every non-escaping instance in `body` with one local per field.
pub(super) fn run(interner: &mut ModuleInterner<'_>, body: &mut MirFunctionBody, arity: usize) {
    let facts = Facts::new(interner.db(), BcuLookup::root(interner));
    scalar_replace::run(&mut Types { interner, facts }, body, arity);
}

struct Types<'a, 'db> {
    interner: &'a mut ModuleInterner<'db>,
    facts: Facts<'db>,
}

impl Types<'_, '_> {
    fn declared(&self, class: TypeDefId, field: usize) -> Option<baml_type::Ty> {
        let class = self.interner.resolve_class(class)?;
        let fields = layout::class_fields(self.interner.db(), class);
        Some(fields.get(field)?.1.clone())
    }

    /// A field's declared type at the class arguments of the instance's
    /// declared type, when that states them.
    fn declared_at_arguments(&self, instance: Instance<'_>, field: usize) -> Option<DeclRuntimeTy> {
        let db = self.interner.db();
        let declared = self.declared(instance.class, field)?;
        let generics =
            layout::class_generic_params(db, self.interner.resolve_class(instance.class)?);
        let ty = self.interner.resolve_runtime_ty(instance.ty);
        let baml_type::RuntimeTy::Class(_, args) = ty.strip_null() else {
            return None;
        };
        if args.len() != generics.len() {
            return None;
        }
        let bindings: rustc_hash::FxHashMap<_, _> = generics
            .into_iter()
            .zip(args.iter().map(baml_type::Ty::from))
            .collect();
        let substituted = baml_type::unify::substitute_ty(&declared, &bindings);
        let aliases = &crate::resolved_aliases_for_package(db, BcuLookup::root(self.interner)).0;
        baml_type::lower_to_runtime(&substituted, aliases).ok()
    }
}

impl InstanceTypes for Types<'_, '_> {
    fn replaceable(&self, class: TypeDefId, finalizable: bool) -> Option<usize> {
        let db = self.interner.db();
        let class = self.interner.resolve_class(class)?;
        (!finalizable && !escape::may_finalize(db, BcuLookup::root(self.interner), &class))
            .then(|| layout::class_field_count(db, class))
    }

    fn declared_primitive(&self, instance: Instance<'_>, field: usize) -> Option<RuntimeTy> {
        match self.declared(instance.class, field)? {
            baml_type::Ty::Int => Some(RuntimeTy::Int),
            baml_type::Ty::Float => Some(RuntimeTy::Float),
            baml_type::Ty::Bool => Some(RuntimeTy::Bool),
            _ => None,
        }
    }

    /// As written, or at the instance's class arguments.
    fn declared_unknown(&self, instance: Instance<'_>, field: usize) -> bool {
        matches!(
            self.declared(instance.class, field),
            Some(baml_type::Ty::Unknown)
        ) || matches!(
            self.declared_at_arguments(instance, field),
            Some(DeclRuntimeTy::Unknown)
        )
    }

    fn field_ty(&mut self, instance: Instance<'_>, field: usize) -> Option<RuntimeTy> {
        let ty = self.declared_at_arguments(instance, field)?;
        Some(self.interner.intern_runtime_ty(&ty))
    }

    fn moved(
        &self,
        declared: Declared<'_>,
        destination: &Place,
        operand: &Operand,
    ) -> Option<Rvalue> {
        let interner = &*self.interner;
        let from = crate::dispatch::operand_ty(interner, declared, operand)?;
        let to = crate::dispatch::place_ty(interner, declared, destination)?;
        Some(contract::type_change(
            interner,
            &self.facts,
            operand.clone(),
            &from,
            &to,
        ))
    }
}
