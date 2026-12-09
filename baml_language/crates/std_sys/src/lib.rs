//! Native BEP-092 implementation for sync/host-info `baml.sys` functions.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

use std::{
    io::IsTerminal as _,
    path::{Path, PathBuf},
};

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

fn io_err(
    message: impl Into<String>,
) -> crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned> {
    crate::bindings::errors::Io::Owned {
        message: message.into(),
    }
    .into()
}

fn path_to_string(
    path: impl AsRef<Path>,
) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
    path.as_ref()
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| io_err("Path is not valid UTF-8"))
}

impl crate::bindings::sys::Rust for Natives {
    fn argv<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::__rt::Array<crate::bindings::__rt::Str>>,
        crate::bindings::Panic<'s>,
    > {
        let args = baml_native_rt::runtime_argv();
        let mut builder = gc.array_builder(args.len());
        for arg in &args {
            let _ = gc.try_scoped_unit::<std::convert::Infallible>(|sub| {
                let s = sub.alloc_str(arg);
                builder.push(sub, s);
                Ok(())
            });
        }
        Ok(builder.finish())
    }

    async fn pid() -> i64 {
        i64::from(std::process::id())
    }

    async fn current_dir()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        let dir = std::env::current_dir()
            .map_err(|e| io_err(format!("Failed to get current_dir: {e}")))?;
        path_to_string(dir)
    }

    async fn current_exe()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        let exe = std::env::current_exe()
            .map_err(|e| io_err(format!("Failed to get current_exe: {e}")))?;
        path_to_string(exe)
    }

    async fn home_dir()
    -> Result<Option<String>, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(|p| path_to_string(PathBuf::from(p)))
            .transpose()
    }

    async fn platform() -> String {
        std::env::consts::OS.to_string()
    }

    async fn host_target()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Ok(env!("BAML_HOST_TARGET").to_string())
    }

    async fn host_info() -> Result<
        crate::bindings::sys::HostInfo::Owned,
        crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
    > {
        Ok(crate::bindings::sys::HostInfo::Owned {
            platform: std::env::consts::OS.to_string(),
            architecture: std::env::consts::ARCH.to_string(),
            cpu_count: std::thread::available_parallelism()
                .ok()
                .and_then(|n| i64::try_from(n.get()).ok())
                .unwrap_or(0),
            stderr_is_terminal: std::io::stderr().is_terminal(),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        task::{Context, Poll, Waker},
    };

    use crate::{Natives, bindings::sys::Rust as _};

    fn block_on_ready<F: Future>(fut: F) -> F::Output {
        let mut fut = pin!(fut);
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("expected immediately ready future"),
        }
    }

    #[test]
    fn sys_host_queries_succeed() {
        assert!(block_on_ready(Natives::pid()) > 0);
        assert_eq!(block_on_ready(Natives::platform()), std::env::consts::OS);
        assert!(!block_on_ready(Natives::current_dir()).unwrap().is_empty());
        assert!(!block_on_ready(Natives::current_exe()).unwrap().is_empty());
        assert!(!block_on_ready(Natives::host_target()).unwrap().is_empty());
        let info = block_on_ready(Natives::host_info()).unwrap();
        assert_eq!(info.platform, std::env::consts::OS);
        assert_eq!(info.architecture, std::env::consts::ARCH);
        assert!(info.cpu_count >= 1);
    }
}
