use baml_type::wire::DepSlot;
use borsh::BorshSerialize;

use crate::{
    BcuMeta, BcuModule, BcuModuleTables, FuncId, FuncKey, GlobalId, NotDeterministic, TypeDefId,
    ids::{Id, SymbolTable, WireRef},
    mir::{FuncUse, GlobalUse, MirVisitorMut, RealizedTy, RuntimeTy, TyTemplate},
};

impl BcuModuleTables {
    pub fn finish(mut self) -> Result<BcuModule, NotDeterministic> {
        self.arrange();
        BcuModule::from_arranged(self)
    }

    fn arrange(&mut self) {
        let slots = SlotMap(self.dependencies.arrange());
        let slot = |slot: &DepSlot| slots.remap(*slot);
        let types = reorder_imports(&mut self.type_defs, |import| {
            *import = WireRef::new(import.wire_name().map_key(slot));
            import.wire_name().clone()
        });
        let globals = reorder_imports(&mut self.globals, |import| {
            *import = WireRef::new(import.wire_name().map_key(slot));
            import.wire_name().clone()
        });
        for (_, owner) in &mut self.foreign_file_owners {
            *owner = slots.remap(*owner);
        }
        self.visit_all(&mut Renumber {
            slots: &slots,
            types: &types,
            globals: &globals,
        });
        for (_, global) in &mut self.global_init_order {
            *global = globals[global.as_usize()];
        }
        for (_, type_def) in &mut self.well_known_types {
            *type_def = types[type_def.as_usize()];
        }

        let funcs = reorder_imports(&mut self.funcs, |import| encoded(import));
        self.visit_all(&mut RenumberFuncs(&funcs));
        for (func, _) in &mut self.global_init_order {
            *func = funcs[func.as_usize()];
        }
        for func in self.init_func.iter_mut().chain(&mut self.test_init) {
            *func = funcs[func.as_usize()];
        }
    }

    pub(crate) fn arrangement_fault(&self) -> Option<&'static str> {
        if let Some(fault) = self.dependencies.arrangement_fault() {
            return Some(fault);
        }
        if !self
            .type_defs
            .imports()
            .is_sorted_by_key(WireRef::wire_name)
        {
            return Some("its imported types are not in name order");
        }
        if !self.globals.imports().is_sorted_by_key(WireRef::wire_name) {
            return Some("its imported globals are not in name order");
        }
        (!self.funcs.imports().is_sorted_by_key(encoded))
            .then_some("its imported functions are not in key order")
    }

    fn visit_all(&mut self, visitor: &mut impl MirVisitorMut) {
        for type_def in self.type_defs.locals_mut() {
            visitor.visit_local_type_def(type_def);
        }
        for global in self.globals.locals_mut() {
            visitor.visit_local_global(global);
        }
        for func in self.funcs.locals_mut() {
            visitor.visit_local_func(func);
        }
        for key in self.funcs.imports_mut() {
            visitor.visit_func_key(key);
        }
        for rule in &mut self.impl_rules {
            visitor.visit_impl_rule(rule);
        }
    }
}

impl BcuMeta {
    #[must_use]
    pub fn in_deterministic_form(mut self) -> BcuMeta {
        let slots = SlotMap(self.dependencies.arrange());
        self.rows = self
            .rows
            .try_map_heads::<_, std::convert::Infallible>(&mut |name| {
                Ok(name.map_key(|slot| slots.remap(*slot)))
            })
            .unwrap_or_else(|never| match never {});
        self
    }
}

struct SlotMap(Vec<usize>);

impl SlotMap {
    fn remap(&self, slot: DepSlot) -> DepSlot {
        slot.dependency_index()
            .map_or(slot, |index| DepSlot::of_dependency_index(self.0[index]))
    }
}

fn encoded<T: BorshSerialize>(value: &T) -> Vec<u8> {
    borsh::to_vec(value).expect("writing to memory does not fail")
}

fn reorder_imports<K, Local, Import, Key: Ord>(
    table: &mut SymbolTable<K, Local, Import>,
    mut rewrite: impl FnMut(&mut Import) -> Key,
) -> Vec<Id<K>> {
    let locals = table.local_len();
    let imports = table.imports_mut();
    let mut keyed: Vec<(Key, usize, Import)> = std::mem::take(imports)
        .into_iter()
        .enumerate()
        .map(|(old, mut import)| (rewrite(&mut import), old, import))
        .collect();
    keyed.sort_by(|(a, _, _), (b, _, _)| a.cmp(b));

    let id = |index: usize| Id::new(u32::try_from(index).expect("a table's ids fit u32"));
    let mut new_ids: Vec<Id<K>> = (0..locals + keyed.len()).map(id).collect();
    for (new, (_, old, import)) in keyed.into_iter().enumerate() {
        new_ids[locals + old] = id(locals + new);
        imports.push(import);
    }
    new_ids
}

struct Renumber<'a> {
    slots: &'a SlotMap,
    types: &'a [TypeDefId],
    globals: &'a [GlobalId],
}

impl MirVisitorMut for Renumber<'_> {
    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.types[id.as_usize()];
    }

    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        *id = self.globals[id.as_usize()];
    }

    fn visit_runtime_ty(&mut self, ty: &mut RuntimeTy) {
        ty.visit_heads_mut(&mut |head| self.visit_type_def(head));
    }

    fn visit_realized_ty(&mut self, ty: &mut RealizedTy) {
        ty.visit_heads_mut(&mut |head| self.visit_type_def(head));
    }

    fn visit_template(&mut self, ty: &mut TyTemplate) {
        ty.visit_heads_mut(&mut |head| self.visit_type_def(head));
    }

    fn visit_func_key(&mut self, key: &mut FuncKey) {
        match key {
            FuncKey::Free(name) => *name = name.map_key(|slot| self.slots.remap(*slot)),
            FuncKey::ImplMethod { slot, .. } => *slot = self.slots.remap(*slot),
            FuncKey::Method { .. }
            | FuncKey::InterfaceDefault { .. }
            | FuncKey::GlobalInit(_)
            | FuncKey::PackageInit
            | FuncKey::TestInit => {}
        }
        self.super_func_key(key);
    }
}

struct RenumberFuncs<'a>(&'a [FuncId]);

impl MirVisitorMut for RenumberFuncs<'_> {
    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        *id = self.0[id.as_usize()];
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Name;
    use baml_type::{
        WireName,
        wire::{DepSlot, Dependencies},
    };

    use crate::{BcuModule, BcuModuleTables, FuncKey, TypeDefRef, ids::SymbolTable};

    fn direct(edges: &[(&str, [u8; 32])]) -> Dependencies {
        let mut table = Dependencies::default();
        for (edge, digest) in edges {
            table.add_direct(Name::new(*edge), *digest);
        }
        table
    }

    fn import(dependency: usize, name: &str) -> WireName {
        WireName::qualified(
            DepSlot::of_dependency_index(dependency),
            Vec::new(),
            Name::new(name),
        )
    }

    fn tables() -> BcuModuleTables {
        BcuModuleTables {
            meta_digest: [7; 32],
            compiler_version: "test".to_owned(),
            claimed_version: None,
            dependencies: direct(&[("zeta", [9; 32]), ("alpha", [9; 32])]),
            files: Vec::new(),
            file_line_starts: Vec::new(),
            foreign_file_owners: Vec::new(),
            type_defs: SymbolTable::from_parts(
                Vec::new(),
                vec![
                    TypeDefRef::new(import(0, "Zebra")),
                    TypeDefRef::new(import(1, "Yak")),
                    TypeDefRef::new(import(0, "Ant")),
                ],
            ),
            globals: SymbolTable::from_parts(Vec::new(), Vec::new()),
            funcs: SymbolTable::from_parts(
                Vec::new(),
                vec![
                    FuncKey::Free(import(0, "run")),
                    FuncKey::Free(import(1, "run")),
                ],
            ),
            impl_rules: Vec::new(),
            global_init_order: Vec::new(),
            init_func: None,
            test_init: None,
            well_known_types: Vec::new(),
        }
    }

    #[test]
    fn finish_orders_every_table_by_what_it_names() {
        let module = tables().finish().unwrap();
        assert_eq!(
            module.dependencies,
            direct(&[("alpha", [9; 32]), ("zeta", [9; 32])])
        );
        let types: Vec<&WireName> = module
            .type_defs
            .imports()
            .iter()
            .map(TypeDefRef::wire_name)
            .collect();
        assert_eq!(
            types,
            [&import(0, "Yak"), &import(1, "Ant"), &import(1, "Zebra")]
        );
        assert_eq!(
            module.funcs.imports(),
            [
                FuncKey::Free(import(0, "run")),
                FuncKey::Free(import(1, "run"))
            ]
        );
        assert_eq!(module.clone().into_tables().finish().unwrap(), module);
    }

    #[test]
    fn the_same_tables_met_in_another_order_are_the_same_module() {
        let mut other = tables();
        other.dependencies = direct(&[("alpha", [9; 32]), ("zeta", [9; 32])]);
        let slot = |name: &WireName| {
            name.map_key(|slot| match slot.dependency_index() {
                Some(index) => DepSlot::of_dependency_index(1 - index),
                None => *slot,
            })
        };
        let mut types: Vec<TypeDefRef> = other
            .type_defs
            .imports()
            .iter()
            .map(|import| TypeDefRef::new(slot(import.wire_name())))
            .collect();
        types.rotate_left(1);
        other.type_defs = SymbolTable::from_parts(Vec::new(), types);
        other.funcs = SymbolTable::from_parts(
            Vec::new(),
            vec![
                FuncKey::Free(import(0, "run")),
                FuncKey::Free(import(1, "run")),
            ],
        );
        assert_ne!(other, tables());
        assert_eq!(other.finish().unwrap(), tables().finish().unwrap());
    }

    fn diamond() -> BcuModuleTables {
        let mut dependencies = Dependencies::default();
        let net = dependencies.add_package([1; 32]);
        let http = dependencies.add_direct(Name::new("http"), [2; 32]);
        let auth = dependencies.add_direct(Name::new("auth"), [3; 32]);
        dependencies.link(auth, Name::new("sockets"), net);
        dependencies.link(http, Name::new("net"), net);
        dependencies.add_language(baml_base::LangPackage::Baml);
        BcuModuleTables {
            dependencies,
            type_defs: SymbolTable::from_parts(Vec::new(), Vec::new()),
            funcs: SymbolTable::from_parts(Vec::new(), Vec::new()),
            ..tables()
        }
    }

    #[test]
    fn finish_orders_dependencies_breadth_first_and_renumbers_their_edges() {
        let module = diamond().finish().unwrap();
        let mut expected = Dependencies::default();
        expected.add_language(baml_base::LangPackage::Baml);
        let auth = expected.add_direct(Name::new("auth"), [3; 32]);
        let http = expected.add_direct(Name::new("http"), [2; 32]);
        let net = expected.add_via(auth, Name::new("sockets"), [1; 32]);
        expected.link(http, Name::new("net"), net);
        assert_eq!(module.dependencies, expected);
    }

    #[test]
    fn a_table_that_is_not_its_own_breadth_first_numbering_is_refused() {
        let arranged = diamond().finish().unwrap().dependencies.clone();
        assert_eq!(arranged.arrangement_fault(), None);
        let mut exchanged = arranged.clone();
        exchanged.entries.swap(1, 2);
        for edge in &mut exchanged.own {
            edge.to = DepSlot(5 - edge.to.0);
        }
        let mut unreached = arranged.clone();
        unreached.add_package([8; 32]);
        let mut unsorted = arranged.clone();
        unsorted.own.reverse();
        let mut late = arranged;
        late.entries.rotate_left(1);
        for table in [exchanged, unreached, unsorted, late] {
            assert!(table.arrangement_fault().is_some(), "{table:?}");
        }
    }

    fn interface() -> crate::BcuMeta {
        let thrown = |slot: u32, name: &str| {
            baml_type::Ty::Class(
                WireName::qualified(DepSlot(slot), Vec::new(), Name::new(name)),
                Box::new([]),
            )
        };
        let mut rows = crate::PackageInterface::<WireName>::default();
        rows.throw_sets.direct.insert(
            Name::new("run"),
            [thrown(1, "Refused"), thrown(3, "Denied")].into(),
        );
        crate::BcuMeta {
            claimed: baml_base::ClaimedIdentity::default(),
            compiler_version: "test".to_owned(),
            dependencies: diamond().dependencies,
            rows,
        }
    }

    #[test]
    fn an_interface_s_slots_follow_its_table_and_not_the_order_they_were_issued_in() {
        let arranged = interface().in_deterministic_form();
        assert_eq!(
            arranged.dependencies,
            diamond().finish().unwrap().dependencies
        );
        let thrown: Vec<String> = arranged.rows.throw_sets.direct[&Name::new("run")]
            .iter()
            .map(|ty| match ty {
                baml_type::Ty::Class(name, _) => format!("{}.{}", name.key().0, name.name()),
                other => panic!("a class was thrown, not {other:?}"),
            })
            .collect();
        assert_eq!(thrown, ["2.Denied", "4.Refused"]);
        assert_eq!(arranged.clone().in_deterministic_form(), arranged);
    }

    #[test]
    fn bytes_that_are_not_in_deterministic_form_are_not_an_interface() {
        let stored = borsh::to_vec(&interface()).unwrap();
        let refused = borsh::from_slice::<crate::BcuMeta>(&stored).unwrap_err();
        assert!(
            refused.to_string().contains("not in deterministic form"),
            "{refused}"
        );

        let arranged = interface().in_deterministic_form();
        let stored = borsh::to_vec(&arranged).unwrap();
        assert_eq!(
            borsh::from_slice::<crate::BcuMeta>(&stored).unwrap(),
            arranged
        );
    }

    #[test]
    fn tables_with_a_dependency_no_edge_leads_to_are_not_finished() {
        let mut tables = diamond();
        tables.dependencies.add_package([9; 32]);
        let refused = tables.finish().unwrap_err();
        assert!(
            refused.to_string().contains("not in deterministic form"),
            "{refused}"
        );
    }

    #[test]
    fn bytes_that_are_not_in_deterministic_form_are_not_a_module() {
        let stored = borsh::to_vec(&tables()).unwrap();
        let refused = borsh::from_slice::<BcuModule>(&stored).unwrap_err();
        assert!(
            refused.to_string().contains("not in deterministic form"),
            "{refused}"
        );

        let module = tables().finish().unwrap();
        let stored = borsh::to_vec(&module).unwrap();
        assert_eq!(borsh::from_slice::<BcuModule>(&stored).unwrap(), module);
    }
}
