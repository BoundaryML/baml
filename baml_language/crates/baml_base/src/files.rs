#[cfg(feature = "salsa")]
use crate::{FileId, Name, SourcePath};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SourceRootKind {
    Stdlib,
    Dependency,
    Workspace,
    Dynamic,
}

#[cfg(feature = "salsa")]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Dependency {
    pub name: Name,
    pub root: SourceRoot,
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
pub struct ClaimedIdentity {
    pub registry: Option<String>,
    pub organization: Option<String>,
    pub name: Option<String>,
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
pub struct PackageClaim {
    pub identity: ClaimedIdentity,
    pub version: Option<String>,
}

#[cfg(feature = "salsa")]
#[salsa::input]
pub struct SourceRoot {
    #[returns(clone)]
    pub kind: SourceRootKind,

    #[returns(clone)]
    pub self_name: Option<Name>,

    #[returns(ref)]
    pub files: Vec<SourceFile>,

    #[default]
    #[returns(clone)]
    pub exclude_tests: bool,

    #[default]
    #[returns(clone)]
    pub test_driver: Option<SourceFile>,

    #[default]
    #[returns(clone)]
    pub claim: PackageClaim,

    #[returns(ref)]
    pub interface: Option<Vec<u8>>,

    #[returns(ref)]
    pub dependencies: Vec<Dependency>,
}

#[cfg(feature = "salsa")]
impl std::fmt::Debug for SourceRoot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("SourceRoot")
            .field(&salsa::plumbing::AsId::as_id(self))
            .finish()
    }
}

#[cfg(feature = "salsa")]
impl PartialOrd for SourceRoot {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[cfg(feature = "salsa")]
impl Ord for SourceRoot {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        salsa::plumbing::AsId::as_id(self).cmp(&salsa::plumbing::AsId::as_id(other))
    }
}

#[cfg(feature = "salsa")]
#[salsa::input(debug)]
pub struct SourceRootTable {
    #[returns(ref)]
    pub roots: Vec<SourceRoot>,
}

#[cfg(feature = "salsa")]
#[salsa::input(debug)]
pub struct SourceFile {
    #[returns(ref)]
    pub text: String,

    #[returns(ref)]
    pub path: SourcePath,

    #[returns(clone)]
    pub file_id: FileId,

    #[returns(clone)]
    pub source_root: SourceRoot,
}
