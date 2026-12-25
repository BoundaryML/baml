//! BAML declarations the ported code relies on, emitted when used.

use crate::cx::Support;

/// The namespace a support file belongs in, and the last part of its name
/// there; the rest are in `root`.
pub(crate) fn namespace(s: Support) -> Option<(&'static str, &'static str)> {
    match s {
        Support::Std => Some(("rstd", "support")),
        Support::Os => Some(("rstd", "os")),
        Support::Threads => Some(("rstd", "threads")),
        Support::Process => Some(("rstd", "process")),
        Support::Futures => Some(("rstd", "futures")),
        Support::Tokio => Some(("rstd", "tokio")),
        Support::Some | Support::Result | Support::Cell | Support::BigConv | Support::Todo => None,
    }
}

pub(crate) fn source(s: Support) -> &'static str {
    match s {
        Support::Some => include_str!("support/some.baml"),
        Support::Result => include_str!("support/result.baml"),
        Support::Cell => include_str!("support/cell.baml"),
        Support::BigConv => include_str!("support/bigconv.baml"),
        Support::Todo => include_str!("support/todo.baml"),
        Support::Std => include_str!("support/std.baml"),
        Support::Os => include_str!("support/os.baml"),
        Support::Threads => include_str!("support/threads.baml"),
        Support::Process => include_str!("support/process.baml"),
        Support::Futures => include_str!("support/futures.baml"),
        Support::Tokio => include_str!("support/tokio.baml"),
    }
}
