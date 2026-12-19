use std::sync::atomic::{AtomicU64, Ordering};

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{HeapPtr, Object};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct Value(u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ValueKind {
    Null,
    OmittedArg,
    Int(i64),
    Bool(bool),
    Float(f64),
    Object(HeapPtr),
}

const FLOAT_HI_OFFSET: u64 = 256 << 52;
const FLOAT_LO_OFFSET: u64 = 1024 << 52;
const FLOAT_LO_FLIP: u64 = 1;

#[allow(
    clippy::inline_always,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::verbose_bit_mask
)]
impl Value {
    pub const NULL: Value = Value(0);
    pub const FALSE: Value = Value(2);
    pub const TRUE: Value = Value(4);
    pub const OMITTED_ARG: Value = Value(6);

    pub const INT_MAX: i64 = baml_type::int::MAX;

    pub const INT_MIN: i64 = baml_type::int::MIN;

    #[cfg(not(baml_narrow_inline_int))]
    pub const INLINE_INT_MAX: i64 = (1 << 62) - 1;

    #[cfg(not(baml_narrow_inline_int))]
    pub const INLINE_INT_MIN: i64 = -(1 << 62);

    #[cfg(baml_narrow_inline_int)]
    pub const INLINE_INT_MAX: i64 = (1 << 20) - 1;

    #[cfg(baml_narrow_inline_int)]
    pub const INLINE_INT_MIN: i64 = -(1 << 20);

    #[inline(always)]
    pub const fn tagged_int_add_checked(a: Value, b: Value) -> Option<Value> {
        let (t, overflow) = (a.0 as i64).overflowing_add((b.0 as i64).wrapping_sub(1));
        Self::tagged_int_result(a, b, t, overflow)
    }

    #[inline(always)]
    pub const fn tagged_int_sub_checked(a: Value, b: Value) -> Option<Value> {
        let (t, overflow) = (a.0 as i64).overflowing_sub((b.0 as i64).wrapping_sub(1));
        Self::tagged_int_result(a, b, t, overflow)
    }

    #[inline(always)]
    const fn tagged_int_result(a: Value, b: Value, t: i64, overflow: bool) -> Option<Value> {
        if overflow | !Self::both_inline_ints(a, b) {
            return None;
        }
        if cfg!(baml_narrow_inline_int) && !Self::fits_inline(t >> 1) {
            return None;
        }
        Some(Value(t as u64))
    }

    #[inline(always)]
    pub const fn both_inline_ints(a: Value, b: Value) -> bool {
        a.0 & b.0 & 1 != 0
    }

    #[inline(always)]
    pub const fn fits_inline(i: i64) -> bool {
        i >= Self::INLINE_INT_MIN && i <= Self::INLINE_INT_MAX
    }

    #[inline(always)]
    pub const fn int(i: i64) -> Self {
        if cfg!(any(debug_assertions, baml_narrow_inline_int)) {
            assert!(
                Self::fits_inline(i),
                "Value::int called with an i64 outside the inline int range"
            );
        }
        Value(((i as u64) << 1) | 1)
    }

    #[inline(always)]
    pub const fn try_inline_int(i: i64) -> Option<Self> {
        if Self::fits_inline(i) {
            Some(Value(((i as u64) << 1) | 1))
        } else {
            None
        }
    }

    #[inline(always)]
    pub const fn try_inline_float(f: f64) -> Option<Self> {
        let bits = f.to_bits();
        let hi = bits.wrapping_add(FLOAT_HI_OFFSET).rotate_left(3);
        if hi & 0b11 == 0b10 && hi > 7 {
            return Some(Value(hi));
        }
        let lo = (bits ^ FLOAT_LO_FLIP)
            .wrapping_add(FLOAT_LO_OFFSET)
            .rotate_left(4);
        if lo & 0b111 == 0b100 && lo > 7 {
            return Some(Value(lo));
        }
        None
    }

    #[inline(always)]
    pub const fn bool(b: bool) -> Self {
        if b { Self::TRUE } else { Self::FALSE }
    }

    #[inline(always)]
    pub fn object(ptr: HeapPtr) -> Self {
        let bits = ptr.as_ptr() as u64;
        debug_assert!(
            bits != 0,
            "Value::object called with null heap ptr; use Value::NULL"
        );
        debug_assert!(
            bits & 0b111 == 0,
            "Value::object called with mis-aligned heap ptr 0x{bits:x}"
        );
        Value(bits)
    }

    #[inline(always)]
    pub const fn is_null(self) -> bool {
        self.0 == 0
    }

    #[inline(always)]
    pub const fn is_omitted(self) -> bool {
        self.0 == Self::OMITTED_ARG.0
    }

    #[inline(always)]
    pub const fn is_inline_int(self) -> bool {
        self.0 & 1 != 0
    }

    #[inline(always)]
    pub const fn is_inline_float(self) -> bool {
        self.0 & 1 == 0 && self.0 & 0b110 != 0 && self.0 > 7
    }

    #[inline(always)]
    pub const fn is_object(self) -> bool {
        self.0 & 0b111 == 0 && self.0 != 0
    }

    #[inline(always)]
    pub const fn as_inline_int(&self) -> Option<i64> {
        if self.is_inline_int() {
            Some((self.0 as i64) >> 1)
        } else {
            None
        }
    }

    #[inline(always)]
    pub const fn inline_int_unchecked(self) -> i64 {
        (self.0 as i64) >> 1
    }

    #[inline(always)]
    pub fn as_int(&self) -> Option<i64> {
        if let Some(i) = self.as_inline_int() {
            return Some(i);
        }
        self.as_boxed_int()
    }

    #[cold]
    #[inline(never)]
    fn as_boxed_int(self) -> Option<i64> {
        let ptr = self.as_object_ptr()?;
        match unsafe { ptr.get() } {
            Object::Int(i) => Some(*i),
            _ => None,
        }
    }

    #[inline(always)]
    pub const fn as_inline_float(&self) -> Option<f64> {
        let v = self.0;
        if v & 0b11 == 0b10 && v > 7 {
            return Some(f64::from_bits(
                v.rotate_right(3).wrapping_sub(FLOAT_HI_OFFSET),
            ));
        }
        if v & 0b111 == 0b100 && v > 7 {
            return Some(f64::from_bits(
                v.rotate_right(4).wrapping_sub(FLOAT_LO_OFFSET) ^ FLOAT_LO_FLIP,
            ));
        }
        None
    }

    #[inline(always)]
    pub fn as_float(&self) -> Option<f64> {
        if let Some(f) = self.as_inline_float() {
            return Some(f);
        }
        self.as_boxed_float()
    }

    #[inline]
    fn as_boxed_float(self) -> Option<f64> {
        let ptr = self.as_object_ptr()?;
        match unsafe { ptr.get() } {
            Object::Float(f) => Some(*f),
            _ => None,
        }
    }

    #[inline(always)]
    pub const fn as_bool(&self) -> Option<bool> {
        match self.0 {
            x if x == Self::FALSE.0 => Some(false),
            x if x == Self::TRUE.0 => Some(true),
            _ => None,
        }
    }

    #[inline(always)]
    pub fn as_object_ptr(&self) -> Option<HeapPtr> {
        if self.is_object() {
            let ptr = self.0 as *mut Object;
            #[cfg(feature = "heap_debug")]
            let hp = unsafe { HeapPtr::from_ptr(ptr, 0) };
            #[cfg(not(feature = "heap_debug"))]
            let hp = unsafe { HeapPtr::from_ptr(ptr) };
            Some(hp)
        } else {
            None
        }
    }

    #[inline]
    pub fn kind(&self) -> ValueKind {
        if self.is_inline_int() {
            return ValueKind::Int((self.0 as i64) >> 1);
        }
        match self.0 {
            x if x == Self::NULL.0 => ValueKind::Null,
            x if x == Self::FALSE.0 => ValueKind::Bool(false),
            x if x == Self::TRUE.0 => ValueKind::Bool(true),
            x if x == Self::OMITTED_ARG.0 => ValueKind::OmittedArg,
            x if x & 0b111 != 0 => match self.as_inline_float() {
                Some(f) => ValueKind::Float(f),
                None => unreachable!("malformed Value bits 0x{x:x}"),
            },
            _ => {
                debug_assert!(self.is_object(), "malformed Value bits 0x{:x}", self.0);
                let ptr = self.0 as *mut Object;
                #[cfg(feature = "heap_debug")]
                let hp = unsafe { HeapPtr::from_ptr(ptr, 0) };
                #[cfg(not(feature = "heap_debug"))]
                let hp = unsafe { HeapPtr::from_ptr(ptr) };
                ValueKind::Object(hp)
            }
        }
    }

    #[inline(always)]
    pub const fn bits(self) -> u64 {
        self.0
    }

    #[inline(always)]
    #[allow(unsafe_code)]
    pub const unsafe fn from_bits(bits: u64) -> Self {
        Self(bits)
    }
}

impl Default for Value {
    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn default() -> Self {
        Self::NULL
    }
}

#[repr(transparent)]
pub struct AtomicValueSlot(AtomicU64);

impl AtomicValueSlot {
    #[inline]
    pub const fn new(value: Value) -> Self {
        Self(AtomicU64::new(value.bits()))
    }

    #[inline]
    pub fn load(&self) -> Value {
        Value(self.0.load(Ordering::Acquire))
    }

    #[inline]
    pub fn store(&self, value: Value) {
        self.0.store(value.bits(), Ordering::Release);
    }

    #[inline]
    pub fn load_relaxed(&self) -> Value {
        Value(self.0.load(Ordering::Relaxed))
    }

    #[inline]
    pub fn store_relaxed(&self, value: Value) {
        self.0.store(value.bits(), Ordering::Relaxed);
    }
}

impl From<Value> for AtomicValueSlot {
    fn from(value: Value) -> Self {
        Self::new(value)
    }
}

impl Clone for AtomicValueSlot {
    fn clone(&self) -> Self {
        Self::new(self.load())
    }
}

impl std::fmt::Debug for AtomicValueSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.load().fmt(f)
    }
}

impl BorshSerialize for AtomicValueSlot {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        self.load().serialize(writer)
    }
}

impl BorshDeserialize for AtomicValueSlot {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        Value::deserialize_reader(reader).map(Self::new)
    }
}

const CLEANED_BIT: u64 = 1u64 << 63;
const IDENTITY_MASK: u64 = !CLEANED_BIT;
static NEXT_OBJECT_IDENTITY_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn alloc_identity_id_63() -> u64 {
    let raw = NEXT_OBJECT_IDENTITY_ID.fetch_add(1, Ordering::Relaxed) & IDENTITY_MASK;
    if raw == 0 {
        NEXT_OBJECT_IDENTITY_ID.fetch_add(1, Ordering::Relaxed) & IDENTITY_MASK
    } else {
        raw
    }
}

#[repr(transparent)]
pub struct CleanupLatch(std::sync::atomic::AtomicU64);

impl CleanupLatch {
    #[inline]
    pub const fn new(cleaned: bool) -> Self {
        Self(std::sync::atomic::AtomicU64::new(if cleaned {
            CLEANED_BIT
        } else {
            0
        }))
    }

    #[inline]
    pub fn begin(&self) -> bool {
        (self.0.fetch_or(CLEANED_BIT, Ordering::AcqRel) & CLEANED_BIT) == 0
    }

    #[inline]
    pub fn is_cleaned(&self) -> bool {
        (self.0.load(Ordering::Acquire) & CLEANED_BIT) != 0
    }

    #[inline]
    pub fn identity_id(&self) -> u64 {
        let mut cur = self.0.load(Ordering::Acquire);
        loop {
            let id = cur & IDENTITY_MASK;
            if id != 0 {
                return id;
            }
            let fresh = alloc_identity_id_63();
            let next = (cur & CLEANED_BIT) | fresh;
            match self
                .0
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return fresh,
                Err(observed) => cur = observed,
            }
        }
    }
}

impl Clone for CleanupLatch {
    fn clone(&self) -> Self {
        Self(std::sync::atomic::AtomicU64::new(
            self.0.load(Ordering::Acquire),
        ))
    }
}

impl std::fmt::Debug for CleanupLatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("CleanupLatch")
            .field(&self.is_cleaned())
            .finish()
    }
}

impl BorshSerialize for CleanupLatch {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        self.is_cleaned().serialize(writer)
    }
}

impl BorshDeserialize for CleanupLatch {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        bool::deserialize_reader(reader).map(Self::new)
    }
}

#[repr(transparent)]
pub struct IdentityId(std::sync::atomic::AtomicU64);

impl IdentityId {
    #[inline]
    pub const fn new() -> Self {
        Self(std::sync::atomic::AtomicU64::new(0))
    }

    #[inline]
    pub fn get_or_init(&self) -> u64 {
        let id = self.0.load(Ordering::Acquire);
        if id != 0 {
            return id;
        }
        let fresh = NEXT_OBJECT_IDENTITY_ID.fetch_add(1, Ordering::Relaxed);
        match self
            .0
            .compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire)
        {
            Ok(_) => fresh,
            Err(existing) => existing,
        }
    }
}

impl Default for IdentityId {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for IdentityId {
    fn clone(&self) -> Self {
        Self(std::sync::atomic::AtomicU64::new(
            self.0.load(Ordering::Acquire),
        ))
    }
}

impl std::fmt::Debug for IdentityId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("IdentityId")
            .field(&self.0.load(Ordering::Relaxed))
            .finish()
    }
}

impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind() {
            ValueKind::Null => write!(f, "Null"),
            ValueKind::OmittedArg => write!(f, "OmittedArg"),
            ValueKind::Int(i) => f.debug_tuple("Int").field(&i).finish(),
            ValueKind::Bool(b) => f.debug_tuple("Bool").field(&b).finish(),
            ValueKind::Float(x) => f.debug_tuple("Float").field(&x).finish(),
            ValueKind::Object(p) => f.debug_tuple("Object").field(&p).finish(),
        }
    }
}

impl std::fmt::Display for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind() {
            ValueKind::OmittedArg => write!(f, "<omitted>"),
            ValueKind::Null => write!(f, "null"),
            ValueKind::Int(int) => write!(f, "{int}"),
            ValueKind::Bool(bool) => write!(f, "{bool}"),
            ValueKind::Float(x) => write!(f, "{x}"),
            ValueKind::Object(ptr) => write!(f, "{ptr}"),
        }
    }
}

#[derive(BorshSerialize, BorshDeserialize)]
enum ValueWire {
    OmittedArg,
    Null,
    Int(i64),
    Bool(bool),
    Object(HeapPtr),
    Float(f64),
}

impl BorshSerialize for Value {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        let proxy = match self.kind() {
            ValueKind::Null => ValueWire::Null,
            ValueKind::OmittedArg => ValueWire::OmittedArg,
            ValueKind::Int(i) => ValueWire::Int(i),
            ValueKind::Bool(b) => ValueWire::Bool(b),
            ValueKind::Float(f) => ValueWire::Float(f),
            ValueKind::Object(ptr) => ValueWire::Object(ptr),
        };
        proxy.serialize(writer)
    }
}

impl BorshDeserialize for Value {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let proxy = ValueWire::deserialize_reader(reader)?;
        Ok(match proxy {
            ValueWire::Null => Value::NULL,
            ValueWire::OmittedArg => Value::OMITTED_ARG,
            ValueWire::Int(i) => Value::try_inline_int(i).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "Value::Int payload {i} is outside the inline int range [{}, {}]",
                        Value::INLINE_INT_MIN,
                        Value::INLINE_INT_MAX,
                    ),
                )
            })?,
            ValueWire::Bool(b) => Value::bool(b),
            ValueWire::Object(ptr) => Value::object(ptr),
            ValueWire::Float(f) => Value::try_inline_float(f).ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("Value::Float payload {f} has no inline encoding"),
                )
            })?,
        })
    }
}

#[cfg(test)]
mod float_encoding_tests {
    use super::{Value, ValueKind};

    struct SplitMix(u64);

    impl SplitMix {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
    }

    const EXP_MASK: u64 = 0x7FF << 52;

    fn biased_exponent(bits: u64) -> u64 {
        (bits & EXP_MASK) >> 52
    }

    fn expected_inline(bits: u64) -> bool {
        let e = biased_exponent(bits);
        let pow_m255 = 768_u64 << 52;
        match e {
            768..=1279 => bits & !(1 << 63) != pow_m255,
            0..=255 => bits != 1,
            _ => false,
        }
    }

    fn check(bits: u64) {
        let f = f64::from_bits(bits);
        let encoded = Value::try_inline_float(f);
        assert_eq!(
            encoded.is_some(),
            expected_inline(bits),
            "inline decision for bits 0x{bits:016x} ({f:e})"
        );
        let Some(v) = encoded else { return };
        assert!(v.is_inline_float(), "0x{bits:016x}");
        assert!(
            !v.is_inline_int() && !v.is_object() && !v.is_null(),
            "0x{bits:016x}"
        );
        assert!(
            ![Value::NULL, Value::FALSE, Value::TRUE, Value::OMITTED_ARG].contains(&v),
            "0x{bits:016x} encodes to a singleton"
        );
        assert_eq!(v.as_bool(), None);
        assert_eq!(v.as_int(), None);
        assert_eq!(v.as_object_ptr(), None);
        assert_eq!(v.as_inline_float().map(f64::to_bits), Some(bits));
        assert_eq!(v.as_float().map(f64::to_bits), Some(bits));
        match v.kind() {
            ValueKind::Float(g) => assert_eq!(g.to_bits(), bits),
            other => panic!("0x{bits:016x} decodes to {other:?}"),
        }
    }

    #[test]
    fn edge_values_round_trip_bit_identically() {
        let pow = |e: i32| 2.0_f64.powi(e);
        let edges = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.5,
            1.5,
            std::f64::consts::PI,
            -std::f64::consts::E,
            f64::MIN_POSITIVE,
            -f64::MIN_POSITIVE,
            f64::from_bits(1),
            -f64::from_bits(1),
            f64::from_bits(0x000F_FFFF_FFFF_FFFF),
            -f64::from_bits(0x000F_FFFF_FFFF_FFFF),
            pow(-255),
            -pow(-255),
            pow(-255) * (1.0 + f64::EPSILON),
            pow(257),
            -pow(257),
            pow(257) * (1.0 - f64::EPSILON / 2.0),
            pow(-256),
            pow(-767),
            pow(-768),
            pow(-768) * (1.0 + f64::EPSILON),
            f64::MAX,
            f64::MIN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
            -f64::NAN,
            f64::from_bits(0x7FF0_0000_0000_0001),
            f64::from_bits(0x7FF8_DEAD_BEEF_0001),
            f64::from_bits(0xFFFF_FFFF_FFFF_FFFF),
        ];
        for f in edges {
            check(f.to_bits());
        }
        for boxed in [
            pow(-255),
            -pow(-255),
            f64::from_bits(1),
            f64::NAN,
            f64::INFINITY,
        ] {
            assert!(Value::try_inline_float(boxed).is_none(), "{boxed:e}");
        }
        for inline in [0.0, -0.0, 1.0, -1e77, 1e-76, 1e-300, 3.5e-320] {
            assert!(Value::try_inline_float(inline).is_some(), "{inline:e}");
        }
    }

    #[test]
    fn exponent_range_edges_round_trip() {
        for e in [
            0_u64, 1, 254, 255, 256, 257, 767, 768, 769, 1023, 1278, 1279, 1280, 2046, 2047,
        ] {
            for mantissa in [
                0,
                1,
                2,
                0x8_0000_0000_0000,
                0xF_FFFF_FFFF_FFFE,
                0xF_FFFF_FFFF_FFFF,
            ] {
                for sign in [0, 1_u64 << 63] {
                    check(sign | (e << 52) | mantissa);
                }
            }
        }
    }

    #[test]
    fn random_bit_patterns_round_trip_bit_identically() {
        let mut rng = SplitMix(0x5EED_F10A_7000_0001);
        for _ in 0..2_000_000 {
            let bits = rng.next();
            check(bits);
            let e = match rng.next() % 3 {
                0 => rng.next() % 256,
                1 => 768 + rng.next() % 512,
                _ => rng.next() % 2048,
            };
            check((bits & !EXP_MASK) | (e << 52));
        }
    }

    #[test]
    fn every_float_tagged_word_is_canonical() {
        let mut rng = SplitMix(0xCA70_0000_0000_0002);
        for _ in 0..2_000_000 {
            let raw = rng.next();
            for word in [(raw & !0b11) | 0b10, (raw & !0b111) | 0b100] {
                if word <= 7 {
                    continue;
                }
                let v = Value(word);
                assert!(v.is_inline_float(), "0x{word:016x}");
                let f = v.as_inline_float().expect("float-tagged word decodes");
                assert_eq!(
                    Value::try_inline_float(f),
                    Some(v),
                    "0x{word:016x} decodes to {f:e}, which encodes differently"
                );
            }
        }
    }

    #[test]
    fn non_float_words_are_not_floats() {
        for v in [Value::NULL, Value::FALSE, Value::TRUE, Value::OMITTED_ARG] {
            assert!(!v.is_inline_float());
            assert_eq!(v.as_inline_float(), None);
        }
        for i in [0, 1, -1, Value::INLINE_INT_MAX, Value::INLINE_INT_MIN, 42] {
            let v = Value::int(i);
            assert!(!v.is_inline_float());
            assert_eq!(v.as_int(), Some(i));
            assert_eq!(v.as_float(), None);
        }
        let mut rng = SplitMix(0x0B1E_C700_0000_0003);
        for _ in 0..100_000 {
            let aligned = rng.next() & !0b111;
            if aligned != 0 {
                assert!(!Value(aligned).is_inline_float());
                assert!(Value(aligned).is_object());
            }
            assert!(!Value(rng.next() | 1).is_inline_float());
        }
    }

    #[test]
    fn inline_float_borsh_round_trip() {
        for f in [0.0, -0.0, 1.25, -3.0e-310, 6.02e23] {
            let v = Value::try_inline_float(f).unwrap();
            let bytes = borsh::to_vec(&v).unwrap();
            let back: Value = borsh::from_slice(&bytes).unwrap();
            assert_eq!(back, v);
        }
    }
}

#[cfg(all(test, not(feature = "heap_debug")))]
mod int_encoding_tests {
    use super::{Value, ValueKind};
    use crate::{HeapPtr, Object};

    fn boxed(object: &mut Object) -> Value {
        Value::object(unsafe { HeapPtr::from_ptr(std::ptr::from_mut(object)) })
    }

    #[test]
    fn inline_range_round_trips_and_rejects_beyond() {
        for i in [0, 1, -1, Value::INLINE_INT_MAX, Value::INLINE_INT_MIN] {
            let v = Value::try_inline_int(i).expect("inline");
            assert_eq!(v.as_inline_int(), Some(i));
            assert_eq!(v.as_int(), Some(i));
            assert!(matches!(v.kind(), ValueKind::Int(j) if j == i));
        }
        for i in [
            Value::INLINE_INT_MAX + 1,
            Value::INLINE_INT_MIN - 1,
            i64::MAX,
            i64::MIN,
        ] {
            assert_eq!(Value::try_inline_int(i), None);
            assert!(!Value::fits_inline(i));
        }
    }

    #[test]
    fn boxed_int_reads_through_as_int() {
        for i in [i64::MAX, i64::MIN, Value::INLINE_INT_MAX + 1] {
            let mut object = Box::new(Object::Int(i));
            let v = boxed(&mut object);
            assert_eq!(v.as_int(), Some(i));
            assert_eq!(v.as_inline_int(), None);
            assert_eq!(v.as_float(), None);
            assert!(matches!(v.kind(), ValueKind::Object(_)));
        }
    }

    #[test]
    fn tagged_arithmetic_declines_boxed_operands_and_inline_overflow() {
        let one = Value::int(1);
        assert_eq!(Value::tagged_int_add_checked(one, one), Some(Value::int(2)));
        assert_eq!(
            Value::tagged_int_add_checked(Value::int(Value::INLINE_INT_MAX), one),
            None
        );
        assert_eq!(
            Value::tagged_int_sub_checked(Value::int(Value::INLINE_INT_MIN), one),
            None
        );
        let mut object = Box::new(Object::Int(i64::MAX));
        let big = boxed(&mut object);
        assert_eq!(Value::tagged_int_add_checked(big, one), None);
        assert_eq!(Value::tagged_int_sub_checked(one, big), None);
        assert!(!Value::both_inline_ints(big, one));
        assert!(Value::both_inline_ints(one, one));
    }
}
