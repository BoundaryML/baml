//! The layout: package-major in set order — each package's buckets, then
//! its tail — and, separately, the order the tails' `$init`s execute in.

use baml_base::Name;
use baml_linker_types::InitTail;

use super::{
    LinkError, LinkPackageId, LinkSet, PerPackage,
    bind::Tables,
    layout::{Bucket, HeadKeys, Interner, Placed, SlotLayout, TailSlots, UnitObjects},
    space::{Resolved, global_operand},
};

/// The order everything is laid out in, and the order init parts run in.
pub(super) struct LayoutOrder {
    /// The packages, in set order: the placement order.
    members: Vec<LinkPackageId>,
    /// The packages with an init part, in initialization order.
    init: Vec<LinkPackageId>,
}

impl LayoutOrder {
    pub(super) fn new(set: &LinkSet<'_>) -> Result<Self, LinkError> {
        for package in &set.packages {
            if let Some(tail) = package.tail {
                Self::validate_tail(&package.name, tail)?;
            }
        }
        let members: Vec<LinkPackageId> = set.ids().collect();
        let with_init: Vec<LinkPackageId> = members
            .iter()
            .copied()
            .filter(|&id| Self::has_tail(set, id))
            .collect();
        let init = init_order(set, &with_init)?;
        Ok(Self { members, init })
    }

    fn validate_tail(name: &Name, tail: &InitTail) -> Result<(), LinkError> {
        let init_ok = tail.init.is_none_or(|k| (k as usize) < tail.objects.len());
        let slots_ok = tail
            .slot_objects
            .iter()
            .all(|&object| (object as usize) < tail.objects.len());
        if !(init_ok && slots_ok) {
            return Err(LinkError::invalid(format!(
                "package `{name}` has a malformed init tail"
            )));
        }
        // A tail is placed only when its `$init` names it. Objects nothing
        // names would go unplaced while operands still reached for them, so
        // the linker refuses it outright.
        if tail.init.is_none() && !(tail.objects.is_empty() && tail.slot_objects.is_empty()) {
            return Err(LinkError::invalid(format!(
                "package `{name}` has objects in its tail with no `$init` to run them"
            )));
        }
        Ok(())
    }

    /// The placement order.
    pub(super) fn members(&self) -> &[LinkPackageId] {
        &self.members
    }

    /// The order the tails' `$init`s execute in.
    pub(super) fn init_order(&self) -> &[LinkPackageId] {
        &self.init
    }

    /// Whether `id` has a tail to place: one its `$init` names.
    pub(super) fn has_tail(set: &LinkSet<'_>, id: LinkPackageId) -> bool {
        set.package(id).tail.is_some_and(|tail| tail.init.is_some())
    }
}

/// Package initialization order: a package with `let`s initializes after
/// every package with `let`s it reaches over the set's edges — directly, or
/// through packages that have none — and among the packages free to
/// initialize, the one placed first in the set goes first, so one set has
/// one order. A package's label takes no part: renaming a package does not
/// reorder its initialization. (The set's placement is the program's, which
/// orders a package's dependencies by EDGE name, so renaming an edge may.)
///
/// Reach is taken over every edge rather than between the members alone:
/// the packages without `let`s between two members still carry the
/// dependency. The language packages reach one another, so the graph over
/// all packages is not acyclic; only two MEMBERS that reach each other are an
/// error ([`LinkError::InitCycle`]). Reach is transitive, so with no such
/// pair the order it induces on the members is a strict partial order, and
/// every member is placed. The rule is [`baml_base::package_order::init_order`],
/// which every consumer that orders initialization shares.
fn init_order(
    set: &LinkSet<'_>,
    members: &[LinkPackageId],
) -> Result<Vec<LinkPackageId>, LinkError> {
    let edges: Vec<Vec<usize>> = set
        .packages
        .iter()
        .map(|package| {
            package
                .edges
                .iter()
                .map(|edge| edge.target.0 as usize)
                .collect()
        })
        .collect();
    let members: Vec<usize> = members.iter().map(|id| id.0 as usize).collect();
    baml_base::package_order::init_order(&edges, &members)
        .map(|order| order.into_iter().map(LinkPackageId::of).collect())
        .map_err(|cycle| LinkError::InitCycle {
            package: set.name(LinkPackageId::of(cycle.package)).clone(),
            other: set.name(LinkPackageId::of(cycle.other)).clone(),
        })
}

/// Every unit's and tail's slot layout.
pub(super) struct Slots {
    pub(super) units: PerPackage<SlotLayout>,
    pub(super) tails: PerPackage<TailSlots>,
    pub(super) total: usize,
}

impl Slots {
    pub(super) fn new(set: &LinkSet<'_>, order: &LayoutOrder) -> Result<Self, LinkError> {
        let mut units = PerPackage::try_from_set(set, |_, package| {
            SlotLayout::partition(&package.name, package.unit)
        })?;
        let mut tails = PerPackage::try_from_set(set, |_, _| Ok(TailSlots::default()))?;
        let mut cursor = 0usize;
        for &id in order.members() {
            units[id].func_base = cursor;
            cursor += units[id].func_count;
            units[id].let_base = cursor;
            cursor += units[id].let_count;
            if LayoutOrder::has_tail(set, id) {
                tails[id].base = cursor;
                cursor += tail_of(set, id).slot_objects.len();
            }
        }
        Ok(Self {
            units,
            tails,
            total: cursor,
        })
    }
}

/// Every unit's and tail's object layout.
pub(super) struct Objects {
    pub(super) units: PerPackage<UnitObjects>,
    /// Each tail object's place, in tail order.
    pub(super) tails: PerPackage<Vec<Placed>>,
    pub(super) total: usize,
}

impl Objects {
    pub(super) fn new(
        set: &LinkSet<'_>,
        order: &LayoutOrder,
        slots: &Slots,
        globals: &Resolved,
        tables: &PerPackage<Tables>,
    ) -> Result<Self, LinkError> {
        let mut units = PerPackage::try_from_set(set, |_, _| Ok(UnitObjects::default()))?;
        let mut tails = PerPackage::try_from_set(set, |_, package| {
            Ok(vec![
                Placed::Own(0);
                package.tail.map_or(0, |tail| tail.objects.len())
            ])
        })?;
        let mut interner = Interner::default();
        let mut cursor = 0usize;
        for &id in order.members() {
            let package = set.package(id);
            let target = &mut units[id];
            for bucket in Bucket::ALL {
                match bucket {
                    Bucket::Class => target.class_base = cursor,
                    Bucket::Enum => target.enum_base = cursor,
                    Bucket::Interface => target.interface_base = cursor,
                    Bucket::Alias => target.alias_base = cursor,
                    Bucket::Code => {
                        let base_slot = |raw: usize| {
                            global_operand(&package.name, raw, &globals.units[id], |local| {
                                slots.units[id].local(local)
                            })
                        };
                        let keys = HeadKeys::of_unit(id, package.unit, &tables[id].unit);
                        let (code, placed) = interner.place(
                            &package.name,
                            &package.unit.code,
                            base_slot,
                            &keys,
                            cursor,
                        )?;
                        target.code = code;
                        cursor += placed;
                        continue;
                    }
                }
                cursor += bucket.objects(package.unit).len();
            }
            if LayoutOrder::has_tail(set, id) {
                let tail = tail_of(set, id);
                let base_slot = |raw: usize| {
                    global_operand(&package.name, raw, &globals.tails[id], |local| {
                        slots.tails[id].local(tail, local)
                    })
                };
                let keys = HeadKeys::of_tail(tail, &tables[id].tail);
                let (placed, count) =
                    interner.place(&package.name, &tail.objects, base_slot, &keys, cursor)?;
                tails[id].copy_from_slice(&placed);
                cursor += count;
            }
        }
        Ok(Self {
            units,
            tails,
            total: cursor,
        })
    }
}

/// The tail of a package the layout order placed — it has one by
/// construction.
pub(super) fn tail_of<'a>(set: &LinkSet<'a>, id: LinkPackageId) -> &'a InitTail {
    set.package(id)
        .tail
        .unwrap_or_else(|| unreachable!("ordered tails exist"))
}
