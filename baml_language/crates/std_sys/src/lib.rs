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
    fn pid() -> i64;
    async fn current_dir() -> IoResult<String>;
    fn current_exe() -> IoResult<String>;
    fn home_dir() -> IoResult<Option<String>>;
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

impl crate::bindings::sys::Rust for Natives {
    fn argv<'s>(
        gc: &mut crate::bindings::__rt::Gc<'s>,
    ) -> Result<
        crate::bindings::__rt::Root<'s, crate::bindings::__rt::Array<crate::bindings::__rt::Str>>,
        crate::bindings::Panic<'s>,
    > {
        if let Err(message) = baml_native_rt::sysop::require(baml_native_rt::sysop::ARGS, "args") {
            #[cfg(not(test))]
            {
                let resource = gc.alloc_str("args");
                let msg = gc.alloc_str(&message);
                let err = crate::bindings::panics::HostUnavailable::alloc(gc, resource, msg);
                return Err(crate::bindings::Panic::HostUnavailable(err));
            }
            #[cfg(test)]
            {
                panic!("{message}");
            }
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

    async fn pid() -> i64 {
        Platform::pid()
    }

    async fn current_dir()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Platform::current_dir().await
    }

    async fn current_exe()
    -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Platform::current_exe()
    }

    async fn home_dir()
    -> Result<Option<String>, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Platform::home_dir()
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
    use std::{
        io::IsTerminal as _,
        path::{Path, PathBuf},
    };

    use super::{IoResult, SysPlatform, io_err};

    pub(crate) struct Os;

    fn path_to_string(path: impl AsRef<Path>) -> IoResult<String> {
        path.as_ref()
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| io_err("Path is not valid UTF-8"))
    }

    impl SysPlatform for Os {
        fn pid() -> i64 {
            i64::from(std::process::id())
        }

        #[allow(clippy::unused_async)]
        async fn current_dir() -> IoResult<String> {
            let dir = std::env::current_dir()
                .map_err(|e| io_err(format!("Failed to get current_dir: {e}")))?;
            path_to_string(dir)
        }

        fn current_exe() -> IoResult<String> {
            let exe = std::env::current_exe()
                .map_err(|e| io_err(format!("Failed to get current_exe: {e}")))?;
            path_to_string(exe)
        }

        fn home_dir() -> IoResult<Option<String>> {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(|p| path_to_string(PathBuf::from(p)))
                .transpose()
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
                stdin_is_terminal: std::io::stdin().is_terminal(),
                stdout_is_terminal: std::io::stdout().is_terminal(),
                stderr_is_terminal: std::io::stderr().is_terminal(),
            }
        }
    }
}

/// Host queries on wasm. There is no process: `pid` is 0, `current_dir` asks
/// the host filesystem provider (`fs_proto::CWD`), `home_dir` reads `HOME` /
/// `USERPROFILE` through `env_get`, and `current_exe` fails.
#[cfg(any(target_family = "wasm", test))]
mod web {
    use baml_native_rt::host::{self, Status, fs_proto};

    use super::{IoResult, SysPlatform, io_err};

    /// Value of `platform()` and `HostInfo.platform` on wasm.
    pub(crate) const PLATFORM: &str = "wasm";

    pub(crate) struct Web;

    impl SysPlatform for Web {
        fn pid() -> i64 {
            0
        }

        async fn current_dir() -> IoResult<String> {
            let Some(mut op) = host::fs_op(fs_proto::CWD, &[]) else {
                return Err(crate::bindings::OwnedThrow::Panic(
                    crate::bindings::OwnedPanic::HostUnavailable(
                        crate::bindings::panics::HostUnavailable::Owned {
                            resource: "filesystem".to_string(),
                            message:
                                "baml.sys.current_dir is not available without a host filesystem provider"
                                    .to_string(),
                        },
                    ),
                ));
            };
            let Some(msg) = op.next_message().await else {
                return Err(io_err("Failed to get current_dir: host closed operation"));
            };
            match msg.status {
                Status::End => {
                    String::from_utf8(msg.data).map_err(|_| io_err("Path is not valid UTF-8"))
                }
                Status::Error | Status::Timeout | Status::Data => {
                    let (_, detail) = fs_proto::decode_error(&msg.data);
                    Err(io_err(format!("Failed to get current_dir: {detail}")))
                }
            }
        }

        fn current_exe() -> IoResult<String> {
            Err(io_err(
                "Failed to get current_exe: not available in the WebAssembly runtime",
            ))
        }

        fn home_dir() -> IoResult<Option<String>> {
            let raw = match host::env_get("HOME").map_err(|e| io_err(e.to_string()))? {
                Some(bytes) => Some(bytes),
                None => host::env_get("USERPROFILE").map_err(|e| io_err(e.to_string()))?,
            };
            raw.map(|bytes| String::from_utf8(bytes).map_err(|_| io_err("Path is not valid UTF-8")))
                .transpose()
        }

        fn platform() -> String {
            PLATFORM.to_string()
        }

        fn host_info() -> crate::bindings::sys::HostInfo::Owned {
            crate::bindings::sys::HostInfo::Owned {
                platform: PLATFORM.to_string(),
                architecture: "wasm32".to_string(),
                cpu_count: 1,
                stdin_is_terminal: false,
                stdout_is_terminal: false,
                stderr_is_terminal: false,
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
    fn web_host_queries() {
        use crate::{SysPlatform as _, web::Web};

        assert_eq!(Web::pid(), 0);
        // Without a filesystem provider installed, `Web::current_dir` returns HostUnavailable.
        assert!(matches!(
            block_on_ready(Web::current_dir()),
            Err(crate::bindings::OwnedThrow::Panic(
                crate::bindings::OwnedPanic::HostUnavailable(_)
            ))
        ));
        assert!(Web::current_exe().is_err());
        assert_eq!(
            Web::home_dir().unwrap(),
            std::env::var("HOME")
                .ok()
                .or_else(|| std::env::var("USERPROFILE").ok()),
            "home_dir reads HOME/USERPROFILE through the host"
        );
        assert_eq!(Web::platform(), "wasm");
        let info = Web::host_info();
        assert_eq!(info.platform, "wasm");
        assert_eq!(info.architecture, "wasm32");
        assert_eq!(info.cpu_count, 1);
        assert!(!info.stderr_is_terminal);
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
