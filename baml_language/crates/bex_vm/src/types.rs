use bex_vm_types::{
    Object,
    types::{Function, FunctionType, ObjectType},
};

use crate::errors::VmInternalError;

pub trait ObjectTrait {
    fn as_function(&self) -> Result<&Function, VmInternalError>;
    fn as_callable(&self) -> Result<&Function, VmInternalError>;
    fn as_string(&self) -> Result<&bex_vm_types::BexStr, VmInternalError>;
    fn as_string_mut(&mut self) -> Result<&mut bex_vm_types::BexStr, VmInternalError>;
}

#[allow(unsafe_code)]
impl ObjectTrait for Object {
    #[inline]
    fn as_function(&self) -> Result<&Function, VmInternalError> {
        match self {
            Object::Function(function) => Ok(function),
            _ => Err(VmInternalError::TypeError {
                expected: FunctionType::Any.into(),
                got: ObjectType::of(self).into(),
            }),
        }
    }

    #[inline]
    fn as_callable(&self) -> Result<&Function, VmInternalError> {
        match self {
            Object::Function(f) => Ok(f),
            Object::Closure(closure) => {
                let func_obj: &Object = unsafe { closure.function.get() };
                func_obj.as_function()
            }
            Object::BoundMethod(bm) => {
                let func_obj: &Object = unsafe { bm.function.get() };
                func_obj.as_function()
            }
            _ => Err(VmInternalError::TypeError {
                expected: FunctionType::Any.into(),
                got: ObjectType::of(self).into(),
            }),
        }
    }

    fn as_string(&self) -> Result<&bex_vm_types::BexStr, VmInternalError> {
        let Self::String(str) = self else {
            return Err(VmInternalError::TypeError {
                expected: ObjectType::String.into(),
                got: ObjectType::of(self).into(),
            });
        };

        Ok(str)
    }

    fn as_string_mut(&mut self) -> Result<&mut bex_vm_types::BexStr, VmInternalError> {
        let Self::String(str) = self else {
            return Err(VmInternalError::TypeError {
                expected: ObjectType::String.into(),
                got: ObjectType::of(self).into(),
            });
        };

        Ok(str)
    }
}
