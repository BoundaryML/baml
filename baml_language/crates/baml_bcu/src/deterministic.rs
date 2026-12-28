//! The deterministic form of a `.bcu` module.
//!
//! # Why
//!
//! A module's bytes are shared: a build cache stores them under a key made of
//! the build's inputs, and anyone may be handed them in place of building.
//! That is sound only if every build of the same inputs produces the same
//! bytes. Lowering alone does not: it numbers a module's dependencies and
//! imports as it first meets them, which is not a property of the package.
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
//! - **It never touches a type.** A union's members stay in the order the
//!   compiler wrote them: the order the program declared them in, or, for a
//!   union the checker normalized, the order of the package being compiled
//!   (`written_package_order` in `baml_compiler2_hir`). The declared order
//!   has meaning: schema-aligned parsing reads it, and reflection and
//!   telemetry show it. Renumbering changes the ids a type holds and
//!   nothing else about it.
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
//! 1. **Dependencies** are the breadth-first numbering of their own edge
//!    lists ([`Dependencies::arrangement_fault`]): the language's packages,
//!    then every other package in the order a walk from this one meets it,
//!    following each slot's edges by name. Each slot's edges are sorted by
//!    name. A [`DepSlot`] is a position in this table. The order uses only
//!    how a package is reached, never its interface digest, so two packages
//!    with one interface still have one order.
//! 2. **Imported types** and **imported globals** are each in the order of
//!    their wire names: dependency slot, then namespace, then name.
//! 3. **Imported functions** are in the order of their [`FuncKey`]s' Borsh
//!    encoding, taken once the types a key names hold their final ids.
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
//! - **Every type** keeps its shape, and a union its members' order.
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
//! [`Dependencies::arrangement_fault`]: baml_type::wire::Dependencies::arrangement_fault

use baml_type::wire::DepSlot;
use borsh::BorshSerialize;

use crate::{
    BcuMeta, BcuModule, BcuModuleTables, FuncId, FuncKey, GlobalId, NotDeterministic, TypeDefId,
    ids::{Id, SymbolTable, WireRef},
    mir::{FuncUse, GlobalUse, MirVisitorMut, RealizedTy, RuntimeTy, TyTemplate},
};

impl BcuModuleTables {
    /// The module of these tables: the same dependencies, imports and code,
    /// in [deterministic form](crate::deterministic).
    ///
    /// Renumbers every dependency slot, type id, global id and function id
    /// that an import's move changes. It changes what things are called,
    /// never what the module means, and no type's shape.
    ///
    /// # Errors
    ///
    /// When the tables have no deterministic form: the dependency table has
    /// an entry no edge leads to, or an edge that leads to no package. A
    /// module that its own decoder would refuse is never made.
    ///
    /// # Panics
    ///
    /// Panics if a slot or id is out of bounds. Tables from an untrusted
    /// source are checked with [`Self::validate`] first.
    pub fn finish(mut self) -> Result<BcuModule, NotDeterministic> {
        self.arrange();
        BcuModule::from_arranged(self)
    }

    fn arrange(&mut self) {
        // Dependencies first: a wire name holds a slot, so the imports'
        // order depends on the slots'.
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

        // Functions last: an imported function's key holds type and global
        // ids, which are final only now.
        let funcs = reorder_imports(&mut self.funcs, |import| encoded(import));
        self.visit_all(&mut RenumberFuncs(&funcs));
        for (func, _) in &mut self.global_init_order {
            *func = funcs[func.as_usize()];
        }
        for func in self.init_func.iter_mut().chain(&mut self.test_init) {
            *func = funcs[func.as_usize()];
        }
    }

    /// Which rule of the [deterministic form](crate::deterministic) these tables
    /// break, or `None` when they are in that form.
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

impl BcuMeta {
    /// This interface with its dependency table in rule 1's order, and every
    /// row's slots renumbered to match.
    ///
    /// An exporter issues a slot the first time a row names a package. That
    /// follows the order the rows are walked in, and a set of types is walked
    /// in the session's order. This is the same arrangement a module gets,
    /// so the table is a function of what the rows name and how it is
    /// reached.
    #[must_use]
    pub fn in_deterministic_form(mut self) -> BcuMeta {
        let slots = SlotMap(self.dependencies.arrange());
        self.rows = self
            .rows
            .try_map_heads::<_, std::convert::Infallible>(&mut |name| {
                Ok(name.map_key(|slot| slots.remap(*slot)))
            })
            .unwrap_or_else(|never| match never {});
        if !self.inline_mir.is_empty() {
            canonicalize_inline_mir(&mut self.inline_mir, &mut self.rows, &slots);
        }
        self
    }
}

/// Canonicalize `inline_mir` tables and body order so `BcuMeta::payload_digest`
/// is independent of lowering/discovery order.
fn canonicalize_inline_mir(
    section: &mut crate::meta::InlineMirSection,
    rows: &mut crate::meta::PackageInterface<baml_type::WireName>,
    slots: &SlotMap,
) {
    use crate::{
        ids::{BcuFileId, FuncId, GlobalId, TypeDefId},
        meta::{ExportedType, InlineBodyId},
    };

    // 1. Remap DepSlots on files, type_defs, globals, and funcs.
    for (_, slot) in &mut section.foreign_file_owners {
        *slot = slots.remap(*slot);
    }
    for td in &mut section.type_defs {
        td.0 = td.0.map_key(|s| slots.remap(*s));
    }
    for g in &mut section.globals {
        g.0 = g.0.map_key(|s| slots.remap(*s));
    }

    // 2. Canonicalize files by (owner_dep_slot, path).
    let file_count = section.files.len();
    let mut file_owners: Vec<DepSlot> = vec![DepSlot::SELF; file_count];
    for &(fid, slot) in &section.foreign_file_owners {
        if let Some(entry) = file_owners.get_mut(fid.as_usize()) {
            *entry = slot;
        }
    }
    let mut file_order: Vec<usize> = (0..file_count).collect();
    file_order.sort_by(|&a, &b| {
        file_owners[a]
            .0
            .cmp(&file_owners[b].0)
            .then_with(|| section.files[a].cmp(&section.files[b]))
    });
    let mut file_remap: Vec<BcuFileId> = vec![BcuFileId::new(0); file_count];
    let old_files = std::mem::take(&mut section.files);
    let old_line_starts = std::mem::take(&mut section.file_line_starts);
    section.foreign_file_owners.clear();
    for (new_idx, &old_idx) in file_order.iter().enumerate() {
        let new_id = BcuFileId::new(u32::try_from(new_idx).expect("file index fits u32"));
        file_remap[old_idx] = new_id;
        section.files.push(old_files[old_idx].clone());
        if let Some(ls) = old_line_starts.get(old_idx) {
            section.file_line_starts.push(ls.clone());
        }
        let owner = file_owners[old_idx];
        if !owner.is_self() {
            section.foreign_file_owners.push((new_id, owner));
        }
    }

    // 3. Canonicalize type_defs and globals by WireName.
    let type_remap = sort_vec_by_key(&mut section.type_defs, |t| t.0.clone(), TypeDefId::new);
    let global_remap = sort_vec_by_key(&mut section.globals, |g| g.0.clone(), GlobalId::new);

    // 4. Remap DepSlots, files, types, globals in funcs and bodies.
    let mut renumber = InlineRenumber {
        slots,
        files: &file_remap,
        types: &type_remap,
        globals: &global_remap,
    };
    for key in &mut section.funcs {
        renumber.visit_func_key(key);
    }
    for body in &mut section.bodies {
        renumber.visit_function(body);
    }

    // 5. Canonicalize funcs by Borsh-encoded FuncKey and renumber FuncIds in bodies.
    let func_remap = sort_vec_by_key(&mut section.funcs, encoded, FuncId::new);
    let mut renumber_funcs = RenumberFuncs(&func_remap);
    for body in &mut section.bodies {
        renumber_funcs.visit_function(body);
    }

    // 6. Canonicalize bodies in deterministic row order (rows.functions then rows.types class methods).
    let old_bodies = std::mem::take(&mut section.bodies);
    let mut body_remap: Vec<Option<InlineBodyId>> = vec![None; old_bodies.len()];
    let mut next_body = |old: InlineBodyId| -> InlineBodyId {
        if let Some(mapped) = body_remap[old.as_usize()] {
            return mapped;
        }
        let new_id =
            InlineBodyId::new(u32::try_from(section.bodies.len()).expect("bodies fit u32"));
        section.bodies.push(old_bodies[old.as_usize()].clone());
        body_remap[old.as_usize()] = Some(new_id);
        new_id
    };
    for funcs in rows.functions.values_mut() {
        for func in funcs.values_mut() {
            if let Some(inline) = &mut func.inline {
                inline.body = next_body(inline.body);
            }
        }
    }
    for types in rows.types.values_mut() {
        for ty in types.values_mut() {
            if let ExportedType::Class { methods, .. } = ty {
                for m in methods {
                    if let Some(inline) = &mut m.inline {
                        inline.body = next_body(inline.body);
                    }
                }
            }
        }
    }
}

/// Sorts `items` by `key` and returns `old_idx -> new_id`.
fn sort_vec_by_key<T, K: Ord, I: Copy>(
    items: &mut Vec<T>,
    mut key: impl FnMut(&T) -> K,
    make_id: impl Fn(u32) -> I,
) -> Vec<I> {
    let mut keyed: Vec<(K, usize, T)> = std::mem::take(items)
        .into_iter()
        .enumerate()
        .map(|(old, item)| (key(&item), old, item))
        .collect();
    keyed.sort_by(|(a, _, _), (b, _, _)| a.cmp(b));
    let mut remap: Vec<I> = (0..keyed.len())
        .map(|i| make_id(u32::try_from(i).expect("table ids fit u32")))
        .collect();
    for (new, (_, old, item)) in keyed.into_iter().enumerate() {
        remap[old] = make_id(u32::try_from(new).expect("table ids fit u32"));
        items.push(item);
    }
    remap
}

struct InlineRenumber<'a> {
    slots: &'a SlotMap,
    files: &'a [crate::ids::BcuFileId],
    types: &'a [TypeDefId],
    globals: &'a [GlobalId],
}

impl MirVisitorMut for InlineRenumber<'_> {
    fn visit_file(&mut self, id: &mut crate::ids::BcuFileId) {
        *id = self.files[id.as_usize()];
    }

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

    fn visit_rvalue(&mut self, rvalue: &mut crate::mir::Rvalue) {
        if let crate::mir::Rvalue::PackageConst(slot) = rvalue {
            *slot = self.slots.remap(*slot);
        }
        self.super_rvalue(rvalue);
    }

    fn visit_func_key(&mut self, key: &mut FuncKey) {
        match key {
            FuncKey::Free(name) => *name = name.map_key(|slot| self.slots.remap(*slot)),
            FuncKey::ImplMethod { slot, .. } => *slot = self.slots.remap(*slot),
            FuncKey::Method { .. }
            | FuncKey::InterfaceDefault { .. }
            | FuncKey::DefaultImplMethod { .. }
            | FuncKey::GlobalInit(_)
            | FuncKey::PackageInit
            | FuncKey::TestInit
            | FuncKey::TagThunk { .. } => {}
        }
        self.super_func_key(key);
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

/// Moves every slot, type id and global id to its final number.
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

    fn visit_rvalue(&mut self, rvalue: &mut crate::mir::Rvalue) {
        if let crate::mir::Rvalue::PackageConst(slot) = rvalue {
            *slot = self.slots.remap(*slot);
        }
        self.super_rvalue(rvalue);
    }

    fn visit_func_key(&mut self, key: &mut FuncKey) {
        match key {
            FuncKey::Free(name) => *name = name.map_key(|slot| self.slots.remap(*slot)),
            FuncKey::ImplMethod { slot, .. } => *slot = self.slots.remap(*slot),
            FuncKey::Method { .. }
            | FuncKey::InterfaceDefault { .. }
            | FuncKey::DefaultImplMethod { .. }
            | FuncKey::GlobalInit(_)
            | FuncKey::PackageInit
            | FuncKey::TestInit
            | FuncKey::TagThunk { .. } => {}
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
        wire::{DepSlot, Dependencies},
    };

    use crate::{BcuModule, BcuModuleTables, FuncKey, TypeDefRef, ids::SymbolTable};

    /// A table whose entries are each reached by one edge of the artifact's
    /// own package, in the order given.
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

    /// Two dependencies and what a lowering imported from them, in the order
    /// it happened to meet them: the later edge first, and names unsorted.
    /// The two have one interface digest, so only their edges tell them apart.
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

    /// `app` reaches `net` through `http` and through `auth`, and `http`
    /// through its own edge: a transitive entry listed before what it is
    /// reached through, with a language package last.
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
        // Its least path is `auth.sockets`; both edges are kept, each on the
        // slot its start moved to.
        let net = expected.add_via(auth, Name::new("sockets"), [1; 32]);
        expected.link(http, Name::new("net"), net);
        assert_eq!(module.dependencies, expected);
    }

    #[test]
    fn a_table_that_is_not_its_own_breadth_first_numbering_is_refused() {
        let arranged = diamond().finish().unwrap().dependencies.clone();
        assert_eq!(arranged.arrangement_fault(), None);
        // The same packages and edges with two entries exchanged.
        let mut exchanged = arranged.clone();
        exchanged.entries.swap(1, 2);
        for edge in &mut exchanged.own {
            edge.to = DepSlot(5 - edge.to.0);
        }
        // An entry no edge leads to.
        let mut unreached = arranged.clone();
        unreached.add_package([8; 32]);
        // A slot's edges out of name order.
        let mut unsorted = arranged.clone();
        unsorted.own.reverse();
        // A language package after a package.
        let mut late = arranged;
        late.entries.rotate_left(1);
        for table in [exchanged, unreached, unsorted, late] {
            assert!(table.arrangement_fault().is_some(), "{table:?}");
        }
    }

    /// An interface whose one throw set names a type of each of `diamond`'s
    /// packages, by the slots `diamond` issued them.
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
            inline_mir: crate::InlineMirSection::default(),
        }
    }

    #[test]
    fn an_interface_s_slots_follow_its_table_and_not_the_order_they_were_issued_in() {
        let arranged = interface().in_deterministic_form();
        assert_eq!(
            arranged.dependencies,
            diamond().finish().unwrap().dependencies
        );
        // `net` was slot 1 and is slot 4; `auth` was slot 3 and is slot 2.
        let thrown: Vec<String> = arranged.rows.throw_sets.direct[&Name::new("run")]
            .iter()
            .map(|ty| match ty {
                baml_type::Ty::Class(name, _) => format!("{}.{}", name.key().0, name.name()),
                other => panic!("a class was thrown, not {other:?}"),
            })
            .collect();
        assert_eq!(thrown, ["2.Denied", "4.Refused"]);
        // Arranged already: nothing moves again.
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
