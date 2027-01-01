/// Compresses `data` with gzip (RFC 1952). `level` goes from 0 (no compression) to
/// 9 (smallest output). The same `data` and `level` always give the same bytes,
/// but those bytes may change between BAML versions.
///
/// # Throws
///
/// - `InvalidArgument` if `level` is not between 0 and 9, or the output does not fit in memory.
function gzip(data: uint8array, level: int = 6) -> uint8array throws root.errors.InvalidArgument {
    _gzip(data, level)
}

/// (internal)
//rust:async
rust "std_archive" function _gzip(data: uint8array, level: int) -> uint8array
    throws root.errors.InvalidArgument

/// Decompresses gzip `data`. If it holds several gzip streams back to back, their
/// contents are joined, like `gzip -d` does.
///
/// A small input can expand to a huge output, so set `max_size` (in bytes) when
/// `data` comes from someone you don't trust.
///
/// # Throws
///
/// - `InvalidArgument` if `data` is not valid gzip, is cut short, or expands to
///   more than `max_size` bytes or than fits in memory.
function gunzip(data: uint8array, max_size: int? = null) -> uint8array throws root.errors.InvalidArgument {
    _gunzip(data, max_size)
}

/// (internal)
//rust:async
rust "std_archive" function _gunzip(data: uint8array, max_size: int?) -> uint8array
    throws root.errors.InvalidArgument
