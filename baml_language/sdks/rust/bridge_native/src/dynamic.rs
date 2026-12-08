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

use crate::{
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
    ($n:expr; $($t:ident $v:ident $i:tt),+) => {
        impl<$($t: EncodeDynamic),+> EncodeDynamic for ($($t,)+) {
            fn encode_dynamic(&self, w: &mut Writer<'_>) {
                if !w.enter() {
                    return;
                }
                w.u8(tag::TUPLE);
                w.count($n);
                $(self.$i.encode_dynamic(w);)+
                w.leave();
            }
        }
        impl<$($t: FromDynamic),+> FromDynamic for ($($t,)+) {
            fn from_dynamic(r: &mut Reader<'_>) -> Result<Option<Self>, DecodeError> {
                if !tagged(r, tag::TUPLE)? || r.count()? != $n {
                    return Ok(None);
                }
                $(let Some($v) = $t::from_dynamic(r)? else { return Ok(None) };)+
                Ok(Some(($($v,)+)))
            }
        }
    };
}

tuple!(1; A a 0);
tuple!(2; A a 0, B b 1);
tuple!(3; A a 0, B b 1, C c 2);
tuple!(4; A a 0, B b 1, C c 2, D d 3);
tuple!(5; A a 0, B b 1, C c 2, D d 3, E e 4);
tuple!(6; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5);
tuple!(7; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6);
tuple!(8; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7);
tuple!(9; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8);
tuple!(10; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9);
tuple!(11; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10);
tuple!(12; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11);
tuple!(13; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11, M m 12);
tuple!(14; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11, M m 12, N n 13);
tuple!(15; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11, M m 12, N n 13, O o 14);
tuple!(16; A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11, M m 12, N n 13, O o 14, P p 15);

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
