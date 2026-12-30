//! Byte-format primitives shared by the encoder and the decoder.
//!
//! The format itself is specified in the crate README. All
//! integers are little-endian. This module holds only the constants, the
//! bounds-checked [`Reader`] and the [`Writer`] helpers.

/// Maximum nesting depth of a value in either direction.
pub const MAX_DEPTH: usize = 256;

/// Dynamic (self-describing) value tags.
pub mod dyn_tag {
    pub const NULL: u8 = 0;
    pub const BOOL: u8 = 1;
    pub const INT: u8 = 2;
    pub const FLOAT: u8 = 3;
    pub const STRING: u8 = 4;
    pub const BYTES: u8 = 5;
    pub const BIGINT: u8 = 6;
    pub const LIST: u8 = 7;
    pub const MAP: u8 = 8;
    pub const TUPLE: u8 = 9;
    /// An instance of a class listed in the export table: `u32` type id, then the typed fields.
    pub const INSTANCE: u8 = 10;
    /// A variant of an enum listed in the export table: `u32` type id, `u32` variant index.
    pub const ENUM: u8 = 11;
    /// A value that crosses as a handle (function, future, opaque object):
    /// `u64` handle, then a `u8` kind (see [`super::handle_kind`]).
    pub const HANDLE: u8 = 12;
    /// An instance of a class not listed in the export table: class name, then
    /// `u32` field count and `(field name, dynamic value)` pairs.
    pub const UNLISTED_INSTANCE: u8 = 13;
    /// A variant of an enum not listed in the export table: enum name, variant name.
    pub const UNLISTED_ENUM: u8 = 14;
    /// Host to library only: a host function, `u64` host function id.
    pub const HOST_FUNCTION: u8 = 15;
    /// Host → library, only where the declared type is a union: `u32` member
    /// index (as `describe` lists the members), then the value in that
    /// member's typed form. Lets a host that knows the member say so.
    pub const MEMBER: u8 = 16;
    /// A host value, both directions: `u64` token the host chose. Also the
    /// typed form wherever the declared type is `baml.host.Value`.
    pub const HOST_VALUE: u8 = 17;
    /// A `reflect.Type` value, both directions: its description (`len`, then
    /// UTF-8 JSON in the form `describe` writes types and
    /// `baml_lib_instantiate` reads them). Also the typed form's content
    /// wherever the declared type is `type` (there without the tag).
    pub const TYPE: u8 = 18;
    /// A ref handle returned by Bridge3 handle operations and `RETURN_HANDLE`
    /// dynamic outputs: `u64` handle id, `u8` handle kind, `u32` type id
    /// (`u32::MAX` for non-named handles such as list/map/bytes/string/bigint/tuple).
    pub const REF_HANDLE: u8 = 19;
}

/// What a dynamic handle (tag 12 or tag 19) names.
pub mod handle_kind {
    pub const FUNCTION: u8 = 0;
    pub const FUTURE: u8 = 1;
    /// Opaque `rust class` object.
    pub const OBJECT: u8 = 2;
    /// Concrete BAML `class` instance.
    pub const INSTANCE: u8 = 3;
    pub const LIST: u8 = 4;
    pub const MAP: u8 = 5;
    pub const BYTES: u8 = 6;
    /// `StringObject`, `SmallStringObject`, or `StringSliceObject`.
    pub const STRING: u8 = 7;
    pub const BIGINT: u8 = 8;
    pub const TUPLE: u8 = 9;
}

/// `u8` before a function-typed argument: a handle the host got from the library.
pub const FUNCTION_ARG_HANDLE: u8 = 0;
/// `u8` before a function-typed argument: a host function id.
pub const FUNCTION_ARG_HOST: u8 = 1;

/// Presence byte before each top-level argument.
pub const ARG_OMITTED: u8 = 0;
/// Pure value argument (identical to format v5).
pub const ARG_PRESENT: u8 = 1;
/// Top-level `u64` handle id argument.
pub const ARG_HANDLE: u8 = 2;
/// Mixed value/handle tree argument (uses [`VALUE_INLINE`] / [`VALUE_HANDLE`]).
pub const ARG_MIXED: u8 = 3;

/// Mixed-mode discriminator: inline typed value follows.
pub const VALUE_INLINE: u8 = 0;
/// Mixed-mode discriminator: `u64` handle id follows.
pub const VALUE_HANDLE: u8 = 1;

/// Bounds-checked reader over untrusted bytes. Every read checks the length
/// first; nothing here allocates more than the bytes it has already checked.
pub struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
    /// Remaining number of values the input may still produce. Values that
    /// take at least one byte are bounded by the input length anyway; this
    /// bounds the zero-byte ones (`null`, literals, empty classes and tuples).
    budget: usize,
    /// Elements the decoder may still reserve ahead of reading them, shared by
    /// every container of the input (one per input byte). A container that
    /// claims more grows as its elements are actually read.
    reserve_left: usize,
}

impl<'a> Reader<'a> {
    /// Number of values a zero-byte encoding may add beyond one per input byte.
    const EXTRA_BUDGET: usize = 1 << 16;

    pub fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            budget: bytes.len().saturating_add(Self::EXTRA_BUDGET),
            reserve_left: bytes.len(),
        }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    /// Charges one value against the budget.
    pub fn charge(&mut self) -> Result<(), String> {
        if self.budget == 0 {
            return Err("too many values in the input".to_string());
        }
        self.budget -= 1;
        Ok(())
    }

    /// Checks that `count` more values may follow, and returns a capacity that
    /// is safe to pre-allocate for them (taken from the shared reserve budget).
    pub fn check_count(&mut self, count: usize) -> Result<usize, String> {
        if count > self.budget {
            return Err(format!(
                "length {count} is larger than the input can hold (at offset {})",
                self.pos
            ));
        }
        let cap = count.min(self.remaining()).min(self.reserve_left);
        self.reserve_left -= cap;
        Ok(cap)
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if n > self.remaining() {
            return Err(format!(
                "input ends early: need {n} bytes at offset {}, have {}",
                self.pos,
                self.remaining()
            ));
        }
        let out = &self.bytes[self.pos..self.pos + n];
        self.pos += n;
        Ok(out)
    }

    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }

    /// The next byte, without consuming it.
    pub fn peek_u8(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    pub fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn u64(&mut self) -> Result<u64, String> {
        let b = self.take(8)?;
        let mut a = [0u8; 8];
        a.copy_from_slice(b);
        Ok(u64::from_le_bytes(a))
    }

    pub fn i64(&mut self) -> Result<i64, String> {
        Ok(self.u64()?.cast_signed())
    }

    pub fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_bits(self.u64()?))
    }

    pub fn bool(&mut self) -> Result<bool, String> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!(
                "invalid bool byte {other} at offset {}",
                self.pos - 1
            )),
        }
    }

    /// Reads an optional's presence byte (0 absent, 1 present).
    pub fn present(&mut self) -> Result<bool, String> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(format!(
                "invalid presence byte {other} for an optional at offset {} (expected 0 or 1)",
                self.pos - 1
            )),
        }
    }

    /// Reads a `u32` length, then that many bytes.
    pub fn blob(&mut self) -> Result<&'a [u8], String> {
        let len = self.u32()? as usize;
        self.take(len)
    }

    /// Reads a length-prefixed UTF-8 string.
    pub fn str(&mut self) -> Result<&'a str, String> {
        let at = self.pos;
        let bytes = self.blob()?;
        std::str::from_utf8(bytes).map_err(|_| format!("invalid UTF-8 in string at offset {at}"))
    }

    /// Reads a `u32` element count and checks it against the input.
    pub fn count(&mut self) -> Result<(usize, usize), String> {
        let n = self.u32()? as usize;
        let cap = self.check_count(n)?;
        Ok((n, cap))
    }

    /// Reads a bigint as `(negative, little-endian magnitude limbs)`.
    pub fn bigint(&mut self) -> Result<(bool, Vec<u64>), String> {
        let negative = self.bool()?;
        let mag = self.blob()?;
        let mut limbs = Vec::with_capacity(mag.len().div_ceil(8));
        for chunk in mag.chunks(8) {
            let mut a = [0u8; 8];
            a[..chunk.len()].copy_from_slice(chunk);
            limbs.push(u64::from_le_bytes(a));
        }
        Ok((negative, limbs))
    }
}

/// Append helpers for the output buffer.
pub trait Writer {
    fn put_u8(&mut self, v: u8);
    fn put_u32(&mut self, v: u32);
    fn put_u64(&mut self, v: u64);
    /// Writes a `u32` length and the bytes. Fails above 4 GiB.
    fn put_blob(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Writes a `u32` count. Fails above `u32::MAX`.
    fn put_count(&mut self, n: usize) -> Result<(), String>;
}

impl Writer for Vec<u8> {
    fn put_u8(&mut self, v: u8) {
        self.push(v);
    }

    fn put_u32(&mut self, v: u32) {
        self.extend_from_slice(&v.to_le_bytes());
    }

    fn put_u64(&mut self, v: u64) {
        self.extend_from_slice(&v.to_le_bytes());
    }

    fn put_blob(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.put_count(bytes.len())?;
        self.extend_from_slice(bytes);
        Ok(())
    }

    fn put_count(&mut self, n: usize) -> Result<(), String> {
        let n = u32::try_from(n).map_err(|_| format!("length {n} does not fit in 32 bits"))?;
        self.put_u32(n);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_refuses_short_and_bad_input() {
        let mut r = Reader::new(&[1, 2, 3]);
        assert!(r.u32().is_err());
        let mut r = Reader::new(&[7]);
        assert!(r.bool().is_err());
        // A length larger than the input never allocates.
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0xff]);
        assert!(r.blob().is_err());
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0x7f]);
        assert!(r.count().is_err());
        // Nested containers share one reserve budget: the total stays below the input size.
        let input = [0u8; 64];
        let mut r = Reader::new(&input);
        let total: usize = (0..20).map(|_| r.check_count(60).unwrap()).sum();
        assert!(total <= input.len(), "reserved {total}");
        let mut r = Reader::new(&[2, 0, 0, 0, 0xc3, 0x28]);
        assert!(r.str().is_err());
    }

    #[test]
    fn writer_round_trips_scalars() {
        let mut out = Vec::new();
        out.put_u8(1);
        out.put_u32(0xdead_beef);
        out.put_u64(u64::MAX - 1);
        out.put_blob(b"Ada").unwrap();
        let mut r = Reader::new(&out);
        assert!(r.bool().unwrap());
        assert_eq!(r.u32().unwrap(), 0xdead_beef);
        assert_eq!(r.u64().unwrap(), u64::MAX - 1);
        assert_eq!(r.str().unwrap(), "Ada");
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn bigint_magnitude_is_padded_into_limbs() {
        let mut r = Reader::new(&[1, 9, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        let (neg, limbs) = r.bigint().unwrap();
        assert!(neg);
        assert_eq!(limbs, vec![0x0807_0605_0403_0201, 9]);
    }
}
