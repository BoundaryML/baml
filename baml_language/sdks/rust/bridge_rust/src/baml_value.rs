use std::convert::Infallible;

use num_bigint::BigInt;

use crate::{
    DecodeError,
    baml_value::internal::{EncodeError, Encoder, HostThrow},
    decode::unwrap,
    wire::{self, baml_outbound_value::Value as Out, inbound_value::Value as In},
};

pub trait BamlValue: internal::__BamlValuePrivate {}

impl<T: internal::__BamlValuePrivate> BamlValue for T {}

#[doc(hidden)]
pub mod internal {
    use std::borrow::Cow;

    use crate::{DecodeError, wire};
    pub use crate::{
        encode::{EncodeError, Encoder},
        host_value::HostThrow,
        spec::RuntimeInstance,
    };

    pub trait Reference {
        fn reference(&self) -> &RuntimeInstance;
    }

    pub trait __BamlValuePrivate: Sized {
        fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError>;
        fn to_baml_in(
            &self,
            _slot: &wire::BamlTy,
            encoder: &mut Encoder,
        ) -> Result<wire::InboundValue, EncodeError> {
            self.to_baml(encoder)
        }
        fn throw_in(
            &self,
            slot: &wire::BamlTy,
            encoder: &mut Encoder,
        ) -> Result<HostThrow, EncodeError> {
            self.to_baml_in(slot, encoder).map(HostThrow::Thrown)
        }
        fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError>;
        fn baml_ty() -> wire::BamlTy;
    }

    pub fn type_alias_ty(fqn: &str) -> wire::BamlTy {
        wire::BamlTy {
            ty: Some(wire::baml_ty::Ty::TypeAlias(wire::BamlTyTypeAlias {
                head: Some(wire::baml_ty_type_alias::Head::Name(fqn.to_string())),
                type_args: Vec::new(),
            })),
        }
    }

    pub fn class_ty(fqn: &str, type_args: Vec<wire::BamlTy>) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::ClassTy(wire::BamlTyClass {
            head: Some(wire::baml_ty_class::Head::Name(fqn.to_string())),
            type_args,
        }))
    }

    pub fn enum_ty(fqn: &str) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Enum(wire::BamlTyEnum {
            head: Some(wire::baml_ty_enum::Head::Name(fqn.to_string())),
        }))
    }

    pub fn union_ty(options: Vec<wire::BamlTy>) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Union(wire::BamlTyUnion { options }))
    }

    pub fn literal_string_ty(value: &str) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Literal(wire::BamlTyLiteral {
            literal: Some(wire::baml_ty_literal::Literal::StringValue(
                value.to_string(),
            )),
        }))
    }

    pub fn list_item_slot<T: __BamlValuePrivate>(slot: &wire::BamlTy) -> Cow<'_, wire::BamlTy> {
        use wire::baml_ty::Ty;
        let item = match slot.ty.as_ref() {
            Some(Ty::List(list)) => list.item.as_deref(),
            _ => None,
        };
        item.map_or_else(
            || mismatched_slot::<Vec<T>>(slot, T::baml_ty()),
            Cow::Borrowed,
        )
    }

    pub fn tuple_element_slot<Tuple: __BamlValuePrivate, T: __BamlValuePrivate>(
        slot: &wire::BamlTy,
        index: usize,
    ) -> Cow<'_, wire::BamlTy> {
        use wire::baml_ty::Ty;
        let element = match slot.ty.as_ref() {
            Some(Ty::Tuple(tuple)) => tuple.items.get(index),
            _ => None,
        };
        element.map_or_else(
            || mismatched_slot::<Tuple>(slot, T::baml_ty()),
            Cow::Borrowed,
        )
    }

    pub fn map_value_slot<V: __BamlValuePrivate>(slot: &wire::BamlTy) -> Cow<'_, wire::BamlTy> {
        use wire::baml_ty::Ty;
        let value = match slot.ty.as_ref() {
            Some(Ty::Map(map)) => map.value.as_deref(),
            _ => None,
        };
        value.map_or_else(
            || mismatched_slot::<crate::Map<String, V>>(slot, V::baml_ty()),
            Cow::Borrowed,
        )
    }

    pub fn optional_inner_slot<T: __BamlValuePrivate>(
        slot: &wire::BamlTy,
    ) -> Cow<'_, wire::BamlTy> {
        use wire::baml_ty::Ty;
        let is_null = |ty: &wire::BamlTy| {
            matches!(
                ty.ty,
                Some(Ty::Primitive(wire::BamlTyPrimitive { kind }))
                    if kind == wire::BamlTyPrimitiveKind::BamlTyPrimitiveNull as i32
            )
        };
        match slot.ty.as_ref() {
            Some(Ty::Optional(optional)) => optional.inner.as_deref().map_or_else(
                || mismatched_slot::<Option<T>>(slot, T::baml_ty()),
                Cow::Borrowed,
            ),
            Some(Ty::Union(union)) if union.options.iter().any(is_null) => {
                let rest: Vec<_> = union.options.iter().filter(|ty| !is_null(ty)).collect();
                match rest.as_slice() {
                    [] => mismatched_slot::<Option<T>>(slot, T::baml_ty()),
                    [only] => Cow::Borrowed(*only),
                    _ => Cow::Owned(union_ty(rest.into_iter().cloned().collect())),
                }
            }
            _ => mismatched_slot::<Option<T>>(slot, T::baml_ty()),
        }
    }

    pub fn class_slot_args<C: __BamlValuePrivate>(
        slot: &wire::BamlTy,
        fqn: &str,
        arity: usize,
    ) -> Vec<wire::BamlTy> {
        use wire::baml_ty::Ty;
        let class_args = |ty: &wire::BamlTy| match ty.ty.as_ref() {
            Some(Ty::ClassTy(class))
                if matches!(&class.head, Some(wire::baml_ty_class::Head::Name(name)) if name == fqn)
                    && class.type_args.len() == arity =>
            {
                Some(class.type_args.clone())
            }
            _ => None,
        };
        class_args(slot).unwrap_or_else(|| {
            let own = C::baml_ty();
            let args = class_args(&own).unwrap_or_else(|| {
                unreachable!("a generated class's own type is that class: {own:?}")
            });
            mismatched_slot::<C>(slot, own);
            args
        })
    }

    pub fn union_slot_options<U: __BamlValuePrivate>(
        slot: &wire::BamlTy,
        arity: usize,
    ) -> Cow<'_, [wire::BamlTy]> {
        use wire::baml_ty::Ty;
        let options = |ty: &wire::BamlTy| match ty.ty.as_ref() {
            Some(Ty::Union(union)) if union.options.len() == arity => Some(union.options.clone()),
            _ => None,
        };
        match slot.ty.as_ref() {
            Some(Ty::Union(union)) if union.options.len() == arity => {
                Cow::Borrowed(union.options.as_slice())
            }
            _ => {
                let own = U::baml_ty();
                let own_options = options(&own).unwrap_or_else(|| {
                    unreachable!("a generated union enum's own type is its union: {own:?}")
                });
                mismatched_slot::<U>(slot, own);
                Cow::Owned(own_options)
            }
        }
    }

    fn mismatched_slot<T>(slot: &wire::BamlTy, own: wire::BamlTy) -> Cow<'_, wire::BamlTy> {
        debug_assert!(
            false,
            "slot {slot:?} does not describe a `{}`",
            std::any::type_name::<T>()
        );
        Cow::Owned(own)
    }

    pub fn primitive_ty(kind: wire::BamlTyPrimitiveKind) -> wire::BamlTy {
        super::primitive_ty(kind)
    }

    pub fn literal_ty(literal: wire::baml_ty_literal::Literal) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Literal(wire::BamlTyLiteral {
            literal: Some(literal),
        }))
    }

    pub fn enum_variant_ty(fqn: &str, variant: &str) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::EnumVariant(wire::BamlTyEnumVariant {
            head: Some(wire::baml_ty_enum_variant::Head::Name(fqn.to_string())),
            variant: variant.to_string(),
        }))
    }

    pub fn list_ty(item: wire::BamlTy) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::List(Box::new(wire::BamlTyList {
            item: Some(Box::new(item)),
        })))
    }

    pub fn tuple_ty(items: Vec<wire::BamlTy>) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Tuple(wire::BamlTyTuple { items }))
    }

    pub fn map_ty(key: wire::BamlTy, value: wire::BamlTy) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Map(Box::new(wire::BamlTyMap {
            key: Some(Box::new(key)),
            value: Some(Box::new(value)),
        })))
    }

    pub fn optional_ty(inner: wire::BamlTy) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Optional(Box::new(
            wire::BamlTyOptional {
                inner: Some(Box::new(inner)),
            },
        )))
    }

    pub fn media_ty(kind: wire::BamlTyMediaKind) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Media(wire::BamlTyMedia {
            kind: kind as i32,
        }))
    }

    pub fn interface_ty(
        fqn: &str,
        type_args: Vec<wire::BamlTy>,
        bindings: Vec<(&str, wire::BamlTy)>,
    ) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Interface(wire::BamlTyInterface {
            head: Some(wire::baml_ty_interface::Head::Name(fqn.to_string())),
            type_args,
            bindings: bindings
                .into_iter()
                .map(|(name, ty)| wire::BamlTyAssociatedBinding {
                    name: name.to_string(),
                    ty: Some(ty),
                })
                .collect(),
        }))
    }

    pub fn function_param(optional: Option<&str>, ty: wire::BamlTy) -> wire::BamlTyFunctionParam {
        wire::BamlTyFunctionParam {
            name: optional.map(str::to_string),
            ty: Some(ty),
            mode: if optional.is_some() {
                wire::BamlTyFunctionParamMode::Optional as i32
            } else {
                wire::BamlTyFunctionParamMode::Required as i32
            },
        }
    }

    pub fn function_ty(
        params: Vec<wire::BamlTyFunctionParam>,
        ret: wire::BamlTy,
        throws: wire::BamlTy,
    ) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Function(Box::new(
            wire::BamlTyFunction {
                generic_params: Vec::new(),
                params,
                ret: Some(Box::new(ret)),
                throws: Some(Box::new(throws)),
            },
        )))
    }

    pub fn future_ty(value: wire::BamlTy, error: wire::BamlTy) -> wire::BamlTy {
        super::wire_ty(wire::baml_ty::Ty::Future(Box::new(wire::BamlTyFuture {
            value: Some(Box::new(value)),
            error: Some(Box::new(error)),
        })))
    }

    pub fn leaf_ty(ty: wire::baml_ty::Ty) -> wire::BamlTy {
        super::wire_ty(ty)
    }
}

use internal::__BamlValuePrivate;

fn inbound(value: In) -> wire::InboundValue {
    wire::InboundValue {
        value_type: None,
        value: Some(value),
    }
}

fn wire_ty(ty: wire::baml_ty::Ty) -> wire::BamlTy {
    wire::BamlTy { ty: Some(ty) }
}

fn primitive_ty(kind: wire::BamlTyPrimitiveKind) -> wire::BamlTy {
    wire_ty(wire::baml_ty::Ty::Primitive(wire::BamlTyPrimitive {
        kind: kind as i32,
    }))
}

fn inbound_null() -> wire::InboundValue {
    wire::InboundValue {
        value_type: None,
        value: None,
    }
}

pub(crate) fn wire_variant_kind(v: &wire::BamlOutboundValue) -> &'static str {
    match &v.value {
        None => "null",
        Some(Out::NullValue(_)) => "null",
        Some(Out::StringValue(_)) => "string",
        Some(Out::IntValue(_)) => "int",
        Some(Out::FloatValue(_)) => "float",
        Some(Out::BoolValue(_)) => "bool",
        Some(Out::ClassValue(_)) => "class",
        Some(Out::EnumValue(_)) => "enum",
        Some(Out::LiteralValue(_)) => "literal",
        Some(Out::ListValue(_)) => "list",
        Some(Out::TupleValue(_)) => "tuple",
        Some(Out::MapValue(_)) => "map",
        Some(Out::UnionVariantValue(_)) => "union variant",
        Some(Out::HandleValue(_)) => "handle",
        Some(Out::MediaValue(_)) => "media",
        Some(Out::PromptAstValue(_)) => "prompt ast",
        Some(Out::Uint8arrayValue(_)) => "uint8array",
        Some(Out::BigintValue(_)) => "bigint",
        Some(Out::TyValue(_)) => "type",
    }
}

fn wrong_type(expected: &'static str, v: wire::BamlOutboundValue) -> DecodeError {
    let error = DecodeError::WrongType {
        expected,
        got: wire_variant_kind(&v),
    };
    crate::outbound::release(v);
    error
}

fn decode_entries<K: BamlMapKey, V: __BamlValuePrivate, M: FromIterator<(K, V)>>(
    entries: Vec<wire::BamlOutboundMapEntry>,
) -> Result<M, DecodeError> {
    let mut entries = entries.into_iter();
    let decoded = entries
        .by_ref()
        .map(|entry| {
            let key = match K::from_baml_key(&entry.key) {
                Ok(key) => key,
                Err(error) => {
                    entry.value.into_iter().for_each(crate::outbound::release);
                    return Err(error);
                }
            };
            Ok((key, V::from_baml(entry.value.unwrap_or_default())?))
        })
        .collect();
    entries
        .filter_map(|entry| entry.value)
        .for_each(crate::outbound::release);
    decoded
}

pub struct OutboundItems(std::vec::IntoIter<wire::BamlOutboundValue>);

impl OutboundItems {
    pub(crate) fn new(items: Vec<wire::BamlOutboundValue>) -> Self {
        Self(items.into_iter())
    }
}

impl Iterator for OutboundItems {
    type Item = wire::BamlOutboundValue;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl Drop for OutboundItems {
    fn drop(&mut self) {
        self.0.by_ref().for_each(crate::outbound::release);
    }
}

impl __BamlValuePrivate for i64 {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound(In::IntValue(*self)))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::IntValue(i)) => Ok(i),
            _ => Err(wrong_type("int", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveInt)
    }
}

impl __BamlValuePrivate for f64 {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound(In::FloatValue(*self)))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::FloatValue(f)) => Ok(f),
            _ => Err(wrong_type("float", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveFloat)
    }
}

impl __BamlValuePrivate for bool {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound(In::BoolValue(*self)))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::BoolValue(b)) => Ok(b),
            _ => Err(wrong_type("bool", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveBool)
    }
}

impl __BamlValuePrivate for String {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound(In::StringValue(self.clone())))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::StringValue(s)) => Ok(s),
            _ => Err(wrong_type("string", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveString)
    }
}

impl __BamlValuePrivate for () {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound_null())
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            None | Some(Out::NullValue(_)) => Ok(()),
            _ => Err(wrong_type("null", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveNull)
    }
}

impl __BamlValuePrivate for Vec<u8> {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound(In::Uint8arrayValue(self.clone())))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::Uint8arrayValue(bytes)) => Ok(bytes),
            _ => Err(wrong_type("uint8array", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveBytes)
    }
}

impl __BamlValuePrivate for BigInt {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(inbound(In::BigintValue(format!("{self:x}"))))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::BigintValue(s)) => BigInt::parse_bytes(s.as_bytes(), 16)
                .ok_or(DecodeError::InvalidBigint { len: s.len() }),
            _ => Err(wrong_type("bigint", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveBigint)
    }
}

impl<T: __BamlValuePrivate> __BamlValuePrivate for Option<T> {
    fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        match self {
            None => Ok(inbound_null()),
            Some(v) => v.to_baml(encoder),
        }
    }

    fn to_baml_in(
        &self,
        slot: &wire::BamlTy,
        encoder: &mut Encoder,
    ) -> Result<wire::InboundValue, EncodeError> {
        match self {
            None => Ok(inbound_null()),
            Some(v) => v.to_baml_in(&internal::optional_inner_slot::<T>(slot), encoder),
        }
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let unwrapped = unwrap(v.clone());
        match unwrapped.value {
            None | Some(Out::NullValue(_)) => Ok(None),
            _ => T::from_baml(v).map(Some),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        wire_ty(wire::baml_ty::Ty::Optional(Box::new(
            wire::BamlTyOptional {
                inner: Some(Box::new(T::baml_ty())),
            },
        )))
    }
}

impl<T: __BamlValuePrivate> __BamlValuePrivate for Vec<T> {
    fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        self.to_baml_in(&Self::baml_ty(), encoder)
    }

    fn to_baml_in(
        &self,
        slot: &wire::BamlTy,
        encoder: &mut Encoder,
    ) -> Result<wire::InboundValue, EncodeError> {
        let item = internal::list_item_slot::<T>(slot);
        let values = encoder.nested(|encoder| {
            self.iter()
                .map(|value| value.to_baml_in(&item, encoder))
                .collect::<Result<_, _>>()
        })?;
        Ok(wire::InboundValue {
            value_type: Some(slot.clone()),
            value: Some(In::ListValue(wire::InboundListValue { values })),
        })
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::ListValue(list)) => {
                OutboundItems::new(list.items).map(T::from_baml).collect()
            }
            _ => Err(wrong_type("list", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        wire_ty(wire::baml_ty::Ty::List(Box::new(wire::BamlTyList {
            item: Some(Box::new(T::baml_ty())),
        })))
    }
}

pub const MAX_TUPLE_ARITY: usize = 32;

macro_rules! impl_baml_tuple {
    ($len:literal; $($name:ident : $idx:tt),+) => {
        impl<$($name: __BamlValuePrivate),+> __BamlValuePrivate for ($($name,)+) {
            fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
                self.to_baml_in(&Self::baml_ty(), encoder)
            }

            fn to_baml_in(
                &self,
                slot: &wire::BamlTy,
                encoder: &mut Encoder,
            ) -> Result<wire::InboundValue, EncodeError> {
                let values = encoder.nested(|encoder| {
                    Ok(vec![$(
                        self.$idx.to_baml_in(
                            &internal::tuple_element_slot::<Self, $name>(slot, $idx),
                            encoder,
                        )?
                    ),+])
                })?;
                Ok(wire::InboundValue {
                    value_type: Some(slot.clone()),
                    value: Some(In::ListValue(wire::InboundListValue { values })),
                })
            }

            fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
                let v = unwrap(v);
                match v.value {
                    Some(Out::TupleValue(tuple)) if tuple.items.len() == $len => {
                        let mut items = OutboundItems::new(tuple.items);
                        Ok(($(
                            $name::from_baml(items.next().expect("length checked"))?,
                        )+))
                    }
                    _ => Err(wrong_type(concat!($len, "-tuple"), v)),
                }
            }

            fn baml_ty() -> wire::BamlTy {
                wire_ty(wire::baml_ty::Ty::Tuple(wire::BamlTyTuple {
                    items: vec![$($name::baml_ty()),+],
                }))
            }
        }
    };
}

macro_rules! impl_baml_tuples {
    ([$($done:ident : $done_idx:tt),*]) => {};
    ([$($done:ident : $done_idx:tt),*] ($name:ident $idx:tt $len:literal) $($rest:tt)*) => {
        impl_baml_tuple!($len; $($done: $done_idx,)* $name: $idx);
        impl_baml_tuples!([$($done: $done_idx,)* $name: $idx] $($rest)*);
    };
}

impl_baml_tuples!([]
    (A0 0 1) (A1 1 2) (A2 2 3) (A3 3 4) (A4 4 5) (A5 5 6) (A6 6 7) (A7 7 8) (A8 8 9)
    (A9 9 10) (A10 10 11) (A11 11 12) (A12 12 13) (A13 13 14) (A14 14 15) (A15 15 16)
    (A16 16 17) (A17 17 18) (A18 18 19) (A19 19 20) (A20 20 21) (A21 21 22) (A22 22 23)
    (A23 23 24) (A24 24 25) (A25 25 26) (A26 26 27) (A27 27 28) (A28 28 29) (A29 29 30)
    (A30 30 31) (A31 31 32)
);

pub trait BamlMapKey: Sized + Eq + std::hash::Hash {
    fn to_baml_key(&self) -> wire::inbound_map_entry::Key;
    fn from_baml_key(key: &str) -> Result<Self, DecodeError>;
    fn baml_key_ty() -> wire::BamlTy;
}

impl BamlMapKey for String {
    fn to_baml_key(&self) -> wire::inbound_map_entry::Key {
        wire::inbound_map_entry::Key::StringKey(self.clone())
    }

    fn from_baml_key(key: &str) -> Result<Self, DecodeError> {
        Ok(key.to_string())
    }

    fn baml_key_ty() -> wire::BamlTy {
        primitive_ty(wire::BamlTyPrimitiveKind::BamlTyPrimitiveString)
    }
}

fn encode_map<'a, K: BamlMapKey + 'a, V: __BamlValuePrivate + 'a>(
    entries: impl IntoIterator<Item = (&'a K, &'a V)>,
    slot: &wire::BamlTy,
    encoder: &mut Encoder,
) -> Result<wire::InboundValue, EncodeError> {
    let value_slot = internal::map_value_slot::<V>(slot);
    let entries = encoder.nested(|encoder| {
        entries
            .into_iter()
            .map(|(k, v)| {
                Ok(wire::InboundMapEntry {
                    key: Some(k.to_baml_key()),
                    value: Some(v.to_baml_in(&value_slot, encoder)?),
                })
            })
            .collect::<Result<_, _>>()
    })?;
    Ok(wire::InboundValue {
        value_type: Some(slot.clone()),
        value: Some(In::MapValue(wire::InboundMapValue { entries })),
    })
}

impl<K: BamlMapKey, V: __BamlValuePrivate> __BamlValuePrivate for indexmap::IndexMap<K, V> {
    fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        self.to_baml_in(&Self::baml_ty(), encoder)
    }

    fn to_baml_in(
        &self,
        slot: &wire::BamlTy,
        encoder: &mut Encoder,
    ) -> Result<wire::InboundValue, EncodeError> {
        encode_map(self, slot, encoder)
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::MapValue(map)) => decode_entries(map.entries),
            _ => Err(wrong_type("map", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        wire_ty(wire::baml_ty::Ty::Map(Box::new(wire::BamlTyMap {
            key: Some(Box::new(K::baml_key_ty())),
            value: Some(Box::new(V::baml_ty())),
        })))
    }
}

impl<K: BamlMapKey, V: __BamlValuePrivate> __BamlValuePrivate for std::collections::HashMap<K, V> {
    fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        self.to_baml_in(&Self::baml_ty(), encoder)
    }

    fn to_baml_in(
        &self,
        slot: &wire::BamlTy,
        encoder: &mut Encoder,
    ) -> Result<wire::InboundValue, EncodeError> {
        encode_map(self, slot, encoder)
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        let v = unwrap(v);
        match v.value {
            Some(Out::MapValue(map)) => decode_entries(map.entries),
            _ => Err(wrong_type("map", v)),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        wire_ty(wire::baml_ty::Ty::Map(Box::new(wire::BamlTyMap {
            key: Some(Box::new(K::baml_key_ty())),
            value: Some(Box::new(V::baml_ty())),
        })))
    }
}

impl<T: __BamlValuePrivate> __BamlValuePrivate for Box<T> {
    fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        self.as_ref().to_baml(encoder)
    }

    fn to_baml_in(
        &self,
        slot: &wire::BamlTy,
        encoder: &mut Encoder,
    ) -> Result<wire::InboundValue, EncodeError> {
        self.as_ref().to_baml_in(slot, encoder)
    }

    fn throw_in(
        &self,
        slot: &wire::BamlTy,
        encoder: &mut Encoder,
    ) -> Result<HostThrow, EncodeError> {
        self.as_ref().throw_in(slot, encoder)
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        T::from_baml(v).map(Box::new)
    }

    fn baml_ty() -> wire::BamlTy {
        T::baml_ty()
    }
}

impl __BamlValuePrivate for Infallible {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        match *self {}
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, DecodeError> {
        Err(wrong_type("never", v))
    }

    fn baml_ty() -> wire::BamlTy {
        wire_ty(wire::baml_ty::Ty::Never(wire::BamlTyNever {}))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionalArg<T> {
    Unset,
    Set(T),
}

impl<T> From<T> for OptionalArg<T> {
    fn from(value: T) -> Self {
        OptionalArg::Set(value)
    }
}
