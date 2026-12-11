//! Native BEP-092 implementation for core BAML types (`String`, `Float`, `Int`,
//! `Bigint`, `Uint8Array`, `baml.hash.DefaultHasher`, and `baml.path`).

#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::unused_async_trait_impl,
    clippy::used_underscore_items
)]

use std::{
    hash::Hasher as _,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use num_bigint::{BigInt as NumBigInt, BigUint, Sign};
use smallvec::SmallVec;

use crate::bindings::{
    __rt::{Array, Gc, Root, Str},
    Panic,
};

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::hash::DefaultHasher {
        type Marker = crate::bindings::hash::DefaultHasher::Instance;
    }
}

pub struct Natives;

/// Matches `baml_type::MAX_BIGINT_BITS`.
const MAX_BIGINT_BITS: u64 = 1 << 28;
/// Matches `baml_type::MAX_BIGINT_DECIMAL_DIGITS`.
#[allow(clippy::cast_possible_truncation)]
const MAX_BIGINT_DECIMAL_DIGITS: usize = (MAX_BIGINT_BITS / 3 + 2) as usize;

pub mod hash {
    use std::{collections::hash_map::DefaultHasher as StdDefaultHasher, sync::Mutex};

    pub struct DefaultHasher(pub(crate) Mutex<StdDefaultHasher>);
}

fn from_rt_bigint(v: &crate::bindings::__rt::BigInt) -> NumBigInt {
    if v.0.is_empty() {
        NumBigInt::ZERO
    } else {
        NumBigInt::from_signed_bytes_le(&v.0)
    }
}

fn to_rt_bigint(v: &NumBigInt) -> crate::bindings::__rt::BigInt {
    crate::bindings::__rt::BigInt(v.to_signed_bytes_le())
}

fn random_range(lower: &NumBigInt, upper: &NumBigInt) -> BigUint {
    debug_assert!(
        lower < upper,
        "bigint.random: empty range is the caller's to reject"
    );
    (upper - lower)
        .to_biguint()
        .unwrap_or_else(|| unreachable!("bigint.random: lower < upper makes the range positive"))
}

fn random_draw_bits(lower: &NumBigInt, upper: &NumBigInt) -> u64 {
    (random_range(lower, upper) - 1_u32).bits()
}

fn resolve_char_at(s: &str, idx: i64) -> Option<char> {
    if idx >= 0 {
        usize::try_from(idx).ok().and_then(|i| s.chars().nth(i))
    } else {
        let char_len = s.chars().count();
        #[allow(clippy::cast_possible_wrap)]
        let resolved = idx.checked_add(char_len as i64)?;
        usize::try_from(resolved)
            .ok()
            .and_then(|i| s.chars().nth(i))
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

// ============================================================================
// `baml.path`
// ============================================================================

impl crate::bindings::path::Rust for Natives {
    async fn join(parts: Vec<String>) -> String {
        let joined: PathBuf = parts.iter().collect();
        joined.to_string_lossy().into_owned()
    }

    async fn parent(path: String) -> Option<String> {
        Path::new(&path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
    }

    async fn is_absolute(path: String) -> bool {
        Path::new(&path).is_absolute()
    }

    async fn _absolute(
        path: String,
        base: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        let base_dir = match base {
            Some(b) => PathBuf::from(b),
            None => std::env::current_dir().map_err(|e| crate::bindings::errors::Io::Owned {
                message: e.to_string(),
            })?,
        };
        let mut expanded = PathBuf::from(&path);
        if expanded == Path::new("~") || expanded.starts_with("~/") {
            if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
            {
                expanded =
                    PathBuf::from(home).join(expanded.strip_prefix("~").unwrap_or(Path::new("")));
            }
        }
        let abs = std::path::absolute(base_dir.join(expanded)).map_err(|e| {
            crate::bindings::errors::Io::Owned {
                message: e.to_string(),
            }
        })?;
        abs.to_str().map(str::to_owned).ok_or_else(|| {
            crate::bindings::errors::Io::Owned {
                message: "Path is not valid UTF-8".to_string(),
            }
            .into()
        })
    }
}

// ============================================================================
// `baml.Bigint`
// ============================================================================

impl crate::bindings::Bigint::Rust for Natives {
    fn isqrt(
        this: crate::bindings::__rt::BigInt,
    ) -> Result<
        crate::bindings::__rt::BigInt,
        crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
    > {
        let bigint = from_rt_bigint(&this);
        if bigint.sign() == Sign::Minus {
            return Err(crate::bindings::errors::InvalidArgument::Owned {
                message: format!(
                    "bigint.isqrt: negative input ({bigint}) has no integer square root"
                ),
            }
            .into());
        }
        Ok(to_rt_bigint(&bigint.sqrt()))
    }

    fn pow<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
        this: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bigint>,
        exp: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bigint>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bigint>,
        crate::bindings::Panic<'s>,
    > {
        let base_bytes = gc.bigint_le_bytes(&this);
        let exp_bytes = gc.bigint_le_bytes(&exp);
        let bigint = if base_bytes.is_empty() {
            NumBigInt::ZERO
        } else {
            NumBigInt::from_signed_bytes_le(&base_bytes)
        };
        let exp_val = if exp_bytes.is_empty() {
            NumBigInt::ZERO
        } else {
            NumBigInt::from_signed_bytes_le(&exp_bytes)
        };

        if exp_val.sign() == Sign::Minus {
            return Ok(gc.alloc_bigint(&NumBigInt::ZERO.to_signed_bytes_le()));
        }
        if bigint == NumBigInt::ZERO {
            let res = if exp_val == NumBigInt::ZERO {
                NumBigInt::from(1)
            } else {
                NumBigInt::ZERO
            };
            return Ok(gc.alloc_bigint(&res.to_signed_bytes_le()));
        }
        if bigint == NumBigInt::from(1) {
            return Ok(gc.alloc_bigint(&NumBigInt::from(1).to_signed_bytes_le()));
        }
        if bigint == NumBigInt::from(-1) {
            let res = if &exp_val % 2 == NumBigInt::ZERO {
                NumBigInt::from(1)
            } else {
                NumBigInt::from(-1)
            };
            return Ok(gc.alloc_bigint(&res.to_signed_bytes_le()));
        }

        let base_bits = bigint.bits();
        let Ok(exp_u32) = u32::try_from(&exp_val) else {
            return Err(crate::bindings::Panic::AllocFailure(gc.alloc_owned(
                crate::bindings::panics::AllocFailure::Owned {
                    message: format!("bigint.pow: exponent ({exp_val}) exceeds memory limits"),
                },
            )));
        };
        let estimated_bits = base_bits.saturating_mul(u64::from(exp_u32));
        if estimated_bits > MAX_BIGINT_BITS {
            return Err(crate::bindings::Panic::AllocFailure(gc.alloc_owned(
                crate::bindings::panics::AllocFailure::Owned {
                    message: format!(
                        "bigint.pow: result of {bigint}^{exp_val} would require ~{estimated_bits} bits (limit: {MAX_BIGINT_BITS})"
                    ),
                },
            )));
        }
        let res = bigint.pow(exp_u32);
        Ok(gc.alloc_bigint(&res.to_signed_bytes_le()))
    }

    fn ilog(
        this: crate::bindings::__rt::BigInt,
        base: crate::bindings::__rt::BigInt,
    ) -> Result<
        crate::bindings::__rt::BigInt,
        crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>,
    > {
        let bigint = from_rt_bigint(&this);
        let base = from_rt_bigint(&base);
        if bigint.sign() != Sign::Plus {
            return Err(crate::bindings::errors::InvalidArgument::Owned {
                message: format!("bigint.ilog: input ({bigint}) must be positive"),
            }
            .into());
        }
        if base < NumBigInt::from(2u32) {
            return Err(crate::bindings::errors::InvalidArgument::Owned {
                message: format!("bigint.ilog: base ({base}) must be at least 2"),
            }
            .into());
        }
        if base == NumBigInt::from(2u32) {
            return Ok(to_rt_bigint(&NumBigInt::from(bigint.bits() - 1)));
        }
        let denom = base.bits().saturating_sub(1).max(1);
        let k_max_u64 = (bigint.bits() / denom)
            .saturating_add(1)
            .min(u64::from(u32::MAX));
        let k_max = u32::try_from(k_max_u64).unwrap_or(u32::MAX);

        let mut lo: u32 = 0;
        let mut hi: u32 = k_max;
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            let candidate = base.pow(mid);
            if candidate <= bigint {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        Ok(to_rt_bigint(&NumBigInt::from(lo)))
    }

    fn to_int(
        this: crate::bindings::__rt::BigInt,
    ) -> Result<i64, crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>>
    {
        let bigint = from_rt_bigint(&this);
        i64::try_from(&bigint).map_err(|_| {
            crate::bindings::errors::InvalidArgument::Owned {
                message: format!(
                    "bigint.to_int: a {}-bit value is outside int's range \
                     (int is 64-bit signed)",
                    bigint.bits()
                ),
            }
            .into()
        })
    }

    fn parse(
        text: &str,
    ) -> Result<
        crate::bindings::__rt::BigInt,
        crate::bindings::OwnedThrow<crate::bindings::errors::ParseError::Owned>,
    > {
        let (sign_str, digits) = if let Some(rest) = text.strip_prefix('-') {
            ("-", rest)
        } else if let Some(rest) = text.strip_prefix('+') {
            ("", rest)
        } else {
            ("", text)
        };

        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(crate::bindings::errors::ParseError::Owned {
                message: format!("bigint.parse: cannot parse {text:?} as bigint"),
            }
            .into());
        }

        if digits.len() > MAX_BIGINT_DECIMAL_DIGITS {
            return Err(crate::bindings::OwnedPanic::AllocFailure(
                crate::bindings::panics::AllocFailure::Owned {
                    message: format!(
                        "bigint.parse: input has {} decimal digits, more than the \
                         {MAX_BIGINT_DECIMAL_DIGITS}-digit limit (bigint cap: {MAX_BIGINT_BITS} bits)",
                        digits.len()
                    ),
                },
            )
            .into());
        }

        let full = format!("{sign_str}{digits}");
        NumBigInt::parse_bytes(full.as_bytes(), 10)
            .map(|v| to_rt_bigint(&v))
            .ok_or_else(|| {
                crate::bindings::errors::ParseError::Owned {
                    message: format!("bigint.parse: cannot parse {text:?} as bigint"),
                }
                .into()
            })
    }

    fn _random_byte_count(
        lower: crate::bindings::__rt::BigInt,
        upper: crate::bindings::__rt::BigInt,
    ) -> i64 {
        let lower = from_rt_bigint(&lower);
        let upper = from_rt_bigint(&upper);
        if lower >= upper {
            return 0;
        }
        i64::try_from(random_draw_bits(&lower, &upper).div_ceil(8)).unwrap_or_else(|_| {
            unreachable!("bigint._random_byte_count: a range that wide cannot be allocated")
        })
    }

    fn _random_in_range(
        draw: &[u8],
        lower: crate::bindings::__rt::BigInt,
        upper: crate::bindings::__rt::BigInt,
    ) -> crate::bindings::__rt::BigInt {
        let lower = from_rt_bigint(&lower);
        let upper_num = from_rt_bigint(&upper);
        if lower >= upper_num {
            return upper;
        }
        let bits = random_draw_bits(&lower, &upper_num);
        let width = usize::try_from(bits.div_ceil(8)).unwrap_or_else(|_| {
            unreachable!("bigint._random_in_range: a range that wide cannot be allocated")
        });
        if draw.len() < width {
            return upper;
        }

        let mut buf = draw[..width].to_vec();
        if let Some(top) = buf.first_mut() {
            let excess = width as u64 * 8 - bits;
            *top &= 0xFF_u8 >> excess;
        }

        let sample = BigUint::from_bytes_be(&buf);
        let range = random_range(&lower, &upper_num);
        if sample < range {
            to_rt_bigint(&(NumBigInt::from(sample) + lower))
        } else {
            upper
        }
    }
}

// ============================================================================
// `baml.Float`
// ============================================================================

impl crate::bindings::Float::Rust for Natives {
    fn signum(this: f64) -> f64 {
        if this.is_nan() { 1.0 } else { this.signum() }
    }

    fn round(this: f64) -> f64 {
        this.round()
    }

    fn pow(this: f64, exp: f64) -> f64 {
        this.powf(exp)
    }

    fn log(this: f64, base: f64) -> f64 {
        this.log(base)
    }

    fn log10(this: f64) -> f64 {
        this.log10()
    }

    fn cbrt(this: f64) -> f64 {
        this.cbrt()
    }

    fn hypot(this: f64, other: f64) -> f64 {
        this.hypot(other)
    }

    fn sin(this: f64) -> f64 {
        this.sin()
    }

    fn cos(this: f64) -> f64 {
        this.cos()
    }

    fn tan(this: f64) -> f64 {
        this.tan()
    }

    fn asin(this: f64) -> f64 {
        this.asin()
    }

    fn acos(this: f64) -> f64 {
        this.acos()
    }

    fn atan(this: f64) -> f64 {
        this.atan()
    }

    fn atan2(this: f64, other: f64) -> f64 {
        this.atan2(other)
    }

    fn sinh(this: f64) -> f64 {
        this.sinh()
    }

    fn cosh(this: f64) -> f64 {
        this.cosh()
    }

    fn tanh(this: f64) -> f64 {
        this.tanh()
    }

    fn asinh(this: f64) -> f64 {
        this.asinh()
    }

    fn acosh(this: f64) -> f64 {
        this.acosh()
    }

    fn atanh(this: f64) -> f64 {
        this.atanh()
    }

    fn parse(
        text: &str,
    ) -> Result<f64, crate::bindings::OwnedThrow<crate::bindings::errors::ParseError::Owned>> {
        text.parse::<f64>().map_err(|e| {
            crate::bindings::errors::ParseError::Owned {
                message: format!("float.parse: cannot parse {text:?} as float: {e}"),
            }
            .into()
        })
    }
}

// ============================================================================
// `baml.Int`
// ============================================================================

impl crate::bindings::Int::Rust for Natives {
    fn parse(
        text: &str,
    ) -> Result<i64, crate::bindings::OwnedThrow<crate::bindings::errors::ParseError::Owned>> {
        text.parse::<i64>().map_err(|e| {
            crate::bindings::errors::ParseError::Owned {
                message: format!("int.parse: cannot parse {text:?} as int: {e}"),
            }
            .into()
        })
    }
}

// ============================================================================
// `baml.String`
// ============================================================================

/// The byte offset of `part`, a subslice of `text`, within `text`.
fn offset_in(text: &str, part: &str) -> usize {
    part.as_ptr() as usize - text.as_ptr() as usize
}

/// Whether `b` is an ASCII byte with the Unicode `White_Space` property, as
/// `char::is_whitespace` has it.
const fn is_ascii_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t'..=b'\r')
}

/// `str::trim_start`, skipping ASCII whitespace a byte at a time and decoding
/// characters only from the first non-ASCII byte on.
fn trim_start_ws(s: &str) -> &str {
    let rest = &s[s.bytes().take_while(|&b| is_ascii_ws(b)).count()..];
    if rest.as_bytes().first().is_some_and(|&b| !b.is_ascii()) {
        rest.trim_start()
    } else {
        rest
    }
}

/// `str::trim_end`, as [`trim_start_ws`] does it from the end.
fn trim_end_ws(s: &str) -> &str {
    let rest = &s[..s.len() - s.bytes().rev().take_while(|&b| is_ascii_ws(b)).count()];
    if rest.as_bytes().last().is_some_and(|&b| !b.is_ascii()) {
        rest.trim_end()
    } else {
        rest
    }
}

/// `str::trim`, as [`trim_start_ws`] and [`trim_end_ws`] do it.
fn trim_ws(s: &str) -> &str {
    trim_end_ws(trim_start_ws(s))
}

/// The part of `this` that `pick` returns, a subslice of its argument: `this`
/// itself when that is the whole string, otherwise a string sharing its text.
fn substr_of<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>, pick: fn(&str) -> &str) -> Root<'s, Str> {
    let text = gc.str(&this);
    let part = pick(text);
    if part.len() == text.len() {
        return this;
    }
    let start = offset_in(text, part);
    let end = start + part.len();
    gc.alloc_substr(&this, start..end)
}

/// `this` with its first `limit` matches of `search` replaced, or `this`
/// itself when there is no match. An empty `search` matches between every
/// two characters, as `str::replacen` has it.
fn replace_literal<'s>(
    gc: &mut Gc<'s>,
    this: Root<'s, Str>,
    search: &Root<'s, Str>,
    replacement: &Root<'s, Str>,
    limit: usize,
) -> Root<'s, Str> {
    let text = gc.str(&this);
    let search = gc.str(search);
    if memchr::memmem::find(text.as_bytes(), search.as_bytes()).is_none() {
        return this;
    }
    let replaced = text.replacen(search, gc.str(replacement), limit);
    gc.alloc_str(&replaced)
}

impl crate::bindings::String::Rust for Natives {
    fn to_lower_case<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>) -> Result<Root<'s, Str>, Panic<'s>> {
        let text = gc.str(&this);
        if !text.is_ascii() {
            let lower = text.to_lowercase();
            return Ok(gc.alloc_str(&lower));
        }
        if !text.bytes().any(|b| b.is_ascii_uppercase()) {
            return Ok(this);
        }
        let lower = text.to_ascii_lowercase();
        Ok(gc.alloc_str(&lower))
    }

    fn to_upper_case<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>) -> Result<Root<'s, Str>, Panic<'s>> {
        let text = gc.str(&this);
        if !text.is_ascii() {
            let upper = text.to_uppercase();
            return Ok(gc.alloc_str(&upper));
        }
        if !text.bytes().any(|b| b.is_ascii_lowercase()) {
            return Ok(this);
        }
        let upper = text.to_ascii_uppercase();
        Ok(gc.alloc_str(&upper))
    }

    fn trim<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>) -> Result<Root<'s, Str>, Panic<'s>> {
        Ok(substr_of(gc, this, trim_ws))
    }

    fn trim_start<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>) -> Result<Root<'s, Str>, Panic<'s>> {
        Ok(substr_of(gc, this, trim_start_ws))
    }

    fn trim_end<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>) -> Result<Root<'s, Str>, Panic<'s>> {
        Ok(substr_of(gc, this, trim_end_ws))
    }

    fn includes(this: &str, search: &str) -> bool {
        this.contains(search)
    }

    fn starts_with(this: &str, prefix: &str) -> bool {
        this.starts_with(prefix)
    }

    fn ends_with(this: &str, suffix: &str) -> bool {
        this.ends_with(suffix)
    }

    fn split<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Str>,
        delimiter: Root<'s, Str>,
    ) -> Result<Root<'s, Array<Str>>, Panic<'s>> {
        let text = gc.str(&this);
        let delimiter = gc.str(&delimiter);
        let mut bounds = SmallVec::<[[usize; 2]; 32]>::new();
        if delimiter.is_empty() {
            bounds.extend(text.char_indices().map(|(at, c)| [at, at + c.len_utf8()]));
        } else {
            let mut start = 0;
            for at in memchr::memmem::find_iter(text.as_bytes(), delimiter.as_bytes()) {
                bounds.push([start, at]);
                start = at + delimiter.len();
            }
            bounds.push([start, text.len()]);
        }
        Ok(gc.alloc_substrs(&this, &bounds))
    }

    fn lines<'s>(gc: &mut Gc<'s>, this: Root<'s, Str>) -> Result<Root<'s, Array<Str>>, Panic<'s>> {
        let text = gc.str(&this);
        let bounds: SmallVec<[[usize; 2]; 32]> = text
            .lines()
            .map(|line| {
                let start = offset_in(text, line);
                [start, start + line.len()]
            })
            .collect();
        Ok(gc.alloc_substrs(&this, &bounds))
    }

    fn index_of(this: &str, search: &str) -> Option<i64> {
        if search.is_empty() {
            Some(0)
        } else {
            #[allow(clippy::cast_possible_wrap)]
            this.find(search)
                .map(|byte_idx| this[..byte_idx].chars().count() as i64)
        }
    }

    fn last_index_of(this: &str, search: &str) -> Option<i64> {
        if search.is_empty() {
            #[allow(clippy::cast_possible_wrap)]
            Some(this.chars().count() as i64)
        } else {
            #[allow(clippy::cast_possible_wrap)]
            this.rfind(search)
                .map(|byte_idx| this[..byte_idx].chars().count() as i64)
        }
    }

    fn code_point_at(this: &str, index: i64) -> Option<i64> {
        resolve_char_at(this, index).map(|c| i64::from(u32::from(c)))
    }

    fn _replace_literal<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Str>,
        search: Root<'s, Str>,
        replacement: Root<'s, Str>,
    ) -> Result<Root<'s, Str>, Panic<'s>> {
        Ok(replace_literal(gc, this, &search, &replacement, 1))
    }

    fn _replace_all_literal<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Str>,
        search: Root<'s, Str>,
        replacement: Root<'s, Str>,
    ) -> Result<Root<'s, Str>, Panic<'s>> {
        Ok(replace_literal(gc, this, &search, &replacement, usize::MAX))
    }

    fn is_numeric(this: &str) -> bool {
        this.chars().all(char::is_numeric)
    }

    fn is_alphabetic(this: &str) -> bool {
        this.chars().all(char::is_alphabetic)
    }

    fn is_alphanumeric(this: &str) -> bool {
        this.chars().all(char::is_alphanumeric)
    }

    fn is_uppercase(this: &str) -> bool {
        this.chars().all(char::is_uppercase)
    }

    fn is_lowercase(this: &str) -> bool {
        this.chars().all(char::is_lowercase)
    }

    fn is_whitespace(this: &str) -> bool {
        this.chars().all(char::is_whitespace)
    }

    fn is_control(this: &str) -> bool {
        this.chars().all(char::is_control)
    }

    fn is_graphic(this: &str) -> bool {
        this.chars().all(|c| !c.is_control() && !c.is_whitespace())
    }

    fn is_ascii(this: &str) -> bool {
        this.is_ascii()
    }

    fn is_ascii_numeric(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_digit())
    }

    fn is_ascii_alphabetic(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_alphabetic())
    }

    fn is_ascii_alphanumeric(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_alphanumeric())
    }

    fn is_ascii_uppercase(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_uppercase())
    }

    fn is_ascii_lowercase(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_lowercase())
    }

    fn is_ascii_whitespace(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_whitespace())
    }

    fn is_ascii_control(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_control())
    }

    fn is_ascii_graphic(this: &str) -> bool {
        this.bytes().all(|b| b.is_ascii_graphic())
    }

    fn is_ascii_hex(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_hexdigit())
    }

    fn to_code_points(this: &str) -> Vec<i64> {
        this.chars().map(|c| i64::from(u32::from(c))).collect()
    }

    fn from_code_points(
        unicode: Vec<i64>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>>
    {
        let mut result = String::with_capacity(unicode.len());
        for (i, n) in unicode.into_iter().enumerate() {
            let Some(cp) = u32::try_from(n).ok().and_then(char::from_u32) else {
                return Err(crate::bindings::errors::InvalidArgument::Owned {
                    message: format!(
                        "string.from_code_points: value {n} at index {i} is not a valid Unicode code point (must be in [0, 0x10FFFF] and not a surrogate)"
                    ),
                }
                .into());
            };
            result.push(cp);
        }
        Ok(result)
    }
}

// ============================================================================
// `baml.Uint8Array`
// ============================================================================

impl crate::bindings::Uint8Array::Rust for Natives {
    fn from_hex(
        hex: &str,
    ) -> Result<Vec<u8>, crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>>
    {
        let raw = hex.as_bytes();
        if !raw.len().is_multiple_of(2) {
            return Err(crate::bindings::errors::InvalidArgument::Owned {
                message: "from_hex: odd-length hex string".to_string(),
            }
            .into());
        }
        let mut bytes = Vec::with_capacity(raw.len() / 2);
        for pair in raw.as_chunks::<2>().0 {
            let (Some(hi), Some(lo)) = (hex_nibble(pair[0]), hex_nibble(pair[1])) else {
                return Err(crate::bindings::errors::InvalidArgument::Owned {
                    message: "from_hex: invalid hex character".to_string(),
                }
                .into());
            };
            bytes.push((hi << 4) | lo);
        }
        Ok(bytes)
    }

    fn to_hex(this: &[u8]) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut s = String::with_capacity(this.len() * 2);
        for &b in this {
            s.push(HEX[(b >> 4) as usize] as char);
            s.push(HEX[(b & 0x0f) as usize] as char);
        }
        s
    }

    fn from_base64(
        base64: &str,
    ) -> Result<Vec<u8>, crate::bindings::OwnedThrow<crate::bindings::errors::InvalidArgument::Owned>>
    {
        let trimmed = base64.trim_end_matches('=');
        let mut vals = Vec::with_capacity(trimmed.len());
        for b in trimmed.bytes() {
            let v = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' | b'-' => 62,
                b'/' | b'_' => 63,
                _ => {
                    return Err(crate::bindings::errors::InvalidArgument::Owned {
                        message: "from_base64: invalid base64 character".to_string(),
                    }
                    .into());
                }
            };
            vals.push(v);
        }
        if vals.len() % 4 == 1 {
            return Err(crate::bindings::errors::InvalidArgument::Owned {
                message: "from_base64: invalid base64 length".to_string(),
            }
            .into());
        }
        let mut bytes = Vec::with_capacity((vals.len() * 3) / 4);
        for chunk in vals.chunks(4) {
            let v0 = chunk[0];
            let v1 = chunk[1];
            bytes.push((v0 << 2) | (v1 >> 4));
            if chunk.len() >= 3 {
                let v2 = chunk[2];
                bytes.push(((v1 & 0x0f) << 4) | (v2 >> 2));
                if chunk.len() == 4 {
                    let v3 = chunk[3];
                    bytes.push(((v2 & 0x03) << 6) | v3);
                }
            }
        }
        Ok(bytes)
    }

    fn to_base64(this: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::with_capacity(this.len().div_ceil(3) * 4);
        for chunk in this.chunks(3) {
            let b0 = u32::from(chunk[0]);
            let b1 = if chunk.len() > 1 {
                u32::from(chunk[1])
            } else {
                0
            };
            let b2 = if chunk.len() > 2 {
                u32::from(chunk[2])
            } else {
                0
            };
            let triple = (b0 << 16) | (b1 << 8) | b2;
            s.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
            s.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
            s.push(if chunk.len() > 1 {
                TABLE[((triple >> 6) & 0x3f) as usize] as char
            } else {
                '='
            });
            s.push(if chunk.len() > 2 {
                TABLE[(triple & 0x3f) as usize] as char
            } else {
                '='
            });
        }
        s
    }
}

// ============================================================================
// `baml.hash.DefaultHasher`
// ============================================================================

impl crate::bindings::hash::DefaultHasher::Rust for crate::hash::DefaultHasher {
    fn new<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::hash::DefaultHasher::Instance>,
        crate::bindings::Panic<'s>,
    > {
        Ok(crate::bindings::hash::DefaultHasher::instance(
            gc,
            Self(Mutex::new(std::collections::hash_map::DefaultHasher::new())),
        ))
    }

    fn _write<'s>(
        &self,
        gc: &mut crate::bindings::__rt::Gc<'s>,
        bytes: crate::bindings::__rt::Root<'s, crate::bindings::__rt::Bytes>,
    ) -> Result<(), crate::bindings::Panic<'s>> {
        let slice = gc.bytes(&bytes);
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(&slice);
        Ok(())
    }

    fn _finish<'s>(
        &self,
        _gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<i64, crate::bindings::Panic<'s>> {
        let hash = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .finish();
        Ok(hash.cast_signed())
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt as NumBigInt;

    use crate::{
        Natives,
        bindings::{
            Bigint::Rust as BigintRust, Float::Rust as FloatRust, Int::Rust as IntRust,
            String::Rust as StringRust, Uint8Array::Rust as BytesRust,
        },
        from_rt_bigint, to_rt_bigint,
    };

    #[test]
    fn bigint_math_and_parse() {
        let ten = to_rt_bigint(&NumBigInt::from(10));
        assert_eq!(
            from_rt_bigint(&<Natives as BigintRust>::isqrt(ten.clone()).unwrap()),
            NumBigInt::from(3)
        );
        assert!(<Natives as BigintRust>::isqrt(to_rt_bigint(&NumBigInt::from(-1))).is_err());

        let thousand = to_rt_bigint(&NumBigInt::from(1000));
        assert_eq!(
            from_rt_bigint(&<Natives as BigintRust>::ilog(thousand, ten).unwrap()),
            NumBigInt::from(3)
        );

        let parsed = <Natives as BigintRust>::parse("-123456789012345678901234567890").unwrap();
        assert_eq!(
            from_rt_bigint(&parsed).to_string(),
            "-123456789012345678901234567890"
        );
        assert!(<Natives as BigintRust>::parse("1_000").is_err());
        assert_eq!(
            <Natives as BigintRust>::to_int(to_rt_bigint(&NumBigInt::from(42))).unwrap(),
            42
        );
        assert!(<Natives as BigintRust>::to_int(parsed).is_err());

        let lower = to_rt_bigint(&NumBigInt::from(0));
        let upper = to_rt_bigint(&NumBigInt::from(10));
        assert_eq!(
            <Natives as BigintRust>::_random_byte_count(lower.clone(), upper.clone()),
            1
        );
        let draw = <Natives as BigintRust>::_random_in_range(&[5], lower, upper);
        assert_eq!(from_rt_bigint(&draw), NumBigInt::from(5));
    }

    #[test]
    fn string_bytes_int_float_basics() {
        assert_eq!(<Natives as StringRust>::index_of("héllo", "l"), Some(2));
        assert_eq!(<Natives as StringRust>::code_point_at("abc", -1), Some(99));
        assert_eq!(
            <Natives as StringRust>::from_code_points(vec![65, 66]).unwrap(),
            "AB"
        );
        assert_eq!(<Natives as BytesRust>::to_hex(&[0xde, 0xad]), "dead");
        assert_eq!(
            <Natives as BytesRust>::from_hex("dead").unwrap(),
            vec![0xde, 0xad]
        );
        assert_eq!(<Natives as BytesRust>::to_base64(b"hi"), "aGk=");
        assert_eq!(<Natives as BytesRust>::from_base64("aGk=").unwrap(), b"hi");
        assert_eq!(<Natives as IntRust>::parse("-42").unwrap(), -42);
        assert!((<Natives as FloatRust>::signum(f64::NAN) - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn trim_ws_matches_str_trim() {
        for s in [
            "",
            " ",
            "  hi  ",
            "\t\n\x0b\x0c\r x \r\n",
            "\u{a0}hi\u{a0}",
            " \u{2003} a \u{2003} ",
            "\u{85}",
            "x\u{1c}",
            "é ",
            " é",
            "\u{3000}\u{3000}",
            "a b",
        ] {
            assert_eq!(crate::trim_ws(s), s.trim(), "{s:?}");
            assert_eq!(crate::trim_start_ws(s), s.trim_start(), "{s:?}");
            assert_eq!(crate::trim_end_ws(s), s.trim_end(), "{s:?}");
        }
    }
}
