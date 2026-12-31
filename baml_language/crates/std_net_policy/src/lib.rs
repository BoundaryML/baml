//! The rules `baml.http` and `baml.ws` follow on every target: what a valid
//! URL, method and header is, which credentials a URL carries, and how limits
//! and header values convert. The crates that use it only move bytes.

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

mod headers;
mod json;
mod limits;
mod url;

pub use headers::{basic_auth, check_header, check_method, header_text, is_credential_header};
pub use json::{JsonReader, write_json_str};
pub use limits::{Instant, check_fits, duration_ms, duration_to_owned, timeout_from_le_bytes};
pub use url::{InvalidUrl, Url};
