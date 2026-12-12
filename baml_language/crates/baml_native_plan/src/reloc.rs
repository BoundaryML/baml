//! Id relocation for modules loaded into a running program.
//!
//! A program compiled ahead of time numbers its type definitions, globals,
//! and packages with the linker's indices, and those are also the runtime's
//! ids: the type tag of class `tid` is `CLASS_BASE + tid`, global `gid` lives
//! in slot `gid`, and package `p` has runtime id `p`. A package compiled at
//! run time is linked against the packages it uses, which gives every
//! declaration new linker indices. [`IdRelocation`] maps those back to the
//! runtime's ids, so that the module refers to existing declarations by their
//! existing ids and to its own by the ranges the runtime reserved for it.
//!
//! The default relocation is the identity, which is what a static program
//! uses.

use baml_bcu::{FuncId, GlobalId, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use bex2_abi::StaticLinkKeys;

use crate::{reach::ReachableSet, static_meta::StaticMetadataPlan};

/// Maps linker indices to runtime ids. An index past the end of a table maps
/// to itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IdRelocation {
    /// Runtime `TypeDefId` per linker `TypeDefId`.
    pub type_defs: Vec<u32>,
    /// Runtime global slot per linker `GlobalId`.
    pub globals: Vec<u32>,
    /// Runtime package id per linker `PackageIdx`.
    pub packages: Vec<u32>,
    /// Offset added to the module's static type indices when compiled code
    /// passes one to the runtime (`baml_rt_eval_type_template`).
    pub type_index_base: u32,
}

impl IdRelocation {
    /// The identity relocation.
    pub fn identity() -> Self {
        Self::default()
    }

    /// Whether this is the identity.
    pub fn is_identity(&self) -> bool {
        let id = |v: &[u32]| v.iter().enumerate().all(|(i, &x)| i as u64 == u64::from(x));
        id(&self.type_defs) && id(&self.globals) && id(&self.packages) && self.type_index_base == 0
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

    /// The runtime package id of `pkg`.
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

/// The identity keys of the metadata `plan` describes (see
/// [`StaticLinkKeys`]). `defines` lists the linker indices of the packages
/// the module defines.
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
    let mut functions = vec![None; plan.func_count];
    for (&fid, &idx) in &plan.raw_func_idx {
        let (pkg, local) = local_func_index(program, fid);
        functions[idx as usize] = Some((reloc.package(pkg), local));
    }
    // The first global rule index of each package.
    let mut rule_base = vec![None; program.packages.len()];
    for (i, (pkg, _)) in program.impl_rules.iter().enumerate() {
        rule_base[pkg.raw() as usize].get_or_insert(i);
    }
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
                .map(Vec::as_slice)
                .unwrap_or(&[])
                .iter()
                .map(|&rule_idx| {
                    let (owner, _) = &program.impl_rules[rule_idx];
                    let base = rule_base[owner.raw() as usize].unwrap_or(rule_idx);
                    (
                        reloc.package(*owner),
                        u32::try_from(rule_idx - base).expect("rule index fits u32"),
                    )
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
