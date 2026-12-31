use std::{
    mem::ManuallyDrop,
    path::{Path, PathBuf},
};

use baml_db::ProjectDatabase;
use baml_mir_linker::LinkedMirProgram;

/// What does nothing but free memory when it is dropped. A temporary folder, a
/// child process, a lock or a buffered writer must never be one: dropping those
/// has effects that the user needs.
pub(crate) trait OnlyMemory {}

impl OnlyMemory for ProjectDatabase {}
impl OnlyMemory for LinkedMirProgram {}

/// Keeps `value` until the process exits, which returns its memory to the system
/// at once. Freeing the many small allocations of a compile one by one takes up
/// to a quarter of a command's time.
///
/// Only for the last value of its kind that a command makes. What is made in a
/// loop, or by code that the language server runs too, would pile up.
pub(crate) fn until_exit<T: OnlyMemory>(value: T) -> ManuallyDrop<T> {
    ManuallyDrop::new(value)
}

/// 1-based line number at a byte `offset` within `text`.
///
/// Counts newline *bytes* rather than slicing the `str`, so an `offset` that
/// lands mid-codepoint (offsets are derived from byte-level scanning) can't
/// panic.
pub(crate) fn line_number_at_offset(text: &str, offset: usize) -> usize {
    let offset = offset.min(text.len());
    text.as_bytes()[..offset]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

pub(crate) fn relative_path(path: &Path, root: &Path) -> PathBuf {
    path.strip_prefix(root).unwrap_or(path).to_path_buf()
}
