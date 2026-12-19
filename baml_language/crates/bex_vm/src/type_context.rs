use baml_type::{Name, ParamTy, normalize::TypeContext};
use bex_vm_types::{RealizedTy, TypeHead, types::Object};

use crate::BexVm;

type Ty = baml_type::Ty<TypeHead>;
type Interface = baml_type::Interface<TypeHead>;

impl TypeContext<TypeHead> for BexVm {
    fn well_known(&self, head: baml_type::normalize::WellKnownHead) -> Option<TypeHead> {
        self.lang_head(head.item())
    }

    fn alias_def(&self, head: &TypeHead) -> Option<Ty> {
        debug_assert!(
            head.is_resolved(),
            "the algebra was handed an unresolved head; the loader binds every              head before the VM exists"
        );
        match self.get_object(head.ptr()) {
            Object::TypeAlias(alias) => Some(Ty::from(&alias.definition)),
            _ => None,
        }
    }

    fn implements_interface(&self, concrete: &Ty, interface: &Interface) -> bool {
        let Ok(concrete) = RealizedTy::try_from(concrete) else {
            return false;
        };
        let Ok(args) = interface
            .generics
            .iter()
            .map(RealizedTy::try_from)
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        let Ok(assoc) = interface
            .associated_types
            .iter()
            .map(|(name, ty)| RealizedTy::try_from(ty).map(|ty| (name.clone(), ty)))
            .collect::<Result<Vec<_>, _>>()
        else {
            return false;
        };
        crate::package_baml::ImplResolver::new(self).type_implements(
            &concrete,
            interface.name,
            &args,
            &assoc,
        )
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface> {
        debug_assert!(
            false,
            "runtime `type_var_bound` reached: an unrealized operand was subtyped \
             without being realized first"
        );
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface, _sup: &Interface) -> bool {
        false
    }

    fn enum_variants(&self, head: &TypeHead) -> Option<Vec<Name>> {
        debug_assert!(
            head.is_resolved(),
            "the algebra was handed an unresolved head; the loader binds every \
             head before the VM exists"
        );
        match self.get_object(head.ptr()) {
            Object::Enum(en) => Some(
                en.variants
                    .iter()
                    .map(|v| Name::new(v.name.as_str()))
                    .collect(),
            ),
            _ => None,
        }
    }

    fn associated_type_bound(&self, _interface: &Interface, _assoc: Name) -> Vec<Interface> {
        debug_assert!(
            false,
            "runtime `associated_type_bound` reached: an unrealized projection was \
             subtyped without being realized first"
        );
        Vec::new()
    }

    fn project(
        &self,
        base: &Ty,
        interface: &Interface,
        member: &Name,
        fuel: u32,
    ) -> baml_type::normalize::ProjectionStep<TypeHead> {
        use baml_type::normalize::ProjectionStep;
        let Ok(base) = RealizedTy::try_from(base) else {
            return ProjectionStep::Opaque;
        };
        let Ok(iface_args) = interface
            .generics
            .iter()
            .map(RealizedTy::try_from)
            .collect::<Result<Vec<_>, _>>()
        else {
            return ProjectionStep::Opaque;
        };
        let Some((rule, bound_args)) = crate::package_baml::ImplResolver::new(self)
            .resolve_implements_rule(&base, interface.name, &iface_args)
        else {
            return ProjectionStep::Opaque;
        };
        let Some((_, template)) = rule.interface_assoc.iter().find(|(n, _)| n == member) else {
            return ProjectionStep::Opaque;
        };
        match template.substitute_with_fuel(&bound_args, self, fuel) {
            Ok(reduced) => ProjectionStep::Reduced(reduced.into()),
            Err(_) => ProjectionStep::Opaque,
        }
    }
}

pub(crate) struct StructuralEquivCtx<'a>(pub(crate) &'a BexVm);

impl TypeContext<TypeHead> for StructuralEquivCtx<'_> {
    fn well_known(&self, head: baml_type::normalize::WellKnownHead) -> Option<TypeHead> {
        TypeContext::well_known(self.0, head)
    }

    fn alias_def(&self, head: &TypeHead) -> Option<Ty> {
        self.0.alias_def(head)
    }

    fn implements_interface(&self, _concrete: &Ty, _interface: &Interface) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface, _sup: &Interface) -> bool {
        false
    }

    fn enum_variants(&self, _head: &TypeHead) -> Option<Vec<Name>> {
        None
    }

    fn associated_type_bound(&self, _interface: &Interface, _assoc: Name) -> Vec<Interface> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty,
        _interface: &Interface,
        _member: &Name,
        _fuel: u32,
    ) -> baml_type::normalize::ProjectionStep<TypeHead> {
        baml_type::normalize::ProjectionStep::Opaque
    }
}
