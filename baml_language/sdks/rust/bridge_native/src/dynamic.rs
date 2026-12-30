//! Flat Format v7 `EncodeDynamic` / `FromDynamic` implementations.
//!
//! Because every Format v7 wire slot is already self-describing and flat,
//! `EncodeDynamic` is identical to `Encode` and `FromDynamic` simply checks
//! the slot tag / handle kind before adopting ownership.

use std::convert::Infallible;

use num_bigint::BigInt;

use super::{
    DecodeError, Map, Reader, Writer,
    codec::{BamlType, Encode, EncodeDynamic, FromDynamic},
    handles::{handle_kind, try_read_ref_handle_dynamic},
    tag,
    value::{Value, decode_dynamic, encode_dynamic},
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
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let start = r.position();
        if r.u8()? == tag::STRING {
            return Ok(Some(r.string()?));
        }
        r.seek(start);
        if let Some(h) = try_read_ref_handle_dynamic(r, handle_kind::STRING)? {
            return h
                .read_string_utf8()
                .map(Some)
                .map_err(|_| DecodeError::WrongType {
                    expected: "string",
                    got: "unreadable string handle",
                });
        }
        Ok(None)
    }
}

impl EncodeDynamic for BigInt {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_bigint(self);
    }
}
impl FromDynamic for BigInt {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let start = r.position();
        match r.u8()? {
            tag::BIGINT => return Ok(Some(r.bigint()?)),
            tag::INT => return Ok(Some(BigInt::from(r.i64()?))),
            _ => r.seek(start),
        }
        if let Some(h) = try_read_ref_handle_dynamic(r, handle_kind::BIGINT)? {
            return h
                .read_bigint()
                .map(Some)
                .map_err(|_| DecodeError::WrongType {
                    expected: "bigint",
                    got: "unreadable bigint handle",
                });
        }
        Ok(None)
    }
}

impl EncodeDynamic for Vec<u8> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.slot_bytes(self);
    }
}
impl FromDynamic for Vec<u8> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let start = r.position();
        if r.u8()? == tag::BYTES {
            return Ok(Some(r.bytes()?));
        }
        r.seek(start);
        if let Some(h) = try_read_ref_handle_dynamic(r, handle_kind::BYTES)? {
            return h
                .read_bytes_all()
                .map(Some)
                .map_err(|_| DecodeError::WrongType {
                    expected: "bytes",
                    got: "unreadable bytes handle",
                });
        }
        Ok(None)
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
        if r.u8()? == tag::NULL {
            return Ok(Some(None));
        }
        r.seek(start);
        Ok(T::from_dynamic(r)?.map(Some))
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
}

impl<T: Encode + BamlType> EncodeDynamic for Vec<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        self.encode(w);
    }
}
impl<T: Encode + BamlType> EncodeDynamic for [T] {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        let tj = serde_json::json!({ "kind": "list", "of": T::baml_type() }).to_string();
        w.alloc_temp_typed(&tj, |w| {
            w.count(self.len());
            for item in self {
                item.encode(w);
            }
        });
    }
}
impl<T: FromDynamic> FromDynamic for Vec<T> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let Some(h) = try_read_ref_handle_dynamic(r, handle_kind::LIST)? else {
            return Ok(None);
        };
        let bytes = h
            .list_slice_bytes(0, u64::MAX)
            .map_err(|_| DecodeError::WrongType {
                expected: "list",
                got: "unreadable list handle",
            })?;
        let mut ir = Reader::new(&bytes, h.linked());
        let n = ir.count()?;
        let mut items = Vec::with_capacity(ir.capacity(n));
        for _ in 0..n {
            match T::from_dynamic(&mut ir)? {
                Some(item) => items.push(item),
                None => return Ok(None),
            }
        }
        Ok(Some(items))
    }
}

impl<K: Encode + BamlType, V: Encode + BamlType> EncodeDynamic for Map<K, V> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        let tj = serde_json::json!({
            "kind": "map",
            "key": K::baml_type(),
            "value": V::baml_type(),
        })
        .to_string();
        w.alloc_temp_typed(&tj, |w| {
            w.count(self.len());
            for (k, v) in self {
                k.encode(w);
                v.encode(w);
            }
        });
    }
}
impl<K: FromDynamic + std::hash::Hash + Eq, V: FromDynamic> FromDynamic for Map<K, V> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        let Some(h) = try_read_ref_handle_dynamic(r, handle_kind::MAP)? else {
            return Ok(None);
        };
        let bytes = h.map_entries_bytes().map_err(|_| DecodeError::WrongType {
            expected: "map",
            got: "unreadable map handle",
        })?;
        let mut ir = Reader::new(&bytes, h.linked());
        let n = ir.count()?;
        let mut map = Map::with_capacity(ir.capacity(n));
        for _ in 0..n {
            let (Some(k), Some(v)) = (K::from_dynamic(&mut ir)?, V::from_dynamic(&mut ir)?) else {
                return Ok(None);
            };
            map.insert(k, v);
        }
        Ok(Some(map))
    }
}

macro_rules! tuple {
    ($($t:ident $v:ident $i:tt),+) => {
        impl<$($t: Encode + BamlType),+> EncodeDynamic for ($($t,)+) {
            fn encode_dynamic(&self, w: &mut Writer<'_>) {
                self.encode(w);
            }
        }
        impl<$($t: FromDynamic),+> FromDynamic for ($($t,)+) {
            fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
                const ARITY: usize = [$($i),+].len();
                let Some(h) = try_read_ref_handle_dynamic(r, handle_kind::TUPLE)? else {
                    return Ok(None);
                };
                let bytes = h.tuple_elements_bytes().map_err(|_| DecodeError::WrongType {
                    expected: "tuple",
                    got: "unreadable tuple handle",
                })?;
                let mut ir = Reader::new(&bytes, h.linked());
                if ir.count()? != ARITY {
                    return Ok(None);
                }
                $(let Some($v) = $t::from_dynamic(&mut ir)? else { return Ok(None) };)+
                Ok(Some(($($v,)+)))
            }
        }
    };
}

macro_rules! tuples {
    (@step [$($acc_t:ident $acc_v:ident $acc_i:tt),*]) => {};
    (@step [$($acc_t:ident $acc_v:ident $acc_i:tt),*] $head_t:ident $head_v:ident $head_i:tt $(, $rest_t:ident $rest_v:ident $rest_i:tt)*) => {
        tuple!($($acc_t $acc_v $acc_i,)* $head_t $head_v $head_i);
        tuples!(@step [$($acc_t $acc_v $acc_i,)* $head_t $head_v $head_i] $($rest_t $rest_v $rest_i),*);
    };
    ($($t:ident $v:ident $i:tt),+ $(,)?) => {
        tuples!(@step [] $($t $v $i),+);
    };
}

tuples!(
    T0 t0 0, T1 t1 1, T2 t2 2, T3 t3 3, T4 t4 4, T5 t5 5, T6 t6 6, T7 t7 7,
    T8 t8 8, T9 t9 9, T10 t10 10, T11 t11 11, T12 t12 12, T13 t13 13, T14 t14 14, T15 t15 15,
    T16 t16 16, T17 t17 17, T18 t18 18, T19 t19 19, T20 t20 20, T21 t21 21, T22 t22 22, T23 t23 23,
    T24 t24 24, T25 t25 25, T26 t26 26, T27 t27 27, T28 t28 28, T29 t29 29, T30 t30 30, T31 t31 31,
);

impl EncodeDynamic for Value {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        encode_dynamic(self, w);
    }
}
impl FromDynamic for Value {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        decode_dynamic(r).map(Some)
    }
}
