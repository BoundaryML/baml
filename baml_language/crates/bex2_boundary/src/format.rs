//! Flat, non-recursive wire-format primitives (Format v7) shared by the
//! encoder, decoder, and scanner.
//!
//! Every value crossing the boundary in either direction is a single flat
//! `Slot` tagged by [`slot_tag`]: scalars/leaves inline, and every composite
//! heap object (`Instance`, `List`, `Map`, `Tuple`, `Opaque`, `Function`,
//! `Future`) — plus `String`, `Bytes`, and `BigInt` on output — as a live heap
//! handle. There are no nested/recursive value trees on the wire.
//!
//! All integers are little-endian.

/// Unified flat wire slot tags (Format v7, strictly non-recursive).
pub mod slot_tag {
    /// Null value (0 payload bytes).
    pub const NULL: u8 = 0;
    /// Boolean: `u8` (0 or 1).
    pub const BOOL: u8 = 1;
    /// Signed 64-bit integer: `i64` LE.
    pub const INT: u8 = 2;
    /// IEEE-754 float: `f64` LE.
    pub const FLOAT: u8 = 3;
    /// Flat UTF-8 string leaf: `u32` len + bytes.
    /// Host -> Lib: accepted for string/literal/unknown inputs and map keys.
    /// Lib -> Host: used for map keys and plain panic messages (normal string
    /// values return [`REF_HANDLE`] with [`super::handle_kind::STRING`]).
    pub const STRING: u8 = 4;
    /// Flat raw bytes leaf: `u32` len + bytes.
    /// Host -> Lib only (Lib -> Host returns [`REF_HANDLE`] with [`super::handle_kind::BYTES`]).
    pub const BYTES: u8 = 5;
    /// Flat arbitrary-precision integer leaf: `u8` negative + `u32` len + LE magnitude bytes.
    /// Host -> Lib only (Lib -> Host returns [`REF_HANDLE`] with [`super::handle_kind::BIGINT`]).
    pub const BIGINT: u8 = 6;
    /// Listed enum variant: `u32` type_id + `u32` variant_idx.
    pub const ENUM: u8 = 7;
    /// Unlisted enum variant: `str` enum_name + `str` variant_name.
    pub const UNLISTED_ENUM: u8 = 8;
    /// Host -> Lib live heap handle: `u64` handle_id.
    pub const HANDLE: u8 = 9;
    /// Lib -> Host live heap handle: `u64` handle_id + `u8` handle_kind + `u32` type_id
    /// (`u32::MAX` for unnamed handles: list/map/bytes/string/bigint/tuple/fn/future).
    pub const REF_HANDLE: u8 = 10;
    /// Host -> Lib host function id: `u64` host_fn_id.
    pub const HOST_FUNCTION: u8 = 11;
    /// Host value token (both directions): `u64` token.
    pub const HOST_VALUE: u8 = 12;
    /// Reflected type descriptor (both directions): `u32` len + UTF-8 JSON.
    pub const TYPE: u8 = 13;
    /// Host -> Lib omitted default parameter (export calls only): 0 payload bytes.
    pub const OMITTED: u8 = 14;
    /// Flat panic record (no handles, non-recursive):
    /// `str` class_name + `u32` field_count + (`str` field_name + flat leaf slot)*.
    pub const PANIC_RECORD: u8 = 15;
}

/// What a [`slot_tag::REF_HANDLE`] names.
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

/// Bounds-checked reader over untrusted flat wire bytes. Every read checks the
/// remaining length first; nothing here allocates more than the bytes checked.
pub struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    pub fn position(&self) -> usize {
        self.pos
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

    /// Reads a `u32` count of slots and verifies at least 1 byte per slot remains
    /// (every flat slot is at least 1 tag byte).
    pub fn slot_count(&mut self) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > self.remaining() {
            return Err(format!(
                "count {n} exceeds remaining {} bytes at offset {}",
                self.remaining(),
                self.pos
            ));
        }
        Ok(n)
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
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0xff]);
        assert!(r.blob().is_err());
        let mut r = Reader::new(&[0xff, 0xff, 0xff, 0x7f]);
        assert!(r.slot_count().is_err());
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
