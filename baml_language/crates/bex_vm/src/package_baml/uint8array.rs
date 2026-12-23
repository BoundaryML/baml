use bex_vm_types::Value;

use super::{BamlClassUint8Array, PackageBamlImpl};
use crate::{
    BexVm, VmPanic,
    array_index::resolve_slice_bound,
    errors::{VmBamlError, VmRustFnError},
};

impl BamlClassUint8Array for PackageBamlImpl {
    fn concat(uint8array: &[u8], other: &[u8]) -> Vec<u8> {
        uint8array.iter().chain(other).copied().collect()
    }

    fn slice(uint8array: &[u8], start: i64, end: i64) -> Vec<u8> {
        let start = resolve_slice_bound(start, uint8array.len());
        // An `end` resolving before `start` yields an empty slice.
        let end = resolve_slice_bound(end, uint8array.len()).max(start);
        uint8array[start..end].to_vec()
    }

    fn zeroes(size: i64) -> Result<Vec<u8>, VmRustFnError> {
        let size = usize::try_from(size).map_err(|_| VmBamlError::InvalidArgument {
            message: format!("Invalid size {size} for uint8array"),
        })?;
        let mut v = Vec::new();
        v.try_reserve(size).map_err(|_| VmPanic::AllocFailure {
            message: format!("Allocation of {size} bytes for new uint8array failed"),
        })?;
        v.resize(size, 0u8);
        Ok(v)
    }

    fn from_hex(hex: &bex_str::BexStr) -> Result<Vec<u8>, VmRustFnError> {
        #[inline]
        const fn parse_hex_digit(c: u8) -> Option<u8> {
            match c {
                b'0'..=b'9' => Some(c - b'0'),
                b'a'..=b'f' | b'A'..=b'F' => Some((c & 0x1F) + 9),
                _ => None,
            }
        }
        let (chunks, &[]) = hex.as_bytes().as_chunks::<2>() else {
            return Err(VmBamlError::InvalidArgument {
                message: "hex string must have even length".to_string(),
            }
            .into());
        };
        chunks
            .iter()
            .enumerate()
            .map(|(i, &[hi, lo]): (usize, &[u8; 2])| {
                let hi = parse_hex_digit(hi).ok_or(VmBamlError::InvalidArgument {
                    message: format!(
                        "uint8array.from_hex: invalid hex digit at position {}",
                        i * 2
                    ),
                })?;
                let lo = parse_hex_digit(lo).ok_or(VmBamlError::InvalidArgument {
                    message: format!(
                        "uint8array.from_hex: invalid hex digit at position {}",
                        i * 2 + 1
                    ),
                })?;
                Ok(hi << 4 | lo)
            })
            .collect()
    }

    fn to_hex(uint8array: &[u8]) -> bex_str::BexStr {
        use std::fmt::Write;
        let mut s = String::with_capacity(uint8array.len() * 2);
        for &b in uint8array {
            let Ok(()) = write!(s, "{b:02x}") else {
                unreachable!("write!() to `String` should never fail");
            };
        }
        bex_str::BexStr::from(s)
    }

    fn from_base64(base64_str: &bex_str::BexStr) -> Result<Vec<u8>, VmRustFnError> {
        decode_base64_permissive(base64_str.as_str())
            .map_err(|msg| VmRustFnError::BamlError(VmBamlError::InvalidArgument { message: msg }))
    }

    fn to_base64(uint8array: &[u8]) -> bex_str::BexStr {
        use base64::Engine;
        bex_str::BexStr::from(base64::engine::general_purpose::STANDARD.encode(uint8array))
    }

    fn _to_string_impl(uint8array: &[u8]) -> bex_str::BexStr {
        bex_str::BexStr::from(String::from_utf8_lossy(uint8array).into_owned())
    }

    fn sort(vm: &mut BexVm, uint8array: &Value) -> Result<(), VmRustFnError> {
        vm.as_uint8array_mut(uint8array)?.sort_unstable();
        Ok(())
    }
}

/// Decodes canonical standard (`+`/`/`) or URL-safe (`-`/`_`) base64, with or
/// without `=` padding, rejecting malformed padding and non-zero discarded
/// trailing bits (matching `std_core`'s `Uint8Array.from_base64`).
fn decode_base64_permissive(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim_end_matches('=');
    let pad_len = input.len() - trimmed.len();
    if pad_len > 2 || (pad_len > 0 && !input.len().is_multiple_of(4)) {
        return Err("failed to decode base64: invalid padding".to_string());
    }
    let mut vals = Vec::with_capacity(trimmed.len());
    for b in trimmed.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err("failed to decode base64: invalid base64 character".to_string()),
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        return Err("failed to decode base64: invalid base64 length".to_string());
    }
    let mut bytes = Vec::with_capacity((vals.len() * 3) / 4);
    for chunk in vals.chunks(4) {
        let v0 = chunk[0];
        let v1 = chunk[1];
        if (chunk.len() == 2 && v1 & 0x0f != 0) || (chunk.len() == 3 && chunk[2] & 0x03 != 0) {
            return Err("failed to decode base64: invalid trailing bits".to_string());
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

#[cfg(test)]
mod tests {
    use super::decode_base64_permissive;

    #[test]
    fn decodes_standard_and_urlsafe_padded_and_unpadded() {
        assert_eq!(decode_base64_permissive("aGk=").unwrap(), b"hi");
        assert_eq!(decode_base64_permissive("aGk").unwrap(), b"hi");
        assert_eq!(decode_base64_permissive("+/8=").unwrap(), &[0xfb, 0xff]);
        assert_eq!(decode_base64_permissive("-_8").unwrap(), &[0xfb, 0xff]);
        assert_eq!(decode_base64_permissive("-_8=").unwrap(), &[0xfb, 0xff]);
        assert_eq!(decode_base64_permissive("").unwrap(), b"");
    }

    #[test]
    fn rejects_invalid_base64_inputs() {
        assert!(decode_base64_permissive("a").is_err());
        assert!(decode_base64_permissive("aGk===").is_err());
        assert!(decode_base64_permissive("aGk==").is_err());
        assert!(decode_base64_permissive("Zh==").is_err());
        assert!(decode_base64_permissive("aGl=").is_err());
        assert!(decode_base64_permissive("ab!d").is_err());
    }
}
