//! Compile-time GC-root verifier for planned WebAssembly functions.
//!
//! Independently checks every soundness invariant required by the moving GC
//! (`bex2_heap::frames`):
//! 1. No `LocalClass::Derived` local is live across any collecting or suspending
//!    safepoint.
//! 2. Every `ValueHeader`/`ValuePayload` pair live across a collecting safepoint
//!    is spilled as a 16-byte `RefKind::Value` slot (16-byte aligned, >= 16)
//!    present in that site's `SiteEntry.refs`.
//! 3. Every `RawRef` live across a collecting safepoint is spilled as an 8-byte
//!    `RefKind::RawPtr` slot (8-byte aligned, >= 8) present in `SiteEntry.refs`.
//! 4. No two reference slots in a site's `SiteEntry.refs` overlap, and every
//!    slot ends within `frame_size`.

use bex2_heap_types::site_table::{FRAME_ALIGN, MAX_FRAME_SIZE};

use crate::{
    error::EmitError,
    ir::{Function, LocalClass, Terminator},
    site_table::{RefKind, SiteEntry},
    util::BitSet,
};

/// Verified slot assignment for a local at a safepoint.
#[derive(Clone, Copy, Debug)]
pub(crate) struct VerifiedSite<'a> {
    pub(crate) block: usize,
    pub(crate) live_after: &'a BitSet,
    pub(crate) entry: Option<&'a SiteEntry>,
    pub(crate) frame_size: u32,
}

/// Runs compile-time GC-root verification on all safepoints of `f`.
pub(crate) fn verify_function(
    f: &Function,
    sites: &[VerifiedSite<'_>],
    slot_for_local: &[Option<u32>],
) -> Result<(), EmitError> {
    let err = |block: usize, msg: String| EmitError::GcVerify {
        function: f.name.clone(),
        block,
        message: msg,
    };

    for s in sites {
        let Some(Terminator::Safepoint(sc)) = &f.blocks[s.block].term else {
            return Err(err(
                s.block,
                "verified site block is not a safepoint".into(),
            ));
        };
        if !sc.effects.is_site() {
            continue;
        }

        // 1. Check frame size & reference map geometry if a site entry was emitted.
        if let Some(entry) = s.entry {
            let align = u32::try_from(FRAME_ALIGN).expect("FRAME_ALIGN fits in u32");
            if entry.frame_size < align
                || !entry.frame_size.is_multiple_of(align)
                || entry.frame_size > MAX_FRAME_SIZE
            {
                return Err(err(
                    s.block,
                    format!("invalid frame size {} in site entry", entry.frame_size),
                ));
            }
            if entry.frame_size != s.frame_size {
                return Err(err(
                    s.block,
                    format!(
                        "site entry frame_size {} != function frame_size {}",
                        entry.frame_size, s.frame_size
                    ),
                ));
            }

            // Check alignment, bounds, and pairwise non-overlap of ref slots.
            let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(entry.refs.len());
            for r in &entry.refs {
                let (align, size, min_off) = match r.kind {
                    RefKind::Value => (16u32, 16u32, 16u32),
                    RefKind::RawPtr => (8u32, 8u32, 8u32),
                };
                if r.offset < min_off || !r.offset.is_multiple_of(align) {
                    return Err(err(
                        s.block,
                        format!("misaligned ref slot {:?} at offset {}", r.kind, r.offset),
                    ));
                }
                let end = r.offset.checked_add(size).ok_or_else(|| {
                    err(s.block, format!("ref slot overflow at offset {}", r.offset))
                })?;
                if end > entry.frame_size {
                    return Err(err(
                        s.block,
                        format!(
                            "ref slot {}..{} exceeds frame_size {}",
                            r.offset, end, entry.frame_size
                        ),
                    ));
                }
                ranges.push((r.offset, end));
            }
            ranges.sort_unstable();
            for pair in ranges.windows(2) {
                if pair[0].1 > pair[1].0 {
                    return Err(err(
                        s.block,
                        format!(
                            "overlapping ref slots {}..{} and {}..{}",
                            pair[0].0, pair[0].1, pair[1].0, pair[1].1
                        ),
                    ));
                }
            }
        }

        // 2. Check every local live across the safepoint.
        for local_idx in s.live_after.iter() {
            let decl = &f.locals[local_idx];
            match decl.class {
                LocalClass::Derived => {
                    return Err(EmitError::DerivedPointerAcrossSafepoint {
                        function: f.name.clone(),
                        block: s.block,
                        local: u32::try_from(local_idx).unwrap_or(u32::MAX),
                    });
                }
                LocalClass::FramePointer | LocalClass::Scalar => {}
                LocalClass::ValueHeader => {
                    let partner = decl.partner.ok_or_else(|| {
                        err(
                            s.block,
                            format!("ValueHeader local {local_idx} missing partner"),
                        )
                    })?;
                    if !s.live_after.contains(partner.0 as usize) {
                        return Err(err(
                            s.block,
                            format!(
                                "ValueHeader local {local_idx} is live across safepoint without its payload partner {}",
                                partner.0
                            ),
                        ));
                    }
                    if sc.effects.may_collect {
                        let off = slot_for_local[local_idx].ok_or_else(|| {
                            err(
                                s.block,
                                format!("live Value local {local_idx} has no spill slot"),
                            )
                        })?;
                        let entry = s.entry.ok_or_else(|| {
                            err(
                                s.block,
                                format!(
                                    "collecting site with live Value {local_idx} has no SiteEntry"
                                ),
                            )
                        })?;
                        if !entry
                            .refs
                            .iter()
                            .any(|r| r.kind == RefKind::Value && r.offset == off)
                        {
                            return Err(err(
                                s.block,
                                format!(
                                    "live Value local {local_idx} (slot {off}) missing from site ref map"
                                ),
                            ));
                        }
                    }
                }
                LocalClass::ValuePayload => {
                    let partner = decl.partner.ok_or_else(|| {
                        err(
                            s.block,
                            format!("ValuePayload local {local_idx} missing partner"),
                        )
                    })?;
                    if !s.live_after.contains(partner.0 as usize) {
                        return Err(err(
                            s.block,
                            format!(
                                "ValuePayload local {local_idx} is live across safepoint without its header partner {}",
                                partner.0
                            ),
                        ));
                    }
                }
                LocalClass::RawRef => {
                    if sc.effects.may_collect {
                        let off = slot_for_local[local_idx].ok_or_else(|| {
                            err(
                                s.block,
                                format!("live RawRef local {local_idx} has no spill slot"),
                            )
                        })?;
                        let entry = s.entry.ok_or_else(|| {
                            err(
                                s.block,
                                format!(
                                    "collecting site with live RawRef {local_idx} has no SiteEntry"
                                ),
                            )
                        })?;
                        if !entry
                            .refs
                            .iter()
                            .any(|r| r.kind == RefKind::RawPtr && r.offset == off)
                        {
                            return Err(err(
                                s.block,
                                format!(
                                    "live RawRef local {local_idx} (slot {off}) missing from site ref map"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    Ok(())
}
