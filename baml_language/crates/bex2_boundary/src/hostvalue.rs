//! Host values (`baml.host.Value`, format 5): a token the host owns, held
//! by BAML code. On this base `baml.host.Value` is a `rust "baml_runtime"
//! class`, so an instance is a `RustInstanceObject`; the library allocates
//! it with a Rust payload holding the token and the call id, whose drop
//! (run by the collector) posts `HOST_VALUE_DROPPED` through [`DropSink`].
//!
//! **Seam.** Track C owns this file; track B implements [`DropSink`] in
//! `library.rs`. The old `hostvalue.rs` (2d7a79548e) is the reference.

use bex2_heap_types::Value;

use crate::engine::Cx;

/// Where drop notices go (the library's event queue).
pub trait DropSink: Send + Sync {
    /// The collector freed the host value `token` brought in by `call`.
    fn host_value_dropped(&self, call: u64, token: u64);
    /// The collector freed the closure of host function `host_fn` made by `call`.
    fn host_fn_dropped(&self, call: u64, host_fn: u64);
}

/// A new `baml.host.Value` holding `token`, brought in by `call`.
pub fn new_host_value(_cx: &mut Cx, _call: u64, _token: u64) -> Result<Value, String> {
    Err("host values are not in the phase 0 skeleton".to_string())
}

/// The token of a `baml.host.Value` instance, or `None` for anything else.
pub fn host_value_token(_value: Value) -> Option<u64> {
    None
}
