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
    use bex2_heap::reset_monotonic_clock;
    use bex2_runtime::output::set_output_writer;

    #[derive(Clone, Default)]
    pub struct HostSysops {
        policy: SysopPolicyTable,
        host: Option<Arc<dyn SysopHost>>,
        env_overrides: Option<Arc<HashMap<String, Vec<u8>>>>,
    }

    impl HostSysops {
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
                host: if has_dynamic_delegation { host } else { None },
                env_overrides,
            })
        }

        pub fn apply(&self) {
            set_active_sysop_policy(self.policy);
            reset_monotonic_clock();
            set_output_writer(None);
            replace_sysop_host(self.host.clone());
            set_sysop_env_overrides(self.env_overrides.clone());
        }
    }
}

pub mod roots {
    pub use crate::call::{RootVisitorFn, RootsRegistration};
}
