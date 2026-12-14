#![forbid(unsafe_code)]

use baml_bindings::{StrLease, spawn_blocking};
use sha2::{Digest, Sha256};

pub struct Functions;

impl baml_bindings::Functions for Functions {
    async fn sha256_hex(input: StrLease) -> String {
        spawn_blocking(move || hex::encode(Sha256::digest(input.as_bytes()))).await
    }

    async fn sha256_prefix(input: StrLease, prefix_len: i64) -> String {
        let keep = prefix_len.clamp(0, 64) as usize;
        spawn_blocking(move || {
            let full = hex::encode(Sha256::digest(input.as_bytes()));
            full[..keep.min(full.len())].to_owned()
        })
        .await
    }
}
