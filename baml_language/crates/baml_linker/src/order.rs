use baml_base::Name;
use baml_linker_types::InitTail;

use super::{
    LinkError, LinkPackageId, LinkSet, PerPackage,
    bind::Tables,
    layout::{Bucket, HeadKeys, Interner, Placed, SlotLayout, TailSlots, UnitObjects},
    space::{Resolved, global_operand},
};

pub(super) struct LayoutOrder {
    members: Vec<LinkPackageId>,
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
        if tail.init.is_none() && !(tail.objects.is_empty() && tail.slot_objects.is_empty()) {
            return Err(LinkError::invalid(format!(
                "package `{name}` has objects in its tail with no `$init` to run them"
            )));
        }
        Ok(())
    }

    pub(super) fn members(&self) -> &[LinkPackageId] {
        &self.members
    }

    pub(super) fn init_order(&self) -> &[LinkPackageId] {
        &self.init
    }

    pub(super) fn has_tail(set: &LinkSet<'_>, id: LinkPackageId) -> bool {
        set.package(id).tail.is_some_and(|tail| tail.init.is_some())
    }
}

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

pub(super) struct Objects {
    pub(super) units: PerPackage<UnitObjects>,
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

pub(super) fn tail_of<'a>(set: &LinkSet<'a>, id: LinkPackageId) -> &'a InitTail {
    set.package(id)
        .tail
        .unwrap_or_else(|| unreachable!("ordered tails exist"))
}
