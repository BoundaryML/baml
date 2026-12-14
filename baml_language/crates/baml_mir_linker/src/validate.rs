//! Structural validation of a global-ID-addressed [`LinkedMirProgram`].

use baml_bcu::{Bounds, FuncId, FuncKey, IdSpace, validate_local_tables};
use rustc_hash::FxHashSet;

use crate::types::{LinkedMirProgram, MirLinkError, PackageIdx, PackageKind};

/// Verify every global table range, package invariant, span, CFG edge, local
/// bound, inline scope acyclicity, and global ID reference in `program`.
pub(crate) fn validate_program(program: &LinkedMirProgram) -> Result<(), MirLinkError> {
    let validator = Validator { program };
    validator.validate()
}

fn fail(msg: impl Into<String>) -> MirLinkError {
    MirLinkError::ValidationFailed(msg.into())
}

struct Validator<'a> {
    program: &'a LinkedMirProgram,
}

impl Validator<'_> {
    fn validate(&self) -> Result<(), MirLinkError> {
        let p = self.program;
        if p.root_package.as_usize() >= p.packages.len() {
            return Err(fail(format!(
                "root_package {} out of bounds for {} packages",
                p.root_package.raw(),
                p.packages.len()
            )));
        }

        // 1. Validate package table, ranges, edges, and init hooks.
        let mut seen_languages = FxHashSet::default();
        let mut file_cursor = 0u32;
        let mut type_cursor = 0u32;
        let mut global_cursor = 0u32;
        let mut func_cursor = 0u32;
        let mut expected_inits = FxHashSet::default();

        for (i, pkg) in p.packages.iter().enumerate() {
            let expected_idx = PackageIdx::of(i);
            if pkg.idx != expected_idx {
                return Err(fail(format!(
                    "package at index {i} has mismatched idx {}",
                    pkg.idx.raw()
                )));
            }
            if let PackageKind::Language(lang) = pkg.kind
                && !seen_languages.insert(lang)
            {
                return Err(fail(format!("duplicate language package `{lang:?}`")));
            }
            let mut seen_edges = FxHashSet::default();
            for edge in &pkg.edges {
                if !seen_edges.insert(&edge.name) {
                    return Err(fail(format!(
                        "package `{}` has duplicate edge `{}`",
                        pkg.display_name, edge.name
                    )));
                }
                if edge.target.as_usize() >= p.packages.len() {
                    return Err(fail(format!(
                        "package `{}` edge `{}` target {} out of bounds",
                        pkg.display_name,
                        edge.name,
                        edge.target.raw()
                    )));
                }
            }

            Self::check_contiguous_range(
                &pkg.file_range,
                &mut file_cursor,
                &pkg.display_name,
                "file_range",
            )?;
            Self::check_contiguous_range(
                &pkg.type_def_range,
                &mut type_cursor,
                &pkg.display_name,
                "type_def_range",
            )?;
            Self::check_contiguous_range(
                &pkg.global_range,
                &mut global_cursor,
                &pkg.display_name,
                "global_range",
            )?;
            Self::check_contiguous_range(
                &pkg.func_range,
                &mut func_cursor,
                &pkg.display_name,
                "func_range",
            )?;

            for &(init_fn, target_global) in &pkg.global_init_order {
                if !pkg.func_range.contains(&init_fn.raw()) {
                    return Err(fail(format!(
                        "package `{}` global_init_order func {} outside {:?}",
                        pkg.display_name,
                        init_fn.raw(),
                        pkg.func_range
                    )));
                }
                if !pkg.global_range.contains(&target_global.raw()) {
                    return Err(fail(format!(
                        "package `{}` global_init_order global {} outside {:?}",
                        pkg.display_name,
                        target_global.raw(),
                        pkg.global_range
                    )));
                }
            }
            if let Some(init_fn) = pkg.init_func {
                if !pkg.func_range.contains(&init_fn.raw()) {
                    return Err(fail(format!(
                        "package `{}` init_func {} outside {:?}",
                        pkg.display_name,
                        init_fn.raw(),
                        pkg.func_range
                    )));
                }
                expected_inits.insert(expected_idx);
            }
            if let Some(test_init) = pkg.test_init
                && !pkg.func_range.contains(&test_init.raw())
            {
                return Err(fail(format!(
                    "package `{}` test_init {} outside {:?}",
                    pkg.display_name,
                    test_init.raw(),
                    pkg.func_range
                )));
            }
        }

        if file_cursor as usize != p.files.len() {
            return Err(fail(format!(
                "file_ranges end at {file_cursor} != files.len() {}",
                p.files.len()
            )));
        }
        if type_cursor as usize != p.type_defs.len() {
            return Err(fail(format!(
                "type_def_ranges end at {type_cursor} != type_defs.len() {}",
                p.type_defs.len()
            )));
        }
        for &(wk, tid) in &p.well_known_types {
            if tid.as_usize() >= p.type_defs.len() {
                return Err(fail(format!(
                    "well_known_types[{wk:?}] TypeDefId({}) out of bounds for {} type_defs",
                    tid.raw(),
                    p.type_defs.len()
                )));
            }
        }
        if global_cursor as usize != p.globals.len() {
            return Err(fail(format!(
                "global_ranges end at {global_cursor} != globals.len() {}",
                p.globals.len()
            )));
        }
        if func_cursor as usize != p.funcs.len() {
            return Err(fail(format!(
                "func_ranges end at {func_cursor} != funcs.len() {}",
                p.funcs.len()
            )));
        }

        // Verify ownership tags on global tables match ranges.
        for (i, file) in p.files.iter().enumerate() {
            let owner = file.package;
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len() || !p.package(owner).file_range.contains(&raw) {
                return Err(fail(format!(
                    "file {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.type_defs.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len()
                || !p.package(*owner).type_def_range.contains(&raw)
            {
                return Err(fail(format!(
                    "type_def {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.globals.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len()
                || !p.package(*owner).global_range.contains(&raw)
            {
                return Err(fail(format!(
                    "global {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.funcs.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len() || !p.package(*owner).func_range.contains(&raw)
            {
                return Err(fail(format!(
                    "func {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }

        // Verify `init_order`.
        let mut seen_inits = FxHashSet::default();
        for &pkg in &p.init_order {
            if pkg.as_usize() >= p.packages.len() {
                return Err(fail(format!(
                    "init_order contains out-of-bounds package {}",
                    pkg.raw()
                )));
            }
            if !seen_inits.insert(pkg) {
                return Err(fail(format!(
                    "init_order contains duplicate package {}",
                    pkg.raw()
                )));
            }
            if !expected_inits.contains(&pkg) {
                return Err(fail(format!(
                    "init_order contains package {} which has no init_func",
                    pkg.raw()
                )));
            }
        }
        if seen_inits.len() != expected_inits.len() {
            return Err(fail(format!(
                "init_order has {} entries but {} packages have init_func",
                seen_inits.len(),
                expected_inits.len()
            )));
        }

        for (idx, (owner, _)) in p.impl_rules.iter().enumerate() {
            if owner.as_usize() >= p.packages.len() {
                return Err(fail(format!(
                    "impl_rule {idx} has out-of-bounds owner {}",
                    owner.raw()
                )));
            }
        }
        validate_local_tables(
            p,
            p.type_defs.iter().map(|(_, def)| def),
            p.globals.iter().map(|(_, global)| global),
            p.funcs.iter().map(|(_, func)| func),
            p.impl_rules.iter().map(|(_, rule)| rule),
        )
        .map_err(MirLinkError::InvalidProgram)
    }

    fn check_contiguous_range(
        range: &std::ops::Range<u32>,
        cursor: &mut u32,
        pkg_name: &baml_base::Name,
        label: &str,
    ) -> Result<(), MirLinkError> {
        if range.start != *cursor || range.start > range.end {
            return Err(fail(format!(
                "package `{pkg_name}` has non-contiguous {label} {range:?} (expected start {cursor})"
            )));
        }
        *cursor = range.end;
        Ok(())
    }
}

impl IdSpace for LinkedMirProgram {
    fn type_defs(&self) -> Bounds {
        Bounds::all_local(self.type_defs.len())
    }

    fn globals(&self) -> Bounds {
        Bounds::all_local(self.globals.len())
    }

    fn funcs(&self) -> Bounds {
        Bounds::all_local(self.funcs.len())
    }

    fn files(&self) -> usize {
        self.files.len()
    }

    fn func_key(&self, id: FuncId) -> &FuncKey {
        &self.func(id).1.key
    }
}
