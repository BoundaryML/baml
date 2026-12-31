//! The self-describing form of the Rust types every SDK uses (primitives,
//! `Option`, `Vec`, `Map`, tuples, [`Value`]), both ways. Generated classes,
//! enums and unions implement the same traits in generated code.
//!
//! These are what callbacks and function values cross with: BAML passes a
//! host function its arguments self-describing and takes its result the
//! same way, and a call through a function value is self-describing both
//! ways (`bex2_boundary/README.md`, "Host functions", "Calls through a
//! function value").

use std::convert::Infallible;

use num_bigint::BigInt;

use super::{
    DecodeError, Map, Reader, Writer,
    codec::{EncodeDynamic, FromDynamic},
    tag,
    value::{Value, decode_dynamic, encode_dynamic},
};

/// Reads the tag; `false` (nothing consumed beyond it) when it is not `want`.
#[inline]
fn tagged(r: &mut Reader<'_>, want: u8) -> Result<bool, DecodeError> {
    Ok(r.u8()? == want)
}

macro_rules! scalar {
    ($ty:ty, $tag:ident, $read:ident, $write:ident) => {
        impl EncodeDynamic for $ty {
            #[inline]
            fn encode_dynamic(&self, w: &mut Writer<'_>) {
                w.u8(tag::$tag);
                w.$write(*self);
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

scalar!(i64, INT, i64, i64);
scalar!(bool, BOOL, bool, bool);

impl EncodeDynamic for f64 {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.u8(tag::FLOAT);
        w.f64(*self);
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
        w.u8(tag::STRING);
        w.str(self);
    }
}

impl EncodeDynamic for String {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        self.as_str().encode_dynamic(w);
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
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.u8(tag::BIGINT);
        w.bigint(self);
    }
}

impl FromDynamic for BigInt {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(if tagged(r, tag::BIGINT)? {
            Some(r.bigint()?)
        } else {
            None
        })
    }
}

// `uint8array` is `Vec<u8>`; no list of `u8` exists in BAML, so `u8` has no
// self-describing form and this impl does not overlap the `Vec<T>` one.
impl EncodeDynamic for Vec<u8> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.u8(tag::BYTES);
        w.bytes(self);
    }
}

impl FromDynamic for Vec<u8> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(if tagged(r, tag::BYTES)? {
            Some(r.bytes()?)
        } else {
            None
        })
    }
}

/// `null` (a void callback's result).
impl EncodeDynamic for () {
    #[inline]
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        w.u8(tag::NULL);
    }
}

impl FromDynamic for () {
    #[inline]
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        Ok(tagged(r, tag::NULL)?.then_some(()))
    }
}

/// No value is ever one: a thrown value read as `Infallible` is never of
/// that type (it stays `Error::Runtime`).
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
            None => w.u8(tag::NULL),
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

impl<T: EncodeDynamic> EncodeDynamic for Vec<T> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        self.as_slice().encode_dynamic(w);
    }
}

impl<T: EncodeDynamic> EncodeDynamic for [T] {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        if !w.enter() {
            return;
        }
        w.u8(tag::LIST);
        w.count(self.len());
        for item in self {
            item.encode_dynamic(w);
        }
        w.leave();
    }
}

impl<T: FromDynamic> FromDynamic for Vec<T> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        if !tagged(r, tag::LIST)? {
            return Ok(None);
        }
        let n = r.count()?;
        let mut items = Vec::with_capacity(r.capacity(n));
        for _ in 0..n {
            match T::from_dynamic(r)? {
                Some(item) => items.push(item),
                None => return Ok(None),
            }
        }
        Ok(Some(items))
    }
}

impl<K: EncodeDynamic, V: EncodeDynamic> EncodeDynamic for Map<K, V> {
    fn encode_dynamic(&self, w: &mut Writer<'_>) {
        if !w.enter() {
            return;
        }
        w.u8(tag::MAP);
        w.count(self.len());
        for (k, v) in self {
            k.encode_dynamic(w);
            v.encode_dynamic(w);
        }
        w.leave();
    }
}

impl<K: FromDynamic + std::hash::Hash + Eq, V: FromDynamic> FromDynamic for Map<K, V> {
    fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
        if !tagged(r, tag::MAP)? {
            return Ok(None);
        }
        let n = r.count()?;
        let mut map = Map::with_capacity(r.capacity(n));
        for _ in 0..n {
            let (Some(k), Some(v)) = (K::from_dynamic(r)?, V::from_dynamic(r)?) else {
                return Ok(None);
            };
            map.insert(k, v);
        }
        Ok(Some(map))
    }
}

macro_rules! tuple {
    ($($t:ident $v:ident $i:tt),+) => {
        impl<$($t: EncodeDynamic),+> EncodeDynamic for ($($t,)+) {
            fn encode_dynamic(&self, w: &mut Writer<'_>) {
                const ARITY: usize = [$($i),+].len();
                if !w.enter() {
                    return;
                }
                w.u8(tag::TUPLE);
                w.count(ARITY);
                $(self.$i.encode_dynamic(w);)+
                w.leave();
            }
        }
        impl<$($t: FromDynamic),+> FromDynamic for ($($t,)+) {
            fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
                const ARITY: usize = [$($i),+].len();
                if !tagged(r, tag::TUPLE)? || r.count()? != ARITY {
                    return Ok(None);
                }
                $(let Some($v) = $t::from_dynamic(r)? else { return Ok(None) };)+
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
