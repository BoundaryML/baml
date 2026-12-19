use bex_vm_types::{RealizedTy, TypeHead, errors::VmInternalError, types::Object};

use crate::{BexVm, package_baml::resolve::ImplResolver};

const SHAPE: &str = "Shape";

pub fn llm_shape(vm: &BexVm, ty: &RealizedTy) -> Result<Option<RealizedTy>, VmInternalError> {
    let head = match ty {
        RealizedTy::Class(head, _) | RealizedTy::Enum(head) => *head,
        _ => return Ok(None),
    };
    if vm.class_media(head).is_some() {
        return Ok(None);
    }
    let Some(interface) = vm.lang_head(crate::lang_items::BAML_FROM_LLM_OUTPUT) else {
        return Ok(None);
    };
    let resolver = resolver_for(vm, head);
    let Some((rule, bindings)) = resolver.resolve_implements_rule(ty, interface, &[]) else {
        return Ok(None);
    };
    let Some((_, template)) = rule
        .interface_assoc
        .iter()
        .find(|(name, _)| name.as_str() == SHAPE)
    else {
        return Err(VmInternalError::TypeSubstitution {
            message: format!("the `baml.FromLlmOutput` implementation of `{ty}` binds no `Shape`"),
        });
    };
    template
        .substitute(&bindings, vm)
        .map(Some)
        .map_err(|e| VmInternalError::TypeSubstitution {
            message: e.to_string(),
        })
}

fn resolver_for(vm: &BexVm, head: TypeHead) -> ImplResolver<'_> {
    let owner = match vm.get_object(head.ptr()) {
        Object::Class(class) => class.owner.package(),
        Object::Enum(enm) => enm.owner.package(),
        _ => None,
    }
    .and_then(|owner| vm.runtime_owner(owner));
    match owner {
        Some(owner) => ImplResolver::for_package(vm, owner),
        None => ImplResolver::new(vm),
    }
}

#[must_use]
pub fn llm_shapes(vm: &BexVm, ty: &RealizedTy) -> Vec<(RealizedTy, RealizedTy)> {
    crate::package_baml::sap::shapes_reached(vm, ty)
}
