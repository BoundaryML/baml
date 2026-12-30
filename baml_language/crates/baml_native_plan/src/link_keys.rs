//! The identity keys that a program which can compile packages at run time
//! carries for its static metadata.

use baml_bcu::{FuncId, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use bex2_abi::StaticLinkKeys;

use crate::{
    reach::ReachableSet,
    static_meta::{RuntimeTable, StaticMetadataPlan},
};

/// The function index of `fid` within its package.
fn local_func_index(program: &LinkedMirProgram, fid: FuncId) -> (PackageIdx, u32) {
    let (pkg, _) = program.func(fid);
    let start = program.package(*pkg).func_range.start;
    (*pkg, fid.raw() - start)
}

/// The identity keys of the metadata `plan` describes (see [`StaticLinkKeys`]).
/// The module defines every package of `program`.
pub fn link_keys<F>(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    plan: &StaticMetadataPlan<F>,
) -> StaticLinkKeys {
    let packages: Vec<u32> = program.packages.iter().map(|p| p.idx.raw()).collect();
    let mut functions = vec![None; plan.table_len(RuntimeTable::Funcs)];
    for (&fid, &idx) in &plan.raw_func_idx {
        let (pkg, local) = local_func_index(program, fid);
        functions[idx as usize] = Some((pkg.raw(), local));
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
                    (owner.raw(), rule_ordinals[rule_idx])
                })
                .collect()
        })
        .collect();
    StaticLinkKeys {
        defines: packages.clone(),
        packages,
        functions,
        impl_rules,
        type_index_base: 0,
    }
}
