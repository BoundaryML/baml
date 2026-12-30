//! Native BEP-092 implementation for sync/host-info `baml.sys` functions.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

type IoResult<T> = Result<T, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>;

trait SysPlatform {
    /// The process id, or `None` where there is no process.
    fn pid() -> Option<i64>;
    fn current_exe() -> IoResult<String>;
    fn platform() -> String;
    fn host_info() -> crate::bindings::sys::HostInfo::Owned;
}

#[cfg(not(target_family = "wasm"))]
type Platform = os::Os;
#[cfg(target_family = "wasm")]
type Platform = web::Web;

fn io_err(
    message: impl Into<String>,
) -> crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned> {
    crate::bindings::errors::Io::Owned {
        message: message.into(),
    }
    .into()
}

#[cfg(not(test))]
fn host_unavailable<'s>(
    gc: &mut crate::bindings::__rt::Gc<'s>,
    resource: &str,
    message: &str,
) -> crate::bindings::Panic<'s> {
    let resource = gc.alloc_str(resource);
    let message = gc.alloc_str(message);
    crate::bindings::Panic::HostUnavailable(crate::bindings::panics::HostUnavailable::alloc(
        gc, resource, message,
    ))
}

/// Unit tests have no program, so there is no BAML class to allocate.
#[cfg(test)]
fn host_unavailable<'s>(
    _gc: &mut crate::bindings::__rt::Gc<'s>,
    resource: &str,
    message: &str,
) -> crate::bindings::Panic<'s> {
    panic!("{resource}: {message}")
}

impl crate::bindings::sys::Rust for Natives {
    fn argv<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::__rt::Array<crate::bindings::__rt::Str>>,
        crate::bindings::Panic<'s>,
    > {
        if let Err(message) = baml_native_rt::sysop::require(baml_native_rt::sysop::ARGS, "args") {
            return Err(host_unavailable(gc, "args", &message));
        }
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

    fn pid<'s>(gc: &mut crate::bindings::__rt::Gc<'s>) -> Result<i64, crate::bindings::Panic<'s>> {
        Platform::pid().ok_or_else(|| {
            host_unavailable(gc, "process", "baml.sys.pid: this host has no process id")
        })
    }

    async fn current_dir()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        baml_native_rt::host::current_dir().await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::Unsupported {
                crate::bindings::OwnedThrow::Panic(crate::bindings::OwnedPanic::HostUnavailable(
                    crate::bindings::panics::HostUnavailable::Owned {
                        resource: "filesystem".to_string(),
                        message: format!("baml.sys.current_dir: {e}"),
                    },
                ))
            } else {
                io_err(format!("Failed to get current_dir: {e}"))
            }
        })
    }

    async fn current_exe()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Platform::current_exe()
    }

    async fn home_dir()
    -> Result<Option<String>, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        baml_native_rt::host::home_dir().map_err(|e| io_err(e.to_string()))
    }

    async fn platform() -> String {
        Platform::platform()
    }

    async fn host_target()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Ok(env!("BAML_HOST_TARGET").to_string())
    }

    async fn host_info() -> Result<
        crate::bindings::sys::HostInfo::Owned,
        crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>,
    > {
        Ok(Platform::host_info())
    }
}

/// Host queries answered by the operating system.
#[cfg(not(target_family = "wasm"))]
mod os {
    use std::io::IsTerminal as _;

    use super::{IoResult, SysPlatform, io_err};

    pub(crate) struct Os;

    impl SysPlatform for Os {
        fn pid() -> Option<i64> {
            Some(i64::from(std::process::id()))
        }

        fn current_exe() -> IoResult<String> {
            let exe = std::env::current_exe()
                .map_err(|e| io_err(format!("Failed to get current_exe: {e}")))?;
            exe.into_os_string()
                .into_string()
                .map_err(|_| io_err("Path is not valid UTF-8"))
        }

        fn platform() -> String {
            std::env::consts::OS.to_string()
        }

        fn host_info() -> crate::bindings::sys::HostInfo::Owned {
            crate::bindings::sys::HostInfo::Owned {
                platform: std::env::consts::OS.to_string(),
                architecture: std::env::consts::ARCH.to_string(),
                cpu_count: std::thread::available_parallelism()
                    .ok()
                    .and_then(|n| i64::try_from(n.get()).ok())
                    .unwrap_or(0),
                stderr_is_terminal: std::io::stderr().is_terminal(),
            }
        }
    }
}

/// Host queries on wasm. The embedder supplies the process id and whether
/// standard error is a terminal; there is no executable of the program's own.
#[cfg(target_family = "wasm")]
mod web {
    use baml_native_rt::host::{HostFact, host_fact};

    use super::{IoResult, SysPlatform, io_err};

    /// Value of `platform()` and `HostInfo.platform` on wasm.
    pub(crate) const PLATFORM: &str = "wasm";

    pub(crate) struct Web;

    impl SysPlatform for Web {
        fn pid() -> Option<i64> {
            host_fact(HostFact::Pid)?.parse().ok()
        }

        fn current_exe() -> IoResult<String> {
            Err(io_err(
                "Failed to get current_exe: not available in the WebAssembly runtime",
            ))
        }

        fn platform() -> String {
            PLATFORM.to_string()
        }

        fn host_info() -> crate::bindings::sys::HostInfo::Owned {
            crate::bindings::sys::HostInfo::Owned {
                platform: PLATFORM.to_string(),
                architecture: "wasm32".to_string(),
                cpu_count: 1,
                stderr_is_terminal: host_fact(HostFact::StderrIsTerminal).as_deref() == Some("1"),
            }
        }
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
mod tests {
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

    fn call_sys_pid(worker: &mut OSWorker) -> i64 {
        let ctx = ptr::from_mut(worker).cast::<BamlCtx>();
        let mut gc = unsafe { __glue::enter_gc(ctx) };
        Natives::pid(&mut gc).expect("a native process has an id")
    }

    #[test]
    fn sys_host_queries_succeed() {
        let mut worker = OSWorker::new(Runtime::new(0, StackMaps::empty(), ptr::null()));
        assert_eq!(call_sys_pid(&mut worker), i64::from(std::process::id()));
        assert_eq!(
            block_on_ready(Natives::home_dir()).unwrap(),
            std::env::var("HOME")
                .ok()
                .or_else(|| std::env::var("USERPROFILE").ok()),
        );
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
