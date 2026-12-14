//! The deterministic form of a `.bcu` module.
//!
//! # Why
//!
//! A module's bytes are shared: a build cache stores them under a key made of
//! the build's inputs, and anyone may be handed them in place of building.
//! That is sound only if every build of the same inputs produces the same
//! bytes. Lowering alone does not: it numbers a module's dependencies and
//! imports as it first meets them, and writes a union's members in the
//! compiler's own order for types, which follows the order the session
//! created its source roots in. None of that is a property of the package.
//!
//! The deterministic form is the one arrangement a stored module is given. Two sets
//! of [`BcuModuleTables`] that name the same things, however they were
//! numbered, [`finish`](BcuModuleTables::finish) to equal [`BcuModule`]s with
//! equal bytes.
//!
//! # What it is not
//!
//! The form is **a** deterministic arrangement of a stored module, so that
//! equal content gives equal bytes. It is a property of the artifact and of
//! nothing else. It is deliberately not called canonical.
//!
//! It is **not** the type system's normal form, and it carries no meaning:
//!
//! - **A union's member order here is arbitrary.** It is not the order of
//!   heads a runtime assigns, and not an order any package may rely on
//!   (builtins first, one package by local name, a dependency before its
//!   dependent, otherwise unknown). It disagrees with that order: a package's
//!   own types sort before its dependencies', and direct dependencies before
//!   the language's packages. Nothing may read meaning into it, and a
//!   consumer that needs normal order sorts in its own id space, as the
//!   linker does after relocation.
//! - **It decides nothing about which members a union has.** Flattening,
//!   absorbing a subtype, removing duplicates and collapsing a complete enum
//!   are the compiler's work, done by `baml_type`'s normalization before a
//!   type is lowered. That work does not depend on the session. The order it
//!   leaves the members in does, because it sorts by session-local ids, and
//!   that order is the only thing this module replaces.
//! - **Ids and slots are names, not ranks.** That one import's id is below
//!   another's says nothing about the two.
//!
//! Two types are equal when the type system says so, never because their
//! stored forms are.
//!
//! # What it is
//!
//! A module is in deterministic form when all of these hold:
//!
//! 1. **Dependencies** are in the order of their [`Locator`]s' Borsh
//!    encoding: direct edges by edge name and then digest, then the
//!    language's packages, then transitive dependencies by digest. A
//!    [`DepSlot`] is a position in this table.
//! 2. **Imported types** and **imported globals** are each in the order of
//!    their wire names: dependency slot, then namespace, then name.
//! 3. **Imported functions** are in the order of their [`FuncKey`]s' Borsh
//!    encoding, taken once the types a key names hold their final ids.
//! 4. **A union's members**, everywhere a type appears, are in the type
//!    family's derived `Ord` over those final ids. This is a deterministic
//!    order and no more; see above.
//!
//! Each rule depends on the ones before it, which is the order
//! [`finish`](BcuModuleTables::finish) works in.
//!
//! # What it leaves alone
//!
//! The deterministic form reorders only what lowering numbers by encounter. The rest
//! of a module must already be a function of the package, and is not checked
//! here:
//!
//! - **Local types, globals and functions** keep their positions. Their order
//!   is the package's own: its files in path order, and each file's items in
//!   source order.
//! - **The file table**, impl rules and the global initializer order keep the
//!   order lowering gave them.
//!
//! So the form is necessary for a module's bytes to be deterministic,
//! and it is not the whole of it: the compiler's inputs have to be ordered
//! too, as `ProjectDatabase` orders a root's files and edges.
//!
//! # Where it is enforced
//!
//! [`BcuModuleTables::finish`] is the only way to make a [`BcuModule`] from
//! tables, and decoding a [`BcuModule`] refuses bytes that break a rule
//! above. A new field that holds a
//! [`DepSlot`], an id or a type has to be visited by `finish`, or it keeps
//! its old numbering; `MirVisitorMut` reaches everything inside a definition.
//!
//! [`Locator`]: baml_type::wire::Locator

use std::ops::ControlFlow;

use baml_type::wire::DepSlot;
use borsh::BorshSerialize;

use crate::{
    BcuModule, BcuModuleTables, FuncId, FuncKey, GlobalId, TypeDefId,
    ids::{Id, SymbolTable, WireRef},
    mir::{FuncUse, GlobalUse, MirVisitor, MirVisitorMut, RealizedTy, RuntimeTy, TyTemplate},
};

impl BcuModuleTables {
    /// The module of these tables: the same dependencies, imports and code,
    /// in [deterministic form](crate::deterministic).
    ///
    /// Renumbers every dependency slot, type id, global id and function id
    /// that an import's move changes, and re-sorts every union. It changes
    /// what things are called, never what the module means.
    ///
    /// # Panics
    ///
    /// Panics if a slot or id is out of bounds. Tables from an untrusted
    /// source are checked with [`Self::validate`] first.
    pub fn finish(mut self) -> BcuModule {
        self.arrange();
        BcuModule::from_arranged(self)
    }

    fn arrange(&mut self) {
        // Dependencies first: a wire name holds a slot, so the imports'
        // order depends on the slots'.
        let slots = self.arrange_dependencies();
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

        // Functions last: an imported function's key holds type and global
        // ids and unions, which are final only now.
        let funcs = reorder_imports(&mut self.funcs, |import| encoded(import));
        self.visit_all(&mut RenumberFuncs(&funcs));
        for (func, _) in &mut self.global_init_order {
            *func = funcs[func.as_usize()];
        }
        for func in self.init_func.iter_mut().chain(&mut self.test_init) {
            *func = funcs[func.as_usize()];
        }
    }

    /// Orders the dependency table by locator and answers where each slot
    /// went.
    fn arrange_dependencies(&mut self) -> SlotMap {
        let order = sorted_positions(&self.dependencies, encoded);
        let mut new_index = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            new_index[old] = new;
        }
        let mut old: Vec<_> = std::mem::take(&mut self.dependencies)
            .into_iter()
            .map(Some)
            .collect();
        self.dependencies = order
            .iter()
            .map(|&index| old[index].take().expect("an order names each index once"))
            .collect();
        SlotMap(new_index)
    }

    /// Which rule of the [deterministic form](crate::deterministic) these tables
    /// break, or `None` when they are in that form.
    pub(crate) fn arrangement_fault(&self) -> Option<&'static str> {
        if !self.dependencies.is_sorted_by_key(encoded) {
            return Some("its dependencies are not in locator order");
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
        if !self.funcs.imports().is_sorted_by_key(encoded) {
            return Some("its imported functions are not in key order");
        }
        let mut unions = UnsortedUnion;
        let walk = (|| {
            for type_def in self.type_defs.locals() {
                unions.visit_local_type_def(type_def)?;
            }
            for global in self.globals.locals() {
                unions.visit_local_global(global)?;
            }
            for func in self.funcs.locals() {
                unions.visit_local_func(func)?;
            }
            for key in self.funcs.imports() {
                unions.visit_func_key(key)?;
            }
            for rule in &self.impl_rules {
                unions.visit_impl_rule(rule)?;
            }
            ControlFlow::Continue(())
        })();
        walk.is_break()
            .then_some("a union's members are not in order")
    }

    /// Walks everything in the module that holds an id or a type.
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

/// Where each dependency slot went. `SELF` stays where it is.
struct SlotMap(Vec<usize>);

impl SlotMap {
    fn remap(&self, slot: DepSlot) -> DepSlot {
        slot.dependency_index()
            .map_or(slot, |index| DepSlot::of_dependency_index(self.0[index]))
    }
}

/// The Borsh bytes of `value`: a total order for a wire type that declares
/// none, and one that depends on nothing but the value.
fn encoded<T: BorshSerialize>(value: &T) -> Vec<u8> {
    borsh::to_vec(value).expect("writing to memory does not fail")
}

/// The positions of `items` in the order of their keys.
fn sorted_positions<T, K: Ord>(items: &[T], key: impl Fn(&T) -> K) -> Vec<usize> {
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_cached_key(|&index| key(&items[index]));
    order
}

/// Rewrites each import of `table` with `rewrite`, orders the imports by the
/// key it answers, and returns the new id of every id of the table. A local
/// keeps its id.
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

/// For one member of the type family: a function that sorts every union in a
/// type, innermost first, in the type's own order, and one that says whether
/// they all are.
macro_rules! unions {
    ($sort:ident, $sorted:ident, $Ty:ident) => {
        fn $sort(ty: &$Ty) -> $Ty {
            let mut ty = ty.map_children(&mut $sort);
            if let $Ty::Union(members) = &mut ty {
                members.sort();
            }
            ty
        }

        fn $sorted(ty: &$Ty) -> bool {
            let mut sorted = match ty {
                $Ty::Union(members) => members.is_sorted(),
                _ => true,
            };
            ty.visit_children(&mut |child| sorted = sorted && $sorted(child));
            sorted
        }
    };
}
unions!(sort_runtime_unions, runtime_unions_sorted, RuntimeTy);
unions!(sort_realized_unions, realized_unions_sorted, RealizedTy);
unions!(sort_template_unions, template_unions_sorted, TyTemplate);

/// Stops at the first type that holds a union out of order.
struct UnsortedUnion;

fn stop_unless(sorted: bool) -> ControlFlow<()> {
    if sorted {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(())
    }
}

impl MirVisitor<'_, ()> for UnsortedUnion {
    fn visit_runtime_ty(&mut self, ty: &RuntimeTy) -> ControlFlow<()> {
        stop_unless(runtime_unions_sorted(ty))
    }

    fn visit_realized_ty(&mut self, ty: &RealizedTy) -> ControlFlow<()> {
        stop_unless(realized_unions_sorted(ty))
    }

    fn visit_template(&mut self, ty: &TyTemplate) -> ControlFlow<()> {
        stop_unless(template_unions_sorted(ty))
    }
}

/// Moves every slot, type id and global id to its final number, and
/// sorts each union once its members hold theirs.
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
        *ty = sort_runtime_unions(ty);
    }

    fn visit_realized_ty(&mut self, ty: &mut RealizedTy) {
        ty.visit_heads_mut(&mut |head| self.visit_type_def(head));
        *ty = sort_realized_unions(ty);
    }

    fn visit_template(&mut self, ty: &mut TyTemplate) {
        ty.visit_heads_mut(&mut |head| self.visit_type_def(head));
        *ty = sort_template_unions(ty);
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

/// Moves every function id to its final number.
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
        wire::{DepSlot, Locator},
    };

    use crate::{BcuModule, BcuModuleTables, FuncKey, TypeDefRef, ids::SymbolTable};

    fn import(dependency: usize, name: &str) -> WireName {
        WireName::qualified(
            DepSlot::of_dependency_index(dependency),
            Vec::new(),
            Name::new(name),
        )
    }

    /// Two dependencies and what a lowering imported from them, in the order
    /// it happened to meet them: the later locator first, and names unsorted.
    fn tables() -> BcuModuleTables {
        BcuModuleTables {
            meta_digest: [7; 32],
            compiler_version: "test".to_owned(),
            dependencies: vec![
                Locator::Transitive { digest: [2; 32] },
                Locator::Transitive { digest: [1; 32] },
            ],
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
        let module = tables().finish();
        assert_eq!(
            module.dependencies,
            [
                Locator::Transitive { digest: [1; 32] },
                Locator::Transitive { digest: [2; 32] },
            ]
        );
        // The dependency that was slot 1 is slot 0 now, and each import moved
        // with it.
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
        // A module's tables are in deterministic form already.
        assert_eq!(module.clone().into_tables().finish(), module);
    }

    #[test]
    fn the_same_tables_met_in_another_order_are_the_same_module() {
        let mut other = tables();
        other.dependencies.reverse();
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
        assert_eq!(other.finish(), tables().finish());
    }

    #[test]
    fn bytes_that_are_not_in_deterministic_form_are_not_a_module() {
        let stored = borsh::to_vec(&tables()).unwrap();
        let refused = borsh::from_slice::<BcuModule>(&stored).unwrap_err();
        assert!(
            refused.to_string().contains("not in deterministic form"),
            "{refused}"
        );

        let module = tables().finish();
        let stored = borsh::to_vec(&module).unwrap();
        assert_eq!(borsh::from_slice::<BcuModule>(&stored).unwrap(), module);
    }
}
