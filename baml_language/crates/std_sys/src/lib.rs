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
        let args = gc.argv();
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
#[allow(unsafe_code)]
mod tests {
    extern crate bex2_runtime;

    use std::{
        future::Future,
        pin::pin,
        ptr,
        sync::Arc,
        task::{Context, Poll, Waker},
    };

    use baml_native_rt::{__glue, BamlCtx};
    use bex2_abi::{OSWorker, Runtime};
    use bex2_heap::StackMaps;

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

    fn call_sys_argv(worker: &mut OSWorker) -> Vec<String> {
        let ctx = ptr::from_mut(worker).cast::<BamlCtx>();
        let mut gc = unsafe { __glue::enter_gc(ctx) };
        let arr = Natives::argv(&mut gc).expect("baml.sys.argv should succeed");
        gc.to_owned::<Vec<String>>(&arr)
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

    #[test]
    fn runtime_set_argv_overrides_sys_argv_per_runtime() {
        let rt_a = Runtime::new(0, StackMaps::empty(), ptr::null());
        let rt_b = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker_a = OSWorker::new(Arc::clone(&rt_a));
        let mut worker_b = OSWorker::new(Arc::clone(&rt_b));

        // Unset runtime falls back to process `std::env::args()`.
        let expected_process_args: Vec<String> = std::env::args().collect();
        assert_eq!(call_sys_argv(&mut worker_a), expected_process_args);
        assert_eq!(rt_a.argv(), expected_process_args);

        // Overriding `rt_a` does not affect `rt_b`.
        rt_a.set_argv(vec![
            "app-a".to_string(),
            "--mode".to_string(),
            "fast".to_string(),
        ]);
        assert_eq!(
            call_sys_argv(&mut worker_a),
            vec!["app-a", "--mode", "fast"]
        );
        assert_eq!(call_sys_argv(&mut worker_b), expected_process_args);

        // Both runtimes independently hold their own `argv`.
        rt_b.set_argv(vec!["app-b".to_string(), "subcmd".to_string()]);
        assert_eq!(
            call_sys_argv(&mut worker_a),
            vec!["app-a", "--mode", "fast"]
        );
        assert_eq!(call_sys_argv(&mut worker_b), vec!["app-b", "subcmd"]);
    }
}
