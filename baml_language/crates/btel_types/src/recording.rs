pub use btel_core::recording::RecordingId;

pub fn new_recording_id() -> RecordingId {
    RecordingId::from_bytes(*uuid::Uuid::new_v4().as_bytes())
        .expect("a version 4 UUID has its version bits set, so it is never all zero")
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProcessInfo {
    pub process_id: [u8; 16],
    pub baml_version: String,
    /// `cli`, `lsp`, `pack`, `python`, ...
    pub host: String,
    pub command: Vec<String>,
    pub started_at_unix_ns: i64,
    pub os: String,
    pub arch: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum GitHash {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

impl GitHash {
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Sha1(bytes) => bytes,
            Self::Sha256(bytes) => bytes,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct GitInfo {
    /// URL of `origin` in `https` form with credentials removed; `None`
    /// when the repository has no `origin`.
    pub remote: Option<String>,
    pub hash: GitHash,
    pub dirty: bool,
    pub branch: Option<String>,
    /// Where the package sits relative to the repository root, `/`-separated.
    /// Empty when the package is the root.
    pub package_path: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum BuildOrigin {
    Pack,
    Generate,
    Run,
    Test,
    Dynamic,
}

impl BuildOrigin {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pack => "pack",
            Self::Generate => "generate",
            Self::Run => "run",
            Self::Test => "test",
            Self::Dynamic => "dynamic",
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct BuildRecord {
    pub build_id: [u8; 16],
    pub timestamp_unix_ns: i64,
    pub origin: BuildOrigin,
    pub git: Option<GitInfo>,
    pub source_hash: [u8; 32],
    pub compilation_unit_hash: [u8; 32],
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageRecord {
    pub compilation_unit_hash: [u8; 32],
    pub package_interface: [u8; 32],
    pub dependencies: Vec<[u8; 32]>,
    pub name: String,
    pub version: Option<String>,
    pub compiler_version: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProgramRecord {
    pub program_id: [u8; 16],
    pub static_packages: Vec<[u8; 32]>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BuildRegistration {
    pub build: BuildRecord,
    pub package: PackageRecord,
    pub program: Option<ProgramRecord>,
    pub source: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProcessStatus {
    Unknown,
    Success,
    Error,
    Panicked,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessExit {
    pub status: ProcessStatus,
    pub at_unix_ns: i64,
}

/// Written by the host when it finalizes its BAML lifetime, read when the
/// recording ends. Internal engine shutdown, such as replacement, leaves it empty.
#[derive(Debug, Default)]
pub struct ProcessExitSlot(std::sync::Mutex<Option<ProcessExit>>);

impl ProcessExitSlot {
    pub fn set(&self, exit: ProcessExit) {
        let mut held = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // SDK finalization must not erase an outcome the host already reported.
        if exit.status == ProcessStatus::Unknown
            && held.is_some_and(|exit| exit.status != ProcessStatus::Unknown)
        {
            return;
        }
        *held = Some(exit);
    }

    pub fn get(&self) -> Option<ProcessExit> {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_completion_preserves_a_known_host_outcome() {
        for status in [
            ProcessStatus::Success,
            ProcessStatus::Error,
            ProcessStatus::Panicked,
        ] {
            let slot = ProcessExitSlot::default();
            let known = ProcessExit {
                status,
                at_unix_ns: 1,
            };
            slot.set(known);
            slot.set(ProcessExit {
                status: ProcessStatus::Unknown,
                at_unix_ns: 2,
            });
            assert_eq!(slot.get(), Some(known));
        }
    }
}
