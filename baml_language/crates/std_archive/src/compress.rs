//! `baml.compress`: gzip in memory.

use std::io::{Read, Write};

use flate2::{Compression, read::MultiGzDecoder, write::GzEncoder};

pub(crate) fn gzip(data: &[u8], level: i64) -> Result<Vec<u8>, String> {
    let level = match u32::try_from(level) {
        Ok(n) if n <= 9 => n,
        _ => return Err(format!("Invalid level: {level}")),
    };
    let mut encoder = GzEncoder::new(Vec::new(), Compression::new(level));
    encoder.write_all(data).map_err(|e| e.to_string())?;
    encoder.finish().map_err(|e| e.to_string())
}

pub(crate) fn gunzip(data: &[u8], max_size: Option<i64>) -> Result<Vec<u8>, String> {
    let limit = match max_size {
        Some(n) => u64::try_from(n).unwrap_or(0),
        None => u64::MAX,
    };
    let mut out = Vec::new();
    MultiGzDecoder::new(data)
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| format!("baml.compress.gunzip: {e}"))?;
    if out.len() as u64 > limit {
        return Err(format!("Unzipped file exceeded max_size: {limit}"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_round_trips_at_every_level() {
        let input = b"ab".repeat(2000);
        for level in 0..=9 {
            let packed = gzip(&input, level).unwrap();
            assert_eq!(packed[..2], [0x1f, 0x8b]);
            // No timestamp, so the output is always the same.
            assert_eq!(packed[4..8], [0; 4]);
            assert_eq!(gunzip(&packed, None).unwrap(), input);
        }
        assert!(gzip(&input, 9).unwrap().len() < 100);
        assert_eq!(gunzip(&gzip(b"", 6).unwrap(), None).unwrap(), b"");
    }

    #[test]
    fn gzip_rejects_bad_levels() {
        for level in [-1, 10, i64::MAX, i64::MIN] {
            assert!(gzip(b"x", level).is_err(), "{level}");
        }
    }

    #[test]
    fn gunzip_joins_streams() {
        let mut packed = gzip(b"one ", 6).unwrap();
        packed.extend(gzip(b"two", 6).unwrap());
        assert_eq!(gunzip(&packed, None).unwrap(), b"one two");
    }

    #[test]
    fn gunzip_rejects_bad_data() {
        let packed = gzip(b"hello hello hello", 6).unwrap();
        let mut wrong_checksum = packed.clone();
        let at = packed.len() - 8;
        wrong_checksum[at] ^= 1;
        let mut trailing = packed.clone();
        trailing.extend(b"garbage");
        for bad in [
            b"".as_slice(),
            b"not gzip",
            &packed[..packed.len() - 4],
            &wrong_checksum,
            &trailing,
        ] {
            assert!(gunzip(bad, None).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn gunzip_stops_at_max_size() {
        let packed = gzip(&[b'a'; 1000], 6).unwrap();
        assert_eq!(gunzip(&packed, Some(1000)).unwrap().len(), 1000);
        assert!(gunzip(&packed, Some(999)).is_err());
        assert!(gunzip(&packed, Some(-1)).is_err());
        assert!(gunzip(&packed, Some(i64::MAX)).is_ok());
    }
}
