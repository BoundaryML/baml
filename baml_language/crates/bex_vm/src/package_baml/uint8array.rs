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
        use base64::Engine;
        base64::engine::general_purpose::STANDARD
            .decode(base64_str.as_str())
            .map_err(|e| VmBamlError::InvalidArgument {
                message: format!("failed to decode base64: {e}"),
            })
            .map_err(VmRustFnError::BamlError)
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
