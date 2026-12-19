use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{heap_ptr::HeapPtr, types::Value};

#[derive(Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct FloatBits(u64);

impl FloatBits {
    #[must_use]
    pub const fn new(value: f64) -> Self {
        Self(value.to_bits())
    }

    #[must_use]
    pub const fn get(self) -> f64 {
        f64::from_bits(self.0)
    }
}

impl fmt::Debug for FloatBits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.get(), f)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ConstValue {
    OmittedArg,
    Null,
    Int(i64),
    Float(FloatBits),
    Bool(bool),
    Object(crate::ObjectIndex),
    Type(crate::TyTemplate),
    ClassWithTypeArgs {
        class_obj: crate::ObjectIndex,
        type_args_templates: Vec<crate::TyTemplate>,
    },
    Literal(baml_base::Literal),
}

impl ConstValue {
    pub fn to_value<F>(&self, resolve: F) -> Value
    where
        F: Fn(crate::ObjectIndex) -> HeapPtr,
    {
        match self {
            ConstValue::OmittedArg => Value::OMITTED_ARG,
            ConstValue::Null => Value::NULL,
            ConstValue::Int(v) => Value::try_inline_int(*v).unwrap_or_else(|| {
                panic!(
                    "ConstValue::Int {v} has no inline encoding and must be heap-boxed \
                     at engine load time (box_compile_time_constants), not resolved via to_value"
                )
            }),
            ConstValue::Float(f) => Value::try_inline_float(f.get()).unwrap_or_else(|| {
                panic!(
                    "ConstValue::Float {f:?} has no inline encoding and must be heap-boxed \
                     at engine load time (box_compile_time_constants), not resolved via to_value"
                )
            }),
            ConstValue::Bool(v) => Value::bool(*v),
            ConstValue::Object(idx) => Value::object(resolve(*idx)),
            ConstValue::Type(_) => {
                panic!(
                    "ConstValue::Type must not be pre-resolved via to_value — \
                     use the LoadType instruction instead"
                )
            }
            ConstValue::ClassWithTypeArgs { .. } => {
                panic!(
                    "ConstValue::ClassWithTypeArgs must not be pre-resolved via to_value — \
                     use the IsType instruction instead"
                )
            }
            ConstValue::Literal(_) => {
                panic!(
                    "ConstValue::Literal must not be pre-resolved via to_value — \
                     use the IsType instruction instead"
                )
            }
        }
    }
}
