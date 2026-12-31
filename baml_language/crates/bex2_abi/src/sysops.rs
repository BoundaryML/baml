use std::sync::{
    RwLock,
    atomic::{AtomicU64, Ordering},
};

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SysopKind {
    Clock = 0,
    Random = 1,
    Output = 2,
    Env = 3,
    Args = 4,
    Filesystem = 5,
    Http = 6,
    WebSocket = 7,
    Net = 8,
    Process = 9,
    RuntimeCompile = 10,
}

impl SysopKind {
    pub const COUNT: usize = 11;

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

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SysopPolicy {
    Native = 0,
    HostDelegated = 1,
    Denied = 2,
}

impl SysopPolicy {
    #[must_use]
    pub const fn is_allowed(self) -> bool {
        !matches!(self, Self::Denied)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SysopProfile {
    NativeFull,
    WasmSandboxed,
    PureCompute,
}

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

    #[must_use]
    pub const fn get(&self, kind: SysopKind) -> SysopPolicy {
        self.entries[kind as usize]
    }

    pub const fn set(&mut self, kind: SysopKind, policy: SysopPolicy) {
        self.entries[kind as usize] = policy;
    }

    #[must_use]
    pub const fn with(mut self, kind: SysopKind, policy: SysopPolicy) -> Self {
        self.entries[kind as usize] = policy;
        self
    }

    #[must_use]
    pub const fn is_allowed(&self, kind: SysopKind) -> bool {
        self.entries[kind as usize].is_allowed()
    }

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

    pub fn iter(&self) -> impl Iterator<Item = (SysopKind, SysopPolicy)> + '_ {
        SysopKind::ALL
            .into_iter()
            .map(|k| (k, self.entries[k as usize]))
    }
}

const UNSET_MASK: u64 = u64::MAX;

static ACTIVE_SYSOP_POLICY: RwLock<Option<SysopPolicyTable>> = RwLock::new(None);
static ACTIVE_SYSOP_POLICY_MASK: AtomicU64 = AtomicU64::new(UNSET_MASK);

pub fn set_active_sysop_policy(table: SysopPolicyTable) {
    *ACTIVE_SYSOP_POLICY
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(table);
    ACTIVE_SYSOP_POLICY_MASK.store(table.policy_mask(), Ordering::Release);
}

#[must_use]
pub fn active_sysop_policy() -> SysopPolicyTable {
    ACTIVE_SYSOP_POLICY
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .unwrap_or_default()
}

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

#[must_use]
#[inline]
pub fn is_sysop_allowed_raw(kind: u8) -> bool {
    active_sysop_policy_raw(kind) != SysopPolicy::Denied as u8
}
