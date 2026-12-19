use baml_type::normalize;
use bex_vm_types::{Object, RealizedTy, Ty, TyTemplate, Value, errors::VmInternalError};

use crate::BexVm;

pub(crate) fn value_matches_template(
    vm: &BexVm,
    value: Value,
    template: &TyTemplate,
    frame_type_args: &[RealizedTy],
) -> Result<bool, VmInternalError> {
    let expected = template.substitute(frame_type_args, vm).map_err(|e| {
        VmInternalError::TypeSubstitution {
            message: e.to_string(),
        }
    })?;
    Ok(value_is_member(vm, value, expected.as_ty()).unwrap_or(false))
}

pub fn value_is_member(vm: &BexVm, value: Value, ty: &Ty) -> Option<bool> {
    if let Some(answer) = primitive_member(vm, value, ty) {
        return Some(answer);
    }
    let value_ty: Ty = vm.value_singleton_ty(value)?.into();
    Some(normalize::is_subtype(&value_ty, ty, vm))
}

fn primitive_member(vm: &BexVm, value: Value, ty: &Ty) -> Option<bool> {
    let slot = match ty {
        Ty::Unknown => return Some(true),
        Ty::Int => Primitive::Int,
        Ty::Bigint => Primitive::Bigint,
        Ty::Float => Primitive::Float,
        Ty::String => Primitive::String,
        Ty::Bool => Primitive::Bool,
        Ty::Null => Primitive::Null,
        Ty::Uint8Array => Primitive::Uint8Array,
        Ty::Literal(..)
        | Ty::Class(..)
        | Ty::Interface(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::List(_)
        | Ty::Tuple(_)
        | Ty::Map { .. }
        | Ty::Union(_)
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::TypeAlias(_)
        | Ty::GenericTypeAlias(..)
        | Ty::TypeVar(_)
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Never
        | Ty::Error => return None,
    };
    Some(value_primitive(vm, value) == Some(slot))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Primitive {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
}

impl Primitive {
    pub const COUNT: usize = 7;

    pub fn index(self) -> usize {
        match self {
            Self::Int => 0,
            Self::Bigint => 1,
            Self::Float => 2,
            Self::String => 3,
            Self::Bool => 4,
            Self::Null => 5,
            Self::Uint8Array => 6,
        }
    }
}

pub fn value_primitive(vm: &BexVm, value: Value) -> Option<Primitive> {
    if value.as_int().is_some() {
        return Some(Primitive::Int);
    }
    if value.as_bool().is_some() {
        return Some(Primitive::Bool);
    }
    if value.is_null() {
        return Some(Primitive::Null);
    }
    if value.is_inline_float() {
        return Some(Primitive::Float);
    }
    match vm.get_object(value.as_object_ptr()?) {
        Object::Float(_) => Some(Primitive::Float),
        Object::Int(_) => Some(Primitive::Int),
        Object::Bigint(_) => Some(Primitive::Bigint),
        Object::String(_) => Some(Primitive::String),
        Object::Uint8Array(_) => Some(Primitive::Uint8Array),
        Object::Package(_)
        | Object::Function(_)
        | Object::Interface(_)
        | Object::ImplRule(_)
        | Object::Class(_)
        | Object::Instance
        | Object::RustInstance(_)
        | Object::Enum(_)
        | Object::TypeAlias(_)
        | Object::Variant(_)
        | Object::Closure(_)
        | Object::BoundMethod(_)
        | Object::GenericFunction(_)
        | Object::HostClosure(_)
        | Object::Array(_)
        | Object::Tuple(_)
        | Object::Map(_)
        | Object::Future(_)
        | Object::Type(_) => None,
        Object::Cell(cell) => value_primitive(vm, cell.load()),
        Object::Tombstone => Object::tombstone_reached(),
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(_) => None,
    }
}

pub(crate) fn class_type_arg_matches<H: baml_type::Head, C: normalize::TypeContext<H>>(
    ctx: &C,
    template: &baml_type::TyTemplate<H>,
    frame_type_args: &[baml_type::RealizedTy<H>],
    actual: &baml_type::Ty<H>,
) -> Result<bool, VmInternalError> {
    let expected = template.substitute(frame_type_args, ctx).map_err(|e| {
        VmInternalError::TypeSubstitution {
            message: e.to_string(),
        }
    })?;
    Ok(normalize::equivalent(actual, expected.as_ty(), ctx))
}

#[cfg(test)]
mod tests {
    use baml_type::{
        Interface, Name, ParamTy, QualifiedTypeName, RealizedTy, RuntimeTy, TyTemplate, TypeName,
        normalize::TypeContext,
    };

    use super::class_type_arg_matches;

    struct EmptyCtx;
    impl TypeContext<QualifiedTypeName> for EmptyCtx {
        fn well_known(
            &self,
            head: baml_type::normalize::WellKnownHead,
        ) -> Option<QualifiedTypeName> {
            use baml_type::normalize::SpelledHead as _;
            Some(QualifiedTypeName::well_known(head))
        }

        fn alias_def(&self, _: &QualifiedTypeName) -> Option<baml_type::Ty<QualifiedTypeName>> {
            None
        }
        fn implements_interface(
            &self,
            _: &baml_type::Ty<QualifiedTypeName>,
            _: &Interface<QualifiedTypeName>,
        ) -> bool {
            false
        }
        fn type_var_bound(&self, _: &ParamTy) -> Vec<Interface<QualifiedTypeName>> {
            Vec::new()
        }
        fn interface_requires(
            &self,
            _: &Interface<QualifiedTypeName>,
            _: &Interface<QualifiedTypeName>,
        ) -> bool {
            false
        }
        fn enum_variants(&self, _: &QualifiedTypeName) -> Option<Vec<Name>> {
            None
        }
        fn associated_type_bound(
            &self,
            _: &Interface<QualifiedTypeName>,
            _: Name,
        ) -> Vec<Interface<QualifiedTypeName>> {
            Vec::new()
        }
        fn project(
            &self,
            _: &baml_type::Ty<QualifiedTypeName>,
            _: &Interface<QualifiedTypeName>,
            _: &Name,
            _fuel: u32,
        ) -> baml_type::normalize::ProjectionStep<QualifiedTypeName> {
            baml_type::normalize::ProjectionStep::Opaque
        }
    }

    fn matches(template: &TyTemplate, frame: &[RuntimeTy], actual: &RuntimeTy) -> bool {
        let frame: Vec<RealizedTy> = frame
            .iter()
            .map(|t| RealizedTy::try_from(t).expect("test frame arg is realized"))
            .collect();
        let Ok(expected) = template.substitute(&frame, &EmptyCtx) else {
            return false;
        };
        baml_type::normalize::is_subtype(actual.as_ty(), expected.as_ty(), &EmptyCtx)
    }

    fn arg_matches(template: &TyTemplate, frame: &[RuntimeTy], actual: &RuntimeTy) -> bool {
        let frame: Vec<RealizedTy> = frame
            .iter()
            .map(|t| RealizedTy::try_from(t).expect("test frame arg is realized"))
            .collect();
        class_type_arg_matches(&EmptyCtx, template, &frame, actual.as_ty())
            .expect("test templates reference only supplied frame slots")
    }

    fn leaf(ty: RealizedTy) -> TyTemplate {
        TyTemplate::from(ty)
    }

    fn user_class(name: &str) -> TypeName {
        TypeName::local(Name::new(name))
    }

    #[test]
    fn list_discriminates_element_type() {
        let int_list_pat = TyTemplate::list(leaf(RealizedTy::int()));
        assert!(matches(
            &int_list_pat,
            &[],
            &RuntimeTy::list(RuntimeTy::int())
        ));
        assert!(!matches(
            &int_list_pat,
            &[],
            &RuntimeTy::list(RuntimeTy::string())
        ));
        assert!(!matches(&int_list_pat, &[], &RuntimeTy::int()));
    }

    #[test]
    fn map_discriminates_value_type() {
        let m_int = TyTemplate::map(leaf(RealizedTy::string()), leaf(RealizedTy::int()));
        assert!(matches(
            &m_int,
            &[],
            &RuntimeTy::map(RuntimeTy::string(), RuntimeTy::int())
        ));
        assert!(!matches(
            &m_int,
            &[],
            &RuntimeTy::map(RuntimeTy::string(), RuntimeTy::string())
        ));
    }

    #[test]
    fn class_type_args_are_invariant() {
        let tn = user_class("Foo");
        let foo_int = TyTemplate::class(tn.clone(), Box::new([leaf(RealizedTy::int())]));
        assert!(matches(
            &foo_int,
            &[],
            &RuntimeTy::class_with_args(tn.clone(), Box::new([RuntimeTy::int()]))
        ));
        assert!(!matches(
            &foo_int,
            &[],
            &RuntimeTy::class_with_args(tn, Box::new([RuntimeTy::string()]))
        ));
    }

    #[test]
    fn type_arg_ref_realizes_frame_slot() {
        let t = TyTemplate::TypeArgRef(0);
        assert!(matches(&t, &[RuntimeTy::int()], &RuntimeTy::int()));
        assert!(!matches(&t, &[RuntimeTy::int()], &RuntimeTy::string()));
    }

    #[test]
    fn type_arg_ref_membership_is_covariant_at_top_level() {
        let t = TyTemplate::TypeArgRef(0);
        let frame = [RuntimeTy::union([RuntimeTy::int(), RuntimeTy::string()])];
        assert!(matches(&t, &frame, &RuntimeTy::int()));
        assert!(matches(&t, &frame, &RuntimeTy::string()));
        assert!(!matches(&t, &frame, &RuntimeTy::bool()));
    }

    #[test]
    fn list_of_type_arg_ref() {
        let t_list = TyTemplate::list(TyTemplate::TypeArgRef(0));
        assert!(matches(
            &t_list,
            &[RuntimeTy::int()],
            &RuntimeTy::list(RuntimeTy::int())
        ));
        assert!(!matches(
            &t_list,
            &[RuntimeTy::int()],
            &RuntimeTy::list(RuntimeTy::string())
        ));
    }

    #[test]
    fn union_top_level_membership() {
        let u = TyTemplate::union([leaf(RealizedTy::int()), leaf(RealizedTy::string())]);
        assert!(matches(&u, &[], &RuntimeTy::int()));
        assert!(matches(&u, &[], &RuntimeTy::string()));
        assert!(!matches(&u, &[], &RuntimeTy::bool()));
    }

    #[test]
    fn literal_widens_into_base() {
        let int_arm = leaf(RealizedTy::int());
        let one = RuntimeTy::Literal(baml_type::Literal::Int(1), baml_type::Freshness::Regular);
        assert!(matches(&int_arm, &[], &one));
    }

    #[test]
    fn literal_membership_agrees_with_algebra() {
        fn lit(l: baml_type::Literal) -> RuntimeTy {
            RuntimeTy::Literal(l, baml_type::Freshness::Regular)
        }
        fn lit_realized(l: baml_type::Literal) -> RealizedTy {
            RealizedTy::Literal(l, baml_type::Freshness::Regular)
        }
        let one = leaf(lit_realized(baml_type::Literal::Int(1)));

        assert!(matches(&one, &[], &lit(baml_type::Literal::Int(1))));
        assert!(!matches(&one, &[], &lit(baml_type::Literal::Int(2))));

        assert!(!matches(&one, &[], &RuntimeTy::float()));
        assert!(!matches(
            &one,
            &[],
            &lit(baml_type::Literal::Bigint(1.into()))
        ));
        assert!(!matches(&one, &[], &lit(baml_type::Literal::Bool(true))));

        assert!(!matches(&one, &[], &RuntimeTy::int()));
    }

    #[test]
    fn class_arg_is_invariant_not_covariant() {
        let int_arg = leaf(RealizedTy::int());
        assert!(arg_matches(&int_arg, &[], &RuntimeTy::int()));
        assert!(!arg_matches(&int_arg, &[], &RuntimeTy::string()));
        let union_arg = TyTemplate::union([leaf(RealizedTy::int()), leaf(RealizedTy::string())]);
        assert!(!arg_matches(&union_arg, &[], &RuntimeTy::int()));
    }

    #[test]
    fn class_arg_frame_ref_resolves_and_relates_invariantly() {
        let t = TyTemplate::TypeArgRef(0);
        assert!(arg_matches(&t, &[RuntimeTy::int()], &RuntimeTy::int()));
        assert!(!arg_matches(&t, &[RuntimeTy::int()], &RuntimeTy::string()));
        let frame = [RuntimeTy::union([RuntimeTy::int(), RuntimeTy::string()])];
        assert!(!arg_matches(&t, &frame, &RuntimeTy::int()));
    }
}
