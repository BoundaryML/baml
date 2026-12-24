//! Unified host system-operation (`sysops`) capability model shared across both
//! native (`bex2_embed` / `bex2_boundary`) and WebAssembly (`bex2_runtime::embed` /
//! `bex2_wasm`) embeddings.
//!
//! Every embedding describes which host capabilities a BAML program may invoke
//! and how each capability is fulfilled (directly via OS APIs, delegated to the
//! host runtime/JS/SDK, or denied).

use std::sync::{
    RwLock,
    atomic::{AtomicU64, Ordering},
};

/// Categories of host system operations a BAML program can request.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SysopKind {
    /// Monotonic and wall-clock time (`baml.time`, scheduler timers).
    Clock = 0,
    /// Randomness and entropy (`baml.random`).
    Random = 1,
    /// Program stdout / stderr output (`print`, `eprintln`, diagnostics).
    Output = 2,
    /// Environment variable access (`baml.env`).
    Env = 3,
    /// Program command-line arguments (`baml.sys.argv`).
    Args = 4,
    /// Filesystem read/write/stat/glob operations (`baml.fs`, `baml.glob`).
    Filesystem = 5,
    /// Outbound HTTP client requests (`baml.http`).
    Http = 6,
    /// Outbound WebSocket connections (`baml.ws`).
    WebSocket = 7,
    /// Raw TCP/UDP networking (`baml.net`).
    Net = 8,
    /// Subprocess spawning (`baml.process`).
    Process = 9,
    /// Runtime compilation (`reflect.Package.compile`).
    RuntimeCompile = 10,
}

impl SysopKind {
    /// Total number of [`SysopKind`] variants.
    pub const COUNT: usize = 11;

    /// All [`SysopKind`] variants in discriminant order.
    pub const ALL: [Self; Self::COUNT] = [
        Self::Clock,
        Self::Random,
        Self::Output,
        Self::Env,
        Self::Args,
        Self::Filesystem,
        Self::Http,
        Self::WebSocket,
        Self::Net,
        Self::Process,
        Self::RuntimeCompile,
    ];

    /// Stable machine-readable name (shared across native & Wasm diagnostics/JSON).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clock => "clock",
            Self::Random => "random",
            Self::Output => "output",
            Self::Env => "env",
            Self::Args => "args",
            Self::Filesystem => "filesystem",
            Self::Http => "http",
            Self::WebSocket => "websocket",
            Self::Net => "net",
            Self::Process => "process",
            Self::RuntimeCompile => "runtime_compile",
        }
    }
}

/// How a single [`SysopKind`] is fulfilled in an embedding.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SysopPolicy {
    /// Fulfilled directly by the runtime / OS (default for native libraries and CLIs).
    Native = 0,
    /// Delegated to the host embedder (e.g. Wasm `baml_host` imports or SDK hooks).
    HostDelegated = 1,
    /// Disabled by policy; invoking the capability raises a host-unavailable error.
    Denied = 2,
}

impl SysopPolicy {
    /// Returns `true` if the capability is permitted (`Native` or `HostDelegated`).
    #[must_use]
    pub const fn is_allowed(self) -> bool {
        !matches!(self, Self::Denied)
    }
}

/// Built-in capability profiles for standard BAML embedding environments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SysopProfile {
    /// Full native process/library capabilities (OS-backed).
    NativeFull,
    /// Standard sandboxed Wasm host (clock/random/output/env/args/http/ws/compile
    /// delegated to host; raw sockets and subprocesses denied).
    WasmSandboxed,
    /// Pure-compute sandbox (only clock, random, and output permitted).
    PureCompute,
}

/// Per-capability policy table shared by native and Wasm embeddings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SysopPolicyTable {
    entries: [SysopPolicy; SysopKind::COUNT],
}

impl Default for SysopPolicyTable {
    fn default() -> Self {
        #[cfg(target_family = "wasm")]
        {
            Self::from_profile(SysopProfile::WasmSandboxed)
        }
        #[cfg(not(target_family = "wasm"))]
        {
            Self::from_profile(SysopProfile::NativeFull)
        }
    }
}

impl SysopPolicyTable {
    /// Constructs a policy table from a standard [`SysopProfile`].
    #[must_use]
    pub const fn from_profile(profile: SysopProfile) -> Self {
        let mut entries = [SysopPolicy::Denied; SysopKind::COUNT];
        match profile {
            SysopProfile::NativeFull => {
                let mut i = 0;
                while i < SysopKind::COUNT {
                    entries[i] = SysopPolicy::Native;
                    i += 1;
                }
            }
            SysopProfile::WasmSandboxed => {
                entries[SysopKind::Clock as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Random as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Output as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Env as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Args as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Filesystem as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Http as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::WebSocket as usize] = SysopPolicy::HostDelegated;
                entries[SysopKind::Net as usize] = SysopPolicy::Denied;
                entries[SysopKind::Process as usize] = SysopPolicy::Denied;
                entries[SysopKind::RuntimeCompile as usize] = SysopPolicy::HostDelegated;
            }
            SysopProfile::PureCompute => {
                entries[SysopKind::Clock as usize] = SysopPolicy::Native;
                entries[SysopKind::Random as usize] = SysopPolicy::Native;
                entries[SysopKind::Output as usize] = SysopPolicy::Native;
            }
        }
        Self { entries }
    }

    /// Returns the policy for `kind`.
    #[must_use]
    pub const fn get(&self, kind: SysopKind) -> SysopPolicy {
        self.entries[kind as usize]
    }

    /// Sets the policy for `kind`.
    pub const fn set(&mut self, kind: SysopKind, policy: SysopPolicy) {
        self.entries[kind as usize] = policy;
    }

    /// Builder-style override for `kind`.
    #[must_use]
    pub const fn with(mut self, kind: SysopKind, policy: SysopPolicy) -> Self {
        self.entries[kind as usize] = policy;
        self
    }

    /// Returns `true` if `kind` is allowed (`Native` or `HostDelegated`).
    #[must_use]
    pub const fn is_allowed(&self, kind: SysopKind) -> bool {
        self.entries[kind as usize].is_allowed()
    }

    /// Encodes the allowed capabilities as a compact bitmask (bit `i` = `SysopKind(i)` allowed).
    #[must_use]
    pub const fn allowed_mask(&self) -> u64 {
        let mut mask = 0u64;
        let mut i = 0;
        while i < SysopKind::COUNT {
            if self.entries[i].is_allowed() {
                mask |= 1u64 << i;
            }
            i += 1;
        }
        mask
    }

    /// Encodes every capability's 2-bit [`SysopPolicy`] into a compact `u64`
    /// (`0 = Native`, `1 = HostDelegated`, `2 = Denied` at bit offset `2 * kind`).
    #[must_use]
    pub const fn policy_mask(&self) -> u64 {
        let mut mask = 0u64;
        let mut i = 0;
        while i < SysopKind::COUNT {
            mask |= (self.entries[i] as u64) << (i * 2);
            i += 1;
        }
        mask
    }

    /// Decodes a 2-bit-per-capability policy mask produced by [`Self::policy_mask`].
    #[must_use]
    pub const fn from_policy_mask(mask: u64) -> Self {
        let mut entries = [SysopPolicy::Denied; SysopKind::COUNT];
        let mut i = 0;
        while i < SysopKind::COUNT {
            entries[i] = match (mask >> (i * 2)) & 0b11 {
                0 => SysopPolicy::Native,
                1 => SysopPolicy::HostDelegated,
                _ => SysopPolicy::Denied,
            };
            i += 1;
        }
        Self { entries }
    }

    /// Iterates over every `(SysopKind, SysopPolicy)` pair.
    pub fn iter(&self) -> impl Iterator<Item = (SysopKind, SysopPolicy)> + '_ {
        SysopKind::ALL
            .into_iter()
            .map(|k| (k, self.entries[k as usize]))
    }
}

/// Sentinel indicating no explicit policy has been installed yet (fall back to
/// `SysopPolicyTable::default().policy_mask()`).
const UNSET_MASK: u64 = u64::MAX;

static ACTIVE_SYSOP_POLICY: RwLock<Option<SysopPolicyTable>> = RwLock::new(None);
static ACTIVE_SYSOP_POLICY_MASK: AtomicU64 = AtomicU64::new(UNSET_MASK);

/// Installs the active [`SysopPolicyTable`] for this process/embedding.
pub fn set_active_sysop_policy(table: SysopPolicyTable) {
    *ACTIVE_SYSOP_POLICY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(table);
    ACTIVE_SYSOP_POLICY_MASK.store(table.policy_mask(), Ordering::Release);
}

/// Returns the active [`SysopPolicyTable`] (or [`SysopPolicyTable::default`] if unset).
#[must_use]
pub fn active_sysop_policy() -> SysopPolicyTable {
    ACTIVE_SYSOP_POLICY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .unwrap_or_default()
}

/// Lock-free hot-path query returning the raw [`SysopPolicy`] discriminant
/// (`0 = Native`, `1 = HostDelegated`, `2 = Denied`) for `kind` (`SysopKind as u8`).
#[must_use]
#[inline]
pub fn active_sysop_policy_raw(kind: u8) -> u8 {
    if usize::from(kind) >= SysopKind::COUNT {
        return SysopPolicy::Denied as u8;
    }
    let mask = ACTIVE_SYSOP_POLICY_MASK.load(Ordering::Acquire);
    let effective = if mask == UNSET_MASK {
        SysopPolicyTable::default().policy_mask()
    } else {
        mask
    };
    let raw = ((effective >> (usize::from(kind) * 2)) & 0b11) as u8;
    if raw <= SysopPolicy::Denied as u8 {
        raw
    } else {
        SysopPolicy::Denied as u8
    }
}

/// Lock-free hot-path check for whether raw discriminant `kind` (`SysopKind as u8`)
/// is permitted by the currently active [`SysopPolicyTable`].
#[must_use]
#[inline]
pub fn is_sysop_allowed_raw(kind: u8) -> bool {
    active_sysop_policy_raw(kind) != SysopPolicy::Denied as u8
}
