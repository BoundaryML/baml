//! ID relocation for dynamically compiled packages loaded into a running program.

use baml_bcu::{GlobalId, TypeDefId};
use baml_mir_linker::PackageIdx;
/// Maps linker indices to runtime IDs. An index past the end of a table maps
/// to itself (so [`Default`] is the identity relocation used by static builds).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdRelocation {
    /// Runtime `TypeDefId` per linker `TypeDefId`.
    pub type_defs: Vec<u32>,
    /// Runtime global slot per linker `GlobalId`.
    pub globals: Vec<u32>,
    /// Runtime package ID per linker `PackageIdx`.
    pub packages: Vec<u32>,
    /// Offset added to the module's static type indices when compiled code
    /// passes one to `baml_rt_eval_type_template`.
    pub type_index_base: u32,
}

impl IdRelocation {
    /// The identity relocation.
    pub fn identity() -> Self {
        Self::default()
    }

    /// Whether this relocation is the identity.
    pub fn is_identity(&self) -> bool {
        let is_id = |v: &[u32]| v.iter().enumerate().all(|(i, &x)| i as u64 == u64::from(x));
        is_id(&self.type_defs)
            && is_id(&self.globals)
            && is_id(&self.packages)
            && self.type_index_base == 0
    }

    /// The runtime `TypeDefId` of `tid`.
    pub fn type_def(&self, tid: TypeDefId) -> TypeDefId {
        self.type_defs
            .get(tid.as_usize())
            .map_or(tid, |&raw| TypeDefId::new(raw))
    }

    /// The runtime global slot of `gid`.
    pub fn global_slot(&self, gid: GlobalId) -> usize {
        self.globals
            .get(gid.as_usize())
            .map_or(gid.as_usize(), |&raw| raw as usize)
    }

    /// The runtime package ID of `pkg`.
    pub fn package(&self, pkg: PackageIdx) -> u32 {
        self.packages
            .get(pkg.raw() as usize)
            .copied()
            .unwrap_or(pkg.raw())
    }
}
