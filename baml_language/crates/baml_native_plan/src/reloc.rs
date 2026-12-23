//! ID relocation for dynamically compiled packages loaded into a running program.

use baml_bcu::{FuncId, GlobalId, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use bex2_abi::StaticLinkKeys;

use crate::{
    reach::ReachableSet,
    static_meta::{RuntimeTable, StaticMetadataPlan},
};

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

/// The function index of `fid` within its package.
fn local_func_index(program: &LinkedMirProgram, fid: FuncId) -> (PackageIdx, u32) {
    let (pkg, _) = program.func(fid);
    let start = program.package(*pkg).func_range.start;
    (*pkg, fid.raw() - start)
}

/// The identity keys of the metadata `plan` describes (see [`StaticLinkKeys`]).
/// `defines` lists the linker indices of the packages the module defines.
pub fn link_keys<F>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    plan: &StaticMetadataPlan<F>,
    reloc: &IdRelocation,
    defines: &[PackageIdx],
) -> StaticLinkKeys {
    let packages = (0..program.packages.len())
        .map(|i| {
            reloc.package(PackageIdx(
                u32::try_from(i).expect("package count fits u32"),
            ))
        })
        .collect();
    let mut functions = vec![None; plan.table_len(RuntimeTable::Funcs)];
    for (&fid, &idx) in &plan.raw_func_idx {
        let (pkg, local) = local_func_index(program, fid);
        functions[idx as usize] = Some((reloc.package(pkg), local));
    }
    // Count each package's impl rules directly so non-contiguous rule tables
    // still get unique, deterministic per-package ordinals.
    let mut pkg_rule_counts = vec![0u32; program.packages.len()];
    let rule_ordinals: Vec<u32> = program
        .impl_rules
        .iter()
        .map(|(owner, _)| {
            let slot = &mut pkg_rule_counts[owner.raw() as usize];
            let ord = *slot;
            *slot = ord
                .checked_add(1)
                .expect("package impl rule count fits u32");
            ord
        })
        .collect();
    let mut iface_tids: Vec<(u32, TypeDefId)> = plan
        .interface_idx
        .iter()
        .map(|(&tid, &idx)| (idx, tid))
        .collect();
    iface_tids.sort_unstable();
    let impl_rules = iface_tids
        .iter()
        .map(|(_, tid)| {
            reach
                .interface_rules
                .get(tid)
                .into_iter()
                .flatten()
                .map(|&rule_idx| {
                    let (owner, _) = &program.impl_rules[rule_idx];
                    (reloc.package(*owner), rule_ordinals[rule_idx])
                })
                .collect()
        })
        .collect();
    StaticLinkKeys {
        packages,
        defines: defines.iter().map(|&p| reloc.package(p)).collect(),
        functions,
        impl_rules,
        type_index_base: reloc.type_index_base,
    }
}
