//! Flat Format v7 `EncodeDynamic` / `FromDynamic` implementations for inline
//! scalars and leaf values (`i64`, `f64`, `bool`, `String`, `Vec<u8>`,
//! `BigInt`, `()`, `Option<T>`, `Value`, `Infallible`).
//!
//! Because every Format v7 wire slot is already self-describing and flat,
//! `EncodeDynamic` is identical to `Encode` and `FromDynamic` simply checks
//! the slot tag before decoding. Composite containers (`ListRef`, `MapRef`,
//! `TupleRef`, `FutureRef`, `FnRef`) implement these traits in `handles.rs`.

use std::{convert::Infallible, sync::Arc};

use num_bigint::BigInt;

use super::{
    DecodeError, Handle, Reader, Writer,
    codec::{Encode, EncodeDynamic, FromDynamic},
    library::Linked,
    realized_ty::RealizedTy,
    tag,
    value::{Value, decode_dynamic, encode_dynamic, ref_handle_value},
};

#[inline]
fn tagged(r: &mut Reader<'_>, want: u8) -> Result<bool, DecodeError> {
    Ok(r.u8()? == want)
}

macro_rules! scalar {
    ($ty:ty, $tag:ident, $read:ident) => {
        impl EncodeDynamic for $ty {
            #[inline]
            fn encode_dynamic(&self, w: &mut Writer<'_>) {
                self.encode(w);
            }
        }
        impl FromDynamic for $ty {
            #[inline]
            fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
                Ok(if tagged(r, tag::$tag)? {
                    Some(r.$read()?)
                } else {
                    None
                })
            }
        }
    };
}

scalar!(i64, INT, i64);
scalar!(bool, BOOL, bool);

impl EncodeDynamic for f64 {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}
impl FromDynamic for f64 {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(match r.u8()? {
            tag::FLOAT => Some(r.f64()?),
            #[allow(clippy::cast_precision_loss)]
            tag::INT => Some(r.i64()? as f64),
            _ => None,
        })
    }
}

impl EncodeDynamic for str {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl EncodeDynamic for String {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_string(self);
    }
}
impl FromDynamic for String {
    #[inline]
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(if tagged(r, tag::STRING)? {
            Some(r.string()?)
        } else {
            None
        })
    }
}

impl EncodeDynamic for BigInt {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_bigint(self);
    }
}
impl FromDynamic for BigInt {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(match r.u8()? {
            tag::BIGINT => Some(r.bigint()?),
            tag::INT => Some(BigInt::from(r.i64()?)),
            _ => None,
        })
    }
}

impl EncodeDynamic for [u8] {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl EncodeDynamic for Vec<u8> {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl FromDynamic for Vec<u8> {
    #[inline]
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(if tagged(r, tag::BYTES)? {
            Some(r.bytes()?)
        } else {
            None
        })
    }
}

impl EncodeDynamic for () {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_null();
    }
}
impl FromDynamic for () {
    #[inline]
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(tagged(r, tag::NULL)?.then_some(()))
    }
}

impl FromDynamic for Infallible {
    #[inline]
    fn from_dynamic(_r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(None)
    }
}

impl<T: EncodeDynamic> EncodeDynamic for Option<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        match self {
            Some(value) => value.encode_dynamic(w),
            None => w.slot_null(),
        }
    }
}
impl<T: FromDynamic> FromDynamic for Option<T> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let start = r.position();
        let b = r.u8()?;
        if b == tag::NULL || b == tag::OMITTED {
            return Ok(Some(None));
        }
        r.seek(start);
        Ok(T::from_dynamic(r)?.map(Some))
    }

    fn from_resolved_handle(
        linked: Arc<Linked>,
        handle: Handle,
        kind: u8,
        rtid: u32,
        actual: Arc<RealizedTy>,
    ) -> Result<Self, DecodeError> {
        T::from_resolved_handle(linked, handle, kind, rtid, actual).map(Some)
    }
}

impl<T: EncodeDynamic + ?Sized> EncodeDynamic for &T {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        (**self).encode_dynamic(w);
    }
}

impl<T: FromDynamic> FromDynamic for Box<T> {
    #[inline]
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(T::from_dynamic(r)?.map(Box::new))
    }

    fn from_resolved_handle(
        linked: Arc<Linked>,
        handle: Handle,
        kind: u8,
        rtid: u32,
        actual: Arc<RealizedTy>,
    ) -> Result<Self, DecodeError> {
        T::from_resolved_handle(linked, handle, kind, rtid, actual).map(Box::new)
    }
}

impl EncodeDynamic for Value {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        encode_dynamic(self, w);
    }
}
impl FromDynamic for Value {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        decode_dynamic(r).map(Some)
    }

    fn from_resolved_handle(
        linked: Arc<Linked>,
        handle: Handle,
        kind: u8,
        rtid: u32,
        actual: Arc<RealizedTy>,
    ) -> Result<Self, DecodeError> {
        Ok(ref_handle_value(&linked, handle, kind, rtid, Some(actual)))
    }
}
