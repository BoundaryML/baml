//! Embedder contract crate (`bex2_embed`) between the `bex2_*` AOT runtime
//! and host bridges (`bex2_boundary`, SDK shared libraries, and embedders).
//!
//! `bex2_embed` enforces the zero-Rust-frame rule:
//! - Concurrent calls enter through [`call::Engine::spawn_root_call`] with
//!   [`call::RootCall::prepare`] and [`call::RootCall::complete`] running on
//!   the worker's scheduler stack (no Rust frame on `BexTaskStack`, only host
//!   bytes cross threads).
//! - Non-waiting calls run directly on a pooled [`inline::Guest`] mutator on
//!   the calling host thread; any accidental park raises a catchable BAML panic
//!   instead of aborting the host process.
//! - Host callbacks enter through two-phase [`hostfn::alloc_async_closure`]
//!   closures whose naked trampoline restores `rust_depth == 0` and awaits a
//!   [`hostfn::Op`] on the scheduler stack.
//! - Host capabilities (`sysops`) and `ExportTable` v3 introspection (`describe`)
//!   re-export the exact same types used by Wasm (`bex2_runtime::embed` /
//!   `bex2_wasm`).

#![allow(unsafe_code, clippy::missing_safety_doc)]

pub mod call;
pub mod heap;
pub mod hostfn;
pub mod inline;
mod stack_switch;
pub mod task;

pub mod version {
    pub const CONTRACT_VERSION: (u16, u16) = (1, 0);

    #[must_use]
    pub const fn runtime_contract_version() -> (u16, u16) {
        CONTRACT_VERSION
    }
}

pub mod exports {
    pub use bex2_abi::{
        EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam, ExportedType,
    };
}

pub mod describe {
    pub use bex2_abi::{
        DescribeError, FuncDescriptor, ParamDescriptor, ProgramExportInfo, TypeDescriptor,
        describe_export_table,
    };
}

pub mod sysops {
    use std::{collections::HashMap, sync::Arc};

    pub use baml_native_rt::host::{
        FsHandle, Host as SysopHost, OpId, OsHost, Status as SysopStatus,
        complete as complete_sysop, replace_host as replace_sysop_host,
        set_env_overrides as set_sysop_env_overrides, set_host as set_sysop_host,
    };
    pub use bex2_abi::{
        SysopKind, SysopPolicy, SysopPolicyTable, SysopProfile, active_sysop_policy,
        active_sysop_policy_raw, is_sysop_allowed_raw, set_active_sysop_policy,
    };
    pub use bex2_heap::{MonotonicClockFn, reset_monotonic_clock, set_monotonic_clock};
    pub use bex2_runtime::output::{OutputStream, OutputWriterFn, set_output_writer};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CapabilityMode {
        Native,
        Denied,
    }

    #[derive(Clone)]
    pub enum EnvMode {
        Native,
        StaticMap(Arc<HashMap<String, Vec<u8>>>),
        Delegated(Arc<dyn SysopHost>),
        Denied,
    }

    #[derive(Clone)]
    pub enum DelegatedMode {
        Native,
        Delegated(Arc<dyn SysopHost>),
        Denied,
    }

    #[derive(Clone, Copy)]
    pub enum OutputMode {
        Native,
        Writer(OutputWriterFn),
        Denied,
    }

    #[derive(Clone, Copy)]
    pub enum ClockMode {
        Native,
        Custom(MonotonicClockFn),
        Denied,
    }

    #[derive(Clone, Default)]
    pub struct HostSysops {
        policy: SysopPolicyTable,
        clock: Option<MonotonicClockFn>,
        output: Option<OutputWriterFn>,
        default_host: Option<Arc<dyn SysopHost>>,
        env_host: Option<Arc<dyn SysopHost>>,
        http_host: Option<Arc<dyn SysopHost>>,
        fs_host: Option<Arc<dyn SysopHost>>,
        ws_host: Option<Arc<dyn SysopHost>>,
        env_overrides: Option<Arc<HashMap<String, Vec<u8>>>>,
    }

    struct ScopedSysopHost {
        default: Option<Arc<dyn SysopHost>>,
        env: Option<Arc<dyn SysopHost>>,
        http: Option<Arc<dyn SysopHost>>,
        fs: Option<Arc<dyn SysopHost>>,
        ws: Option<Arc<dyn SysopHost>>,
    }

    impl ScopedSysopHost {
        fn env_target(&self) -> &dyn SysopHost {
            self.env
                .as_deref()
                .or(self.default.as_deref())
                .unwrap_or(&OsHost)
        }

        fn http_target(&self) -> &dyn SysopHost {
            self.http
                .as_deref()
                .or(self.default.as_deref())
                .unwrap_or(&OsHost)
        }

        fn fs_target(&self) -> &dyn SysopHost {
            self.fs
                .as_deref()
                .or(self.default.as_deref())
                .unwrap_or(&OsHost)
        }

        fn ws_target(&self) -> &dyn SysopHost {
            self.ws
                .as_deref()
                .or(self.default.as_deref())
                .unwrap_or(&OsHost)
        }

        fn base_target(&self) -> &dyn SysopHost {
            self.default.as_deref().unwrap_or(&OsHost)
        }
    }

    impl SysopHost for ScopedSysopHost {
        fn now_ns(&self) -> i64 {
            self.base_target().now_ns()
        }

        fn wall_time_ns(&self) -> i64 {
            self.base_target().wall_time_ns()
        }

        fn random_fill(&self, buf: &mut [u8]) {
            self.base_target().random_fill(buf);
        }

        fn write(&self, fd: u32, bytes: &[u8]) {
            self.base_target().write(fd, bytes);
        }

        fn env_get(&self, key: &str) -> Option<Vec<u8>> {
            self.env_target().env_get(key)
        }

        fn env_start(&self, op: OpId, key: &str) -> bool {
            self.env_target().env_start(op, key)
        }

        fn env_cancel(&self, op: OpId) {
            self.env_target().env_cancel(op);
        }

        fn http_start(&self, op: OpId, request: &[u8]) {
            self.http_target().http_start(op, request);
        }

        fn http_pull(&self, op: OpId, credits: u32) {
            self.http_target().http_pull(op, credits);
        }

        fn http_abort(&self, op: OpId) {
            self.http_target().http_abort(op);
        }

        fn timer_start(&self, op: OpId, delay: std::time::Duration) {
            self.base_target().timer_start(op, delay);
        }

        fn timer_cancel(&self, op: OpId) {
            self.base_target().timer_cancel(op);
        }

        fn ws_open(&self, op: OpId, request: &[u8]) -> bool {
            self.ws_target().ws_open(op, request)
        }

        fn ws_cancel(&self, op: OpId) {
            self.ws_target().ws_cancel(op);
        }

        fn ws_recv(&self, op: OpId, socket: u32) {
            self.ws_target().ws_recv(op, socket);
        }

        fn ws_send(&self, socket: u32, binary: bool, data: &[u8]) -> bool {
            self.ws_target().ws_send(socket, binary, data)
        }

        fn ws_close(&self, socket: u32, code: u16, reason: &str) -> bool {
            self.ws_target().ws_close(socket, code, reason)
        }

        fn ws_release(&self, socket: u32) {
            self.ws_target().ws_release(socket);
        }

        fn fs_op(&self, op: OpId, kind: u32, request: &[u8]) -> bool {
            self.fs_target().fs_op(op, kind, request)
        }

        fn fs_cancel(&self, op: OpId) {
            self.fs_target().fs_cancel(op);
        }

        fn fs_close_handle(&self, handle: FsHandle) {
            self.fs_target().fs_close_handle(handle);
        }
    }

    impl HostSysops {
        #[must_use]
        pub fn from_profile(profile: SysopProfile) -> Self {
            Self {
                policy: SysopPolicyTable::from_profile(profile),
                clock: None,
                output: None,
                default_host: None,
                env_host: None,
                http_host: None,
                fs_host: None,
                ws_host: None,
                env_overrides: None,
            }
        }

        pub fn try_from_wire(
            mut policy: SysopPolicyTable,
            host: Option<Arc<dyn SysopHost>>,
            env_overrides: Option<Arc<HashMap<String, Vec<u8>>>>,
        ) -> Result<Self, String> {
            if policy.get(SysopKind::Output) == SysopPolicy::HostDelegated {
                return Err(
                    "HostDelegated policy is not supported for Output; use Native or Denied"
                        .to_string(),
                );
            }
            if env_overrides.is_some() && policy.get(SysopKind::Env) == SysopPolicy::Native {
                policy = policy.with(SysopKind::Env, SysopPolicy::HostDelegated);
            }
            if policy.get(SysopKind::Env) == SysopPolicy::HostDelegated
                && env_overrides.is_none()
                && host.is_none()
            {
                return Err(
                    "HostDelegated policy for Env requires either env_overrides or a SysopHost provider"
                        .to_string(),
                );
            }
            for kind in SysopKind::ALL {
                if kind != SysopKind::Env
                    && policy.get(kind) == SysopPolicy::HostDelegated
                    && host.is_none()
                {
                    return Err(format!(
                        "HostDelegated policy for `{}` requires a SysopHost provider",
                        kind.as_str()
                    ));
                }
            }
            let has_dynamic_delegation = SysopKind::ALL.into_iter().any(|k| {
                policy.get(k) == SysopPolicy::HostDelegated
                    && !(k == SysopKind::Env && env_overrides.is_some())
            });
            Ok(Self {
                policy,
                clock: None,
                output: None,
                default_host: if has_dynamic_delegation { host } else { None },
                env_host: None,
                http_host: None,
                fs_host: None,
                ws_host: None,
                env_overrides,
            })
        }

        #[must_use]
        pub const fn policy(&self) -> SysopPolicyTable {
            self.policy
        }

        #[must_use]
        pub fn with_env(mut self, mode: EnvMode) -> Self {
            match mode {
                EnvMode::Native => {
                    self.policy = self.policy.with(SysopKind::Env, SysopPolicy::Native);
                    self.env_overrides = None;
                    self.env_host = None;
                }
                EnvMode::StaticMap(map) => {
                    self.policy = self.policy.with(SysopKind::Env, SysopPolicy::HostDelegated);
                    self.env_overrides = Some(map);
                    self.env_host = None;
                }
                EnvMode::Delegated(provider) => {
                    self.policy = self.policy.with(SysopKind::Env, SysopPolicy::HostDelegated);
                    self.env_overrides = None;
                    self.env_host = Some(provider);
                }
                EnvMode::Denied => {
                    self.policy = self.policy.with(SysopKind::Env, SysopPolicy::Denied);
                    self.env_overrides = None;
                    self.env_host = None;
                }
            }
            self
        }

        #[must_use]
        pub fn with_http(self, mode: DelegatedMode) -> Self {
            self.with_delegated_inner(SysopKind::Http, mode)
        }

        #[must_use]
        pub fn with_filesystem(self, mode: DelegatedMode) -> Self {
            self.with_delegated_inner(SysopKind::Filesystem, mode)
        }

        #[must_use]
        pub fn with_websocket(self, mode: DelegatedMode) -> Self {
            self.with_delegated_inner(SysopKind::WebSocket, mode)
        }

        fn with_delegated_inner(mut self, kind: SysopKind, mode: DelegatedMode) -> Self {
            let slot = match kind {
                SysopKind::Http => &mut self.http_host,
                SysopKind::Filesystem => &mut self.fs_host,
                SysopKind::WebSocket => &mut self.ws_host,
                _ => unreachable!("with_delegated_inner only handles Http, Filesystem, WebSocket"),
            };
            match mode {
                DelegatedMode::Native => {
                    self.policy = self.policy.with(kind, SysopPolicy::Native);
                    *slot = None;
                }
                DelegatedMode::Delegated(provider) => {
                    self.policy = self.policy.with(kind, SysopPolicy::HostDelegated);
                    *slot = Some(provider);
                }
                DelegatedMode::Denied => {
                    self.policy = self.policy.with(kind, SysopPolicy::Denied);
                    *slot = None;
                }
            }
            self
        }

        #[must_use]
        pub fn with_output(mut self, mode: OutputMode) -> Self {
            match mode {
                OutputMode::Native => {
                    self.policy = self.policy.with(SysopKind::Output, SysopPolicy::Native);
                    self.output = None;
                }
                OutputMode::Writer(writer) => {
                    self.policy = self.policy.with(SysopKind::Output, SysopPolicy::Native);
                    self.output = Some(writer);
                }
                OutputMode::Denied => {
                    self.policy = self.policy.with(SysopKind::Output, SysopPolicy::Denied);
                    self.output = None;
                }
            }
            self
        }

        #[must_use]
        pub fn with_clock(mut self, mode: ClockMode) -> Self {
            match mode {
                ClockMode::Native => {
                    self.policy = self.policy.with(SysopKind::Clock, SysopPolicy::Native);
                    self.clock = None;
                }
                ClockMode::Custom(clock) => {
                    self.policy = self.policy.with(SysopKind::Clock, SysopPolicy::Native);
                    self.clock = Some(clock);
                }
                ClockMode::Denied => {
                    self.policy = self.policy.with(SysopKind::Clock, SysopPolicy::Denied);
                    self.clock = None;
                }
            }
            self
        }

        #[must_use]
        pub fn with_capability(mut self, kind: SysopKind, mode: CapabilityMode) -> Self {
            let pol = match mode {
                CapabilityMode::Native => SysopPolicy::Native,
                CapabilityMode::Denied => SysopPolicy::Denied,
            };
            self.policy = self.policy.with(kind, pol);
            self
        }

        fn resolved_host(&self) -> Option<Arc<dyn SysopHost>> {
            if self.env_host.is_none()
                && self.http_host.is_none()
                && self.fs_host.is_none()
                && self.ws_host.is_none()
            {
                return self.default_host.clone();
            }
            Some(Arc::new(ScopedSysopHost {
                default: self.default_host.clone(),
                env: self.env_host.clone(),
                http: self.http_host.clone(),
                fs: self.fs_host.clone(),
                ws: self.ws_host.clone(),
            }))
        }

        pub fn apply(&self) {
            set_active_sysop_policy(self.policy);
            match self.clock {
                Some(clock) => set_monotonic_clock(clock),
                None => reset_monotonic_clock(),
            }
            set_output_writer(self.output);
            replace_sysop_host(self.resolved_host());
            set_sysop_env_overrides(self.env_overrides.clone());
        }
    }
}

pub mod roots {
    pub use crate::call::{RootVisitorFn, RootsRegistration};
}
