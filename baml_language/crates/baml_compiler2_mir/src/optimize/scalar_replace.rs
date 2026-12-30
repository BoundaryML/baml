//! The compiler's side of scalar replacement
//! ([`baml_bcu::mir::passes::scalar_replace`]): class and field types from the
//! declarations.

use std::{cell::RefCell, rc::Rc};

use baml_bcu::mir::passes::scalar_replace::{self, Instance, InstanceTypes};
use baml_compiler2_hir_ty::{facts::Facts, layout};
use rustc_hash::FxHashMap;

use super::contract;
use crate::{
    BcuLookup, DeclRuntimeTy, Declared, MirFunctionBody, ModuleInterner, Operand, Place, RuntimeTy,
    Rvalue, TypeDefId, escape,
};

/// Replace every non-escaping instance in `body` with one local per field.
pub(super) fn run(
    interner: &mut ModuleInterner<'_>,
    body: &mut MirFunctionBody,
    arity: usize,
) -> bool {
    let facts = Facts::new(interner.db(), BcuLookup::root(interner));
    let mut types = Types {
        interner,
        facts,
        classes: RefCell::default(),
    };
    scalar_replace::run(&mut types, body, arity)
}

struct Types<'a, 'db> {
    interner: &'a mut ModuleInterner<'db>,
    facts: Facts<'db>,
    /// Each class asked about, read once: the pass asks field by field.
    classes: RefCell<FxHashMap<TypeDefId, Option<Rc<ClassDecl>>>>,
}

/// A class's fields and type parameters, as declared.
struct ClassDecl {
    fields: Vec<(baml_base::Name, baml_type::Ty)>,
    generics: Vec<baml_type::ParamTy>,
}

impl Types<'_, '_> {
    fn class(&self, class: TypeDefId) -> Option<Rc<ClassDecl>> {
        self.classes
            .borrow_mut()
            .entry(class)
            .or_insert_with(|| {
                let db = self.interner.db();
                let class = self.interner.resolve_class(class)?;
                Some(Rc::new(ClassDecl {
                    fields: layout::class_fields(db, class),
                    generics: layout::class_generic_params(db, class),
                }))
            })
            .clone()
    }

    /// A field's declared type at the class arguments of the instance's
    /// declared type, when that states them.
    fn declared_at_arguments(&self, instance: Instance<'_>, field: usize) -> Option<DeclRuntimeTy> {
        let db = self.interner.db();
        let class = self.class(instance.class)?;
        let (_, declared) = class.fields.get(field)?;
        let ty = self.interner.resolve_runtime_ty(instance.ty);
        let baml_type::RuntimeTy::Class(_, args) = ty.strip_null() else {
            return None;
        };
        if args.len() != class.generics.len() {
            return None;
        }
        let bindings: FxHashMap<_, _> = class
            .generics
            .iter()
            .cloned()
            .zip(args.iter().map(baml_type::Ty::from))
            .collect();
        let substituted = baml_type::unify::substitute_ty(declared, &bindings);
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
        match self.class(instance.class)?.fields.get(field)?.1 {
            baml_type::Ty::Int => Some(RuntimeTy::Int),
            baml_type::Ty::Float => Some(RuntimeTy::Float),
            baml_type::Ty::Bool => Some(RuntimeTy::Bool),
            _ => None,
        }
    }

    /// As written, or at the instance's class arguments.
    fn declared_unknown(&self, instance: Instance<'_>, field: usize) -> bool {
        self.class(instance.class).is_some_and(|class| {
            matches!(class.fields.get(field), Some((_, baml_type::Ty::Unknown)))
        }) || matches!(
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
