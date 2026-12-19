#![warn(clippy::disallowed_methods)]

use std::sync::Arc;

use sys_types::runtime_io::RuntimeIo;

mod aws;
mod gcp;
mod io_bridge;
#[cfg(test)]
mod testing;

pub use aws::{AwsSignOptions, resolve_region, sign_request};
pub use gcp::{access_token, project_id, quota_project_id};
pub(crate) use io_bridge::BamlAuthIo;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    Access(String),
    Io(String),
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Access(m) | Self::Io(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for AuthError {}

pub(crate) fn bridge(io: Arc<dyn RuntimeIo>) -> BamlAuthIo {
    BamlAuthIo { io }
}
