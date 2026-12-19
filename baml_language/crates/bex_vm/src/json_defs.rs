use baml_type::json_inhabit::{JsonClass, JsonDefs, JsonField, JsonStatus, JsonVariant};
use bex_vm_types::{RealizedTy, RuntimeTy, TypeHead, types::Object};

use crate::BexVm;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum OutputReject {
    Unknown(String),
    Interface(String),
    Unrenderable(String),
}

pub(crate) struct HeapDefs<'vm> {
    pub vm: &'vm BexVm,
    pub decoding: bool,
}

impl<'vm> HeapDefs<'vm> {
    pub(crate) fn output(vm: &'vm BexVm) -> Self {
        Self {
            vm,
            decoding: false,
        }
    }

    pub(crate) fn decoding(vm: &'vm BexVm) -> Self {
        Self { vm, decoding: true }
    }
}

impl JsonDefs<TypeHead> for HeapDefs<'_> {
    type Error = OutputReject;

    fn class(
        &self,
        head: &TypeHead,
        args: &[RuntimeTy],
    ) -> Result<JsonClass<TypeHead>, OutputReject> {
        let Object::Class(class) = self.vm.get_object(head.ptr()) else {
            unreachable!("a class type's head is a class: {head:?}")
        };
        let args: Vec<RealizedTy> = args
            .iter()
            .filter_map(|arg| RealizedTy::try_from(arg).ok())
            .collect();
        let Ok(fields) = class.buildable_fields() else {
            return Ok(JsonClass::RuntimeOwned);
        };
        let fields = fields
            .iter()
            .map(|field| {
                let ty = match &field.runtime_type {
                    Some(runtime) => RuntimeTy::from(&runtime.ty),
                    None => field
                        .field_template
                        .substitute(&args, self.vm)
                        .map_or_else(|_| field.field_type.clone(), |ty| RuntimeTy::from(&ty)),
                };
                JsonField {
                    name: field.name.clone(),
                    alias: field.alias.clone(),
                    skip: field.skip,
                    ty,
                }
            })
            .collect();
        Ok(JsonClass::Fields(fields))
    }

    fn variants(&self, head: &TypeHead) -> Result<Vec<JsonVariant>, OutputReject> {
        let Object::Enum(enm) = self.vm.get_object(head.ptr()) else {
            unreachable!("an enum type's head is an enum: {head:?}")
        };
        Ok(enm
            .variants
            .iter()
            .map(|variant| JsonVariant {
                name: variant.name.clone(),
                skip: variant.skip,
            })
            .collect())
    }

    fn alias_target(&self, head: &TypeHead) -> Result<RuntimeTy, OutputReject> {
        let target = self
            .vm
            .type_alias_definition(head.ptr())
            .unwrap_or_else(|| unreachable!("a type alias's head is a type alias: {head:?}"));
        Ok(RuntimeTy::from(target))
    }

    fn media(&self, head: &TypeHead) -> bool {
        self.vm
            .class_media(*head)
            .is_some_and(|kind| !self.decoding || kind != baml_type::MediaKind::Generic)
    }

    fn opaque(&self, ty: &RuntimeTy) -> Result<JsonStatus, OutputReject> {
        match ty {
            _ if self.decoding => Ok(JsonStatus::Json),
            RuntimeTy::Class(..) => Ok(JsonStatus::Json),
            RuntimeTy::Interface(..) => Err(OutputReject::Interface(ty.to_string())),
            _ => Err(OutputReject::Unknown(ty.to_string())),
        }
    }

    fn check(&self, ty: &RuntimeTy) -> Result<(), OutputReject> {
        match ty {
            _ if self.decoding => Ok(()),
            RuntimeTy::EnumVariant(..) => Err(OutputReject::Unrenderable(ty.to_string())),
            _ => Ok(()),
        }
    }

    fn shape(&self, ty: &RuntimeTy) -> Result<Option<RuntimeTy>, OutputReject> {
        if self.decoding {
            return Ok(None);
        }
        let Ok(ty) = RealizedTy::try_from(ty) else {
            return Ok(None);
        };
        Ok(crate::llm_shape::llm_shape(self.vm, &ty)
            .ok()
            .flatten()
            .map(|shape| RuntimeTy::from(&shape)))
    }
}
