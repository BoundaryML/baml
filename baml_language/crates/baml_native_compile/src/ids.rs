//! Id relocation between a runtime-compile link and the running program.
//!
//! `baml_mir_linker` numbers every package, type definition, global, function,
//! file, and impl rule by prefix sums in package order. A [`HostImage`]'s
//! packages come first in every runtime-compile link, so their ids equal the
//! ids of the host's own link. The packages after them (dynamic packages the
//! request mounts, and the new package) get ids that start where the host's
//! end, in every link: two independent compiles reuse the same numbers. The
//! runtime therefore places each such package in ranges it reserves, and the
//! code generator relocates every id it bakes into code through an [`IdMap`].
//!
//! [`HostImage`]: crate::HostImage

use std::ops::Range;

use baml_bcu::{GlobalId, TypeDefId};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use borsh::{BorshDeserialize, BorshSerialize};

/// Count of ids of each kind, or the first free id of each kind.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct IdExtent {
    pub packages: u32,
    pub type_defs: u32,
    pub globals: u32,
    pub funcs: u32,
    pub files: u32,
    pub impl_rules: u32,
}

/// The ids one package occupies in a link.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct IdRanges {
    pub type_defs: Range<u32>,
    pub globals: Range<u32>,
    pub funcs: Range<u32>,
    pub files: Range<u32>,
    pub impl_rules: Range<u32>,
}

/// Where the running program placed one package that is not part of the
/// host: its runtime package id and the first runtime `TypeDefId` and global
/// slot of its declarations. The package's own declarations keep their
/// order, so declaration `k` of the package (in link order) is at
/// `type_def_base + k` / `global_base + k`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct RuntimeBases {
    pub package: u32,
    pub type_def_base: u32,
    pub global_base: u32,
}

/// Why an [`IdMap`] could not be built.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdMapError {
    #[error("no runtime placement was given for dynamic package {id}")]
    MissingPlacement { id: u32 },
    #[error("a runtime placement overlaps the host's ids: {detail}")]
    OverlapsHost { detail: String },
    #[error("a relocated id does not fit in u32")]
    Overflow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Segment {
    link_package: u32,
    runtime_package: u32,
    type_defs: Range<u32>,
    type_def_base: u32,
    globals: Range<u32>,
    global_base: u32,
}

/// Maps the package, type-definition, and global ids of one runtime-compile
/// link to the running program's ids.
///
/// Host ids map to themselves. Ids of the other packages map into the
/// ranges given by their [`RuntimeBases`]. Function, file, and impl-rule ids
/// are not runtime identities (the code generator resolves functions to its
/// own table slots and rules to their owning interface), so they are not
/// mapped; [`crate::CompiledPackage::new_ids`] reports their new ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdMap {
    host: IdExtent,
    /// Non-host packages in link order (so ranges are ascending).
    segments: Vec<Segment>,
}

impl IdMap {
    pub(crate) fn new(
        program: &LinkedMirProgram,
        host: IdExtent,
        placements: &[(PackageIdx, RuntimeBases)],
    ) -> Result<Self, IdMapError> {
        let mut segments = Vec::with_capacity(placements.len());
        for &(link_package, bases) in placements {
            let linked = program.package(link_package);
            let type_count = linked.type_def_range.end - linked.type_def_range.start;
            let global_count = linked.global_range.end - linked.global_range.start;
            bases
                .type_def_base
                .checked_add(type_count)
                .ok_or(IdMapError::Overflow)?;
            bases
                .global_base
                .checked_add(global_count)
                .ok_or(IdMapError::Overflow)?;
            if bases.package < host.packages
                || (type_count > 0 && bases.type_def_base < host.type_defs)
                || (global_count > 0 && bases.global_base < host.globals)
            {
                return Err(IdMapError::OverlapsHost {
                    detail: format!(
                        "package `{}` placed at {bases:?}, host extent {host:?}",
                        linked.display_name
                    ),
                });
            }
            segments.push(Segment {
                link_package: link_package.raw(),
                runtime_package: bases.package,
                type_defs: linked.type_def_range.clone(),
                type_def_base: bases.type_def_base,
                globals: linked.global_range.clone(),
                global_base: bases.global_base,
            });
        }
        segments.sort_by_key(|segment| segment.link_package);
        Ok(Self { host, segments })
    }

    /// The running program's id of link package `package`.
    pub fn package(&self, package: PackageIdx) -> u32 {
        if package.raw() < self.host.packages {
            return package.raw();
        }
        self.segments
            .iter()
            .find(|segment| segment.link_package == package.raw())
            .map_or(package.raw(), |segment| segment.runtime_package)
    }

    /// The running program's `TypeDefId` for link type `id`. The runtime type
    /// tag of a declared head is `baml_type::typetag::CLASS_BASE` plus this
    /// value, as for the host's own declarations.
    pub fn type_def(&self, id: TypeDefId) -> TypeDefId {
        let raw = id.raw();
        if raw < self.host.type_defs {
            return id;
        }
        self.segments
            .iter()
            .find(|segment| segment.type_defs.contains(&raw))
            .map_or(id, |segment| {
                TypeDefId::new(segment.type_def_base + (raw - segment.type_defs.start))
            })
    }

    /// The running program's global slot for link global `id`.
    pub fn global(&self, id: GlobalId) -> GlobalId {
        let raw = id.raw();
        if raw < self.host.globals {
            return id;
        }
        self.segments
            .iter()
            .find(|segment| segment.globals.contains(&raw))
            .map_or(id, |segment| {
                GlobalId::new(segment.global_base + (raw - segment.globals.start))
            })
    }
}
