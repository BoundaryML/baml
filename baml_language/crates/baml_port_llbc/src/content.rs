//! Hashes of what files hold, which tell whether work a port kept from an
//! earlier one is still of the same inputs. Times do not: Charon's driver
//! and Cargo's registry write files whose times say nothing.

use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context as _, Result};
use xxhash_rust::xxh3::{Xxh3, xxh3_128};

/// A hash of the bytes of `file`.
pub(crate) fn of_file(file: &Path) -> Result<u128> {
    let bytes = std::fs::read(file).with_context(|| format!("reading {}", file.display()))?;
    Ok(xxh3_128(&bytes))
}

/// A hash of this program, which changes when what it makes of its inputs may.
pub(crate) fn of_porter() -> Result<u128> {
    static PORTER: OnceLock<u128> = OnceLock::new();
    if let Some(hash) = PORTER.get() {
        return Ok(*hash);
    }
    let exe = std::env::current_exe().context("locating this executable")?;
    let hash = of_file(&exe)?;
    Ok(*PORTER.get_or_init(|| hash))
}

/// A hash of several parts, each of which ends where the next starts.
#[derive(Default)]
pub(crate) struct Parts(Xxh3);

impl Parts {
    pub(crate) fn add(&mut self, part: &[u8]) -> &mut Self {
        self.0.update(&(part.len() as u64).to_le_bytes());
        self.0.update(part);
        self
    }

    pub(crate) fn hex(&self) -> String {
        format!("{:032x}", self.0.digest128())
    }
}
