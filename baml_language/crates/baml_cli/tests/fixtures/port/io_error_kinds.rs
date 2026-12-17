use std::io;

/// Each kind of `io::Error` value: a constant one (`write_all` into a full
/// buffer), a simple kind, an OS code and a custom error, and its message
/// after a round trip through `get_mut`.
pub fn kinds() -> String {
    use std::io::Write;
    let mut buffer = [0u8; 2];
    let mut out: &mut [u8] = &mut buffer;
    let full = out.write_all(b"abc").unwrap_err();
    let simple = io::Error::from(io::ErrorKind::TimedOut);
    let os = io::Error::from_raw_os_error(2);
    let mut custom = io::Error::new(io::ErrorKind::InvalidData, "bad bytes");
    let edited = custom.get_mut().is_some();
    format!(
        "{:?} {} | {:?} {} | {:?} | {:?} {} {}",
        full.kind(),
        full,
        simple.kind(),
        simple,
        os.raw_os_error(),
        custom.kind(),
        custom,
        edited
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_all_decode() {
        assert_eq!(
            kinds(),
            "WriteZero failed to write whole buffer | TimedOut timed out | Some(2) | InvalidData bad bytes true"
        );
    }
}
