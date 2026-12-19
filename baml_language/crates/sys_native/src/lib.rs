#![warn(clippy::disallowed_methods)]

use std::path::{Path, PathBuf};

pub mod host_dispatch;
mod host_impls;
#[cfg(feature = "bundle-http")]
mod http_client_body;
#[cfg(feature = "bundle-http")]
mod http_server;
mod installation;
mod io_impls;
mod process_signals;
pub mod shell;
#[cfg(feature = "bundle-http")]
mod sse;
#[cfg(feature = "bundle-http")]
mod ws;

pub use sys_ops::{SysOps, io};
pub use sys_types::{CallId, CompletionHandle, OpError, SysOp, SysOpContext, VmInternalError};

#[cfg(all(
    feature = "bundle-http",
    not(feature = "aws-crypto"),
    not(feature = "ring-crypto")
))]
compile_error!(
    "feature `bundle-http` requires a rustls crypto provider: enable `aws-crypto` (the default) or `ring-crypto`"
);

#[cfg(all(feature = "bundle-http", feature = "ring-crypto"))]
pub(crate) fn ensure_rustls_crypto_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(all(
    feature = "bundle-http",
    not(feature = "ring-crypto"),
    feature = "aws-crypto"
))]
pub(crate) fn ensure_rustls_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[cfg(not(feature = "bundle-http"))]
#[expect(dead_code)]
pub(crate) fn ensure_rustls_crypto_provider() {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkingDir {
    Process,
    Fixed(PathBuf),
}

impl WorkingDir {
    pub fn resolve(&self, path: &str) -> PathBuf {
        match self {
            Self::Process => PathBuf::from(path),
            Self::Fixed(base) => {
                let path = Path::new(path);
                if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    base.join(path)
                }
            }
        }
    }

    pub fn for_child(&self, requested: Option<&str>) -> Option<PathBuf> {
        match (requested, self) {
            (Some(dir), _) => Some(self.resolve(dir)),
            (None, Self::Fixed(base)) => Some(base.clone()),
            (None, Self::Process) => None,
        }
    }

    pub fn resolve_program(
        &self,
        program: &str,
        requested: Option<&str>,
    ) -> std::io::Result<PathBuf> {
        let has_directory = Path::new(program)
            .parent()
            .is_some_and(|dir| !dir.as_os_str().is_empty());
        if has_directory && !Path::new(program).is_absolute() {
            let base = match self.for_child(requested) {
                Some(base) => base,
                None => std::env::current_dir()?,
            };
            std::path::absolute(base.join(program))
        } else {
            Ok(PathBuf::from(program))
        }
    }
}

pub struct NativeSysOps {
    pub working_dir: WorkingDir,
}

impl NativeSysOps {
    pub fn new(working_dir: WorkingDir) -> Self {
        debug_assert!(
            match &working_dir {
                WorkingDir::Process => true,
                WorkingDir::Fixed(base) => base.is_absolute(),
            },
            "a fixed working directory must be absolute: {working_dir:?}"
        );
        Self { working_dir }
    }
}

impl Default for NativeSysOps {
    fn default() -> Self {
        Self::new(WorkingDir::Process)
    }
}

impl io::IoPackageBaml for NativeSysOps {}

pub trait SysOpsExt {
    fn native() -> Self;
    fn native_in(working_dir: PathBuf) -> Self;
}

impl SysOpsExt for SysOps {
    fn native() -> Self {
        SysOps::from_impl(NativeSysOps::default())
    }

    fn native_in(working_dir: PathBuf) -> Self {
        SysOps::from_impl(NativeSysOps::new(WorkingDir::Fixed(working_dir)))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bex_heap::{BexHeap, HeapPermitManager};

    use super::*;

    #[tokio::test]
    async fn runtime_io_static_methods_take_no_receiver() {
        let io = sys_ops::build_runtime_io(
            &Arc::new(SysOps::native()),
            &BexHeap::new(vec![]),
            &Arc::new(HeapPermitManager::new()),
            &SysOpContext::empty(),
        );

        let now = io.time_instant_now().await.expect("`Instant.now` runs");
        assert!(*now._nanoseconds > num_bigint::BigInt::ZERO);

        #[cfg(feature = "bundle-http")]
        {
            let response = io
                .http_response_new(
                    201,
                    indexmap::IndexMap::from([("x-sheep".to_owned(), "🐑".to_owned())]),
                    b"baa".to_vec(),
                )
                .await
                .expect("`Response.new` runs");
            assert_eq!(response.status_code, 201);
            assert_eq!(response.headers["x-sheep"], "🐑");
        }
    }
}
