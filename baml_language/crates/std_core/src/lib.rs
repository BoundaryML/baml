//! Native BEP-092 implementation for core BAML types (`String`, `Float`, `Int`,
//! `Bigint`, `Uint8Array`, `baml.hash.DefaultHasher`, and `baml.path`).

#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::unused_async_trait_impl,
    clippy::used_underscore_items
)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

use std::{
    hash::Hasher as _,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

use num_bigint::{BigInt as NumBigInt, BigUint, Sign};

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
    impl Clone for DefaultHasher {
        fn clone(&self) -> Self {
            Self(Mutex::new(
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone(),
            ))
        }
    }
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

/// `Path::is_absolute`, which on wasm is always false because the target has no
/// path rules of its own. Hosts of wasm programs use Unix paths.
fn is_absolute(path: &Path) -> bool {
    if cfg!(windows) {
        path.is_absolute()
    } else {
        path.has_root()
    }
}

/// Makes `path` absolute without resolving symlinks, as `std::path::absolute`
/// does. `.` components and repeated slashes are removed, `..` components, a
/// trailing slash, and exactly two leading slashes are kept.
#[cfg(windows)]
async fn absolute_path(path: PathBuf) -> std::io::Result<PathBuf> {
    std::path::absolute(path)
}

#[cfg(not(windows))]
async fn absolute_path(path: PathBuf) -> std::io::Result<PathBuf> {
    let path = if is_absolute(&path) {
        path
    } else {
        on_working_dir(&baml_native_rt::host::current_dir().await?, &path)?
    };
    let text = path.to_string_lossy();
    let mut out = String::with_capacity(text.len());
    // A working directory without a root, such as `C:\dir` from a Windows host
    // of a wasm program, stays as it is.
    out.push_str(if text.starts_with("//") && !text.starts_with("///") {
        "//"
    } else if text.starts_with('/') {
        "/"
    } else {
        ""
    });
    let mut separator = "";
    for component in text.split('/').filter(|c| !c.is_empty() && *c != ".") {
        out.push_str(separator);
        out.push_str(component);
        separator = "/";
    }
    if text.ends_with('/') && !out.ends_with('/') {
        out.push('/');
    }
    Ok(out.into())
}

/// A wasm program on a Windows host has a working directory like `C:\dir`. The
/// Unix rules can append a relative path to it, but would take `D:\x` for a
/// relative path, so that is an error.
#[cfg(not(windows))]
fn on_working_dir(cwd: &str, path: &Path) -> std::io::Result<PathBuf> {
    let bytes = path.as_os_str().as_encoded_bytes();
    let windows_root = bytes.starts_with(b"\\")
        || matches!(bytes, [drive, b':', ..] if drive.is_ascii_alphabetic());
    if windows_root && !cwd.starts_with('/') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "a WebAssembly program cannot resolve the Windows path {}",
                path.display()
            ),
        ));
    }
    Ok(Path::new(cwd).join(path))
}

/// Replaces a leading `~` component with the home directory, if there is one.
fn expand_home(path: &str) -> std::io::Result<PathBuf> {
    let Ok(rest) = Path::new(path).strip_prefix("~") else {
        return Ok(path.into());
    };
    Ok(match baml_native_rt::host::home_dir()? {
        Some(home) => Path::new(&home).join(rest),
        None => path.into(),
    })
}

async fn absolute(path: &str, base: Option<&str>) -> std::io::Result<String> {
    let joined = Path::new(base.unwrap_or_default()).join(expand_home(path)?);
    let absolute = if joined.as_os_str().is_empty() {
        if base.is_some() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "cannot make an empty path absolute",
            ));
        }
        Path::new(&baml_native_rt::host::current_dir().await?).join("")
    } else {
        absolute_path(joined).await?
    };
    absolute
        .into_os_string()
        .into_string()
        .map_err(|_| std::io::Error::other("Path is not valid UTF-8"))
}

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
        is_absolute(Path::new(&path))
    }

    async fn _absolute(
        path: String,
        base: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        absolute(&path, base.as_deref()).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::Unsupported {
                crate::bindings::OwnedThrow::Panic(crate::bindings::OwnedPanic::HostUnavailable(
                    crate::bindings::panics::HostUnavailable::Owned {
                        resource: "filesystem".to_string(),
                        message: format!("baml.path.absolute: {e}"),
                    },
                ))
            } else {
                crate::bindings::errors::Io::Owned {
                    message: e.to_string(),
                }
                .into()
            }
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

impl crate::bindings::String::Rust for Natives {
    fn to_lower_case(this: &str) -> String {
        this.to_lowercase()
    }

    fn to_upper_case(this: &str) -> String {
        this.to_uppercase()
    }

    fn trim(this: &str) -> String {
        this.trim().to_owned()
    }

    fn trim_start(this: &str) -> String {
        this.trim_start().to_owned()
    }

    fn trim_end(this: &str) -> String {
        this.trim_end().to_owned()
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

    fn split(this: &str, delimiter: &str) -> Vec<String> {
        if delimiter.is_empty() {
            this.chars().map(|c| c.to_string()).collect()
        } else {
            this.split(delimiter).map(str::to_owned).collect()
        }
    }

    fn lines(this: &str) -> Vec<String> {
        this.lines().map(str::to_owned).collect()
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

    fn _replace_literal(this: &str, search: &str, replacement: &str) -> String {
        this.replacen(search, replacement, 1)
    }

    fn _replace_all_literal(this: &str, search: &str, replacement: &str) -> String {
        this.replace(search, replacement)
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
        this.chars().all(|c| c.is_ascii_digit())
    }

    fn is_ascii_alphabetic(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_alphabetic())
    }

    fn is_ascii_alphanumeric(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_alphanumeric())
    }

    fn is_ascii_uppercase(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_uppercase())
    }

    fn is_ascii_lowercase(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_lowercase())
    }

    fn is_ascii_whitespace(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_whitespace())
    }

    fn is_ascii_control(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_control())
    }

    fn is_ascii_graphic(this: &str) -> bool {
        this.chars().all(|c| c.is_ascii_graphic())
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
        let pad_len = base64.len() - trimmed.len();
        if pad_len > 2 || (pad_len > 0 && !base64.len().is_multiple_of(4)) {
            return Err(crate::bindings::errors::InvalidArgument::Owned {
                message: "from_base64: invalid base64 padding".to_string(),
            }
            .into());
        }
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
            if (chunk.len() == 2 && v1 & 0x0f != 0) || (chunk.len() == 3 && chunk[2] & 0x03 != 0) {
                return Err(crate::bindings::errors::InvalidArgument::Owned {
                    message: "from_base64: invalid trailing bits".to_string(),
                }
                .into());
            }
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
        Ok(crate::bindings::hash::DefaultHasher::instance_cloneable(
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

    /// `std::path::absolute` is the reference for the Unix rules, which wasm
    /// programs share.
    #[cfg(unix)]
    #[test]
    fn absolute_paths_match_std() {
        use std::{
            future::Future,
            path::Path,
            pin::pin,
            task::{Context, Poll, Waker},
        };

        let absolute = |path: &str, base: Option<&str>| {
            let mut fut = pin!(crate::absolute(path, base));
            match fut.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
                Poll::Ready(out) => out.map_err(|e| e.to_string()),
                Poll::Pending => panic!("a native path needs no waiting"),
            }
        };
        let cwd = std::env::current_dir().unwrap();
        let paths = [
            "",
            ".",
            "./",
            "a",
            "a/",
            "a/.",
            "a//b",
            "./a/../b",
            "..",
            "/",
            "//",
            "///",
            "//a/b",
            "///a",
            "/a/./b//c/",
            "/..",
            "a b/é",
            "x~",
            "~x",
            "a/~",
        ];
        for base in [
            None,
            Some("/base"),
            Some("/base/"),
            Some("//net"),
            Some("rel"),
            Some(""),
        ] {
            for path in paths {
                let joined = base.map_or(cwd.as_path(), Path::new).join(path);
                let expected = std::path::absolute(joined)
                    .map(|p| p.to_str().unwrap().to_owned())
                    .map_err(|e| e.to_string());
                assert_eq!(absolute(path, base), expected, "{path:?} on {base:?}");
            }
        }
        let on_working_dir = |cwd, path| {
            let joined = crate::on_working_dir(cwd, Path::new(path));
            joined.ok().map(|p| p.to_str().unwrap().to_owned())
        };
        assert_eq!(on_working_dir("/w", r"C:\x").as_deref(), Some(r"/w/C:\x"));
        assert_eq!(on_working_dir(r"C:\w", "x").as_deref(), Some(r"C:\w/x"));
        for path in [r"C:\x", r"C:\Users\me/x", r"\x", r"\\host\x"] {
            assert_eq!(on_working_dir(r"C:\w", path), None, "{path}");
        }
        if let Some(home) = std::env::var_os("HOME") {
            let home = home.to_str().unwrap().trim_end_matches('/').to_owned();
            assert_eq!(absolute("~", Some("/b")).unwrap(), format!("{home}/"));
            assert_eq!(absolute("~/a//b", None).unwrap(), format!("{home}/a/b"));
        }
    }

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
        assert_eq!(<Natives as StringRust>::to_lower_case("HeLLo"), "hello");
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
        assert_eq!(<Natives as BytesRust>::from_base64("aGk").unwrap(), b"hi");
        assert_eq!(
            <Natives as BytesRust>::from_base64("-_8").unwrap(),
            vec![0xfb, 0xff]
        );
        assert!(<Natives as BytesRust>::from_base64("aGk==").is_err());
        assert!(<Natives as BytesRust>::from_base64("aGk===").is_err());
        assert!(<Natives as BytesRust>::from_base64("Zh==").is_err());
        assert!(<Natives as BytesRust>::from_base64("aGl=").is_err());
        assert_eq!(<Natives as IntRust>::parse("-42").unwrap(), -42);
        assert!((<Natives as FloatRust>::signum(f64::NAN) - 1.0).abs() < f64::EPSILON);
    }
}
