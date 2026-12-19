use std::sync::{
    Arc, RwLock,
    atomic::{AtomicU64, Ordering},
};

use baml_base::{LangItem, LangPackage};
use baml_type::{ConcreteMediaKind, Name};
use bex_heap::BexHeap;
use bex_vm_types::{
    HeapPtr, Object, ObjectIndex, RootVisitor, TypeHead, Weak,
    types::{
        LocalName, MethodImpl, Package, PackageKind, ProgramImplRule, ProgramPackage,
        RuntimeImplRule,
    },
};
use indexmap::IndexMap;

type DynClassRules = IndexMap<Weak, Vec<Weak>>;

#[derive(Default, Debug)]
pub struct DynDispatchTables {
    impl_rules: RwLock<IndexMap<Weak, DynClassRules>>,
    generation: AtomicU64,
}

impl DynDispatchTables {
    pub fn register_rule(&self, interface: HeapPtr, class: HeapPtr, rule: HeapPtr) {
        self.impl_rules
            .write()
            .expect("dynamic-impl table lock poisoned")
            .entry(Weak::new(interface))
            .or_default()
            .entry(Weak::new(class))
            .or_default()
            .push(Weak::new(rule));
        self.bump_generation();
    }

    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn bump_generation(&self) {
        self.generation.fetch_add(1, Ordering::Release);
    }

    pub fn rules_of(&self, interface: HeapPtr) -> Vec<HeapPtr> {
        self.impl_rules
            .read()
            .expect("dynamic-impl table lock poisoned")
            .get(&Weak::new(interface))
            .into_iter()
            .flat_map(IndexMap::values)
            .flatten()
            .map(|rule| rule.ptr())
            .collect()
    }

    pub fn rules_of_class(&self, interface: HeapPtr, class: HeapPtr) -> Vec<HeapPtr> {
        self.impl_rules
            .read()
            .expect("dynamic-impl table lock poisoned")
            .get(&Weak::new(interface))
            .and_then(|classes| classes.get(&Weak::new(class)))
            .into_iter()
            .flatten()
            .map(|rule| rule.ptr())
            .collect()
    }

    pub fn rules_for_class(&self, class: HeapPtr) -> Vec<HeapPtr> {
        self.impl_rules
            .read()
            .expect("dynamic-impl table lock poisoned")
            .values()
            .filter_map(|classes| classes.get(&Weak::new(class)))
            .flatten()
            .map(|rule| rule.ptr())
            .collect()
    }

    pub fn visit_weak_entries(&self, visitor: &mut dyn RootVisitor) {
        let mut table = self
            .impl_rules
            .write()
            .expect("dynamic-impl table lock poisoned");
        let entries = std::mem::take(&mut *table);
        for (mut interface, classes) in entries {
            if !interface.visit(visitor) {
                continue;
            }
            for (mut class, mut rules) in classes {
                if !class.visit(visitor) {
                    continue;
                }
                rules.retain_mut(|rule| {
                    let rule_live = rule.visit(visitor);
                    debug_assert!(rule_live, "a witness rule outlived by its class");
                    rule_live
                });
                if !rules.is_empty() {
                    table
                        .entry(interface)
                        .or_default()
                        .entry(class)
                        .or_default()
                        .extend(rules);
                }
            }
        }
    }

    #[cfg(test)]
    pub fn rule_count(&self) -> usize {
        self.impl_rules
            .read()
            .expect("dynamic-impl table lock poisoned")
            .values()
            .flat_map(IndexMap::values)
            .map(Vec::len)
            .sum()
    }
}

#[derive(Clone, Debug)]
pub struct DynDispatchRoot {
    pub tables: Arc<DynDispatchTables>,
}

impl DynDispatchRoot {
    pub fn new(tables: Arc<DynDispatchTables>) -> Self {
        Self { tables }
    }
}

impl bex_vm_types::RootHaver for DynDispatchRoot {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self { tables } = self;
        tables.visit_weak_entries(visitor);
    }
}

struct PackageSlots {
    package_slot: usize,
    impl_rule_slots: IndexMap<ObjectIndex, Vec<usize>>,
}

fn placeholder() -> Object {
    Object::ImplRule(Box::new(RuntimeImplRule {
        interface_head: HeapPtr::null(),
        for_ty_pattern: bex_vm_types::TyTemplate::TypeArgRef(0),
        generic_param_bounds: Vec::new(),
        interface_args: Vec::new(),
        interface_assoc: Vec::new(),
        methods: IndexMap::new(),
        field_links: Box::default(),
    }))
}

fn reserve_package_slots(
    compile_time_objects: &mut Vec<Object>,
    packages: &[ProgramPackage],
) -> Vec<PackageSlots> {
    let mut layout = Vec::with_capacity(packages.len());
    for pkg in packages {
        let mut impl_rule_slots = IndexMap::new();
        for (iface_idx, rules) in &pkg.impl_rules {
            let slots: Vec<usize> = rules
                .iter()
                .map(|_| {
                    let slot = compile_time_objects.len();
                    compile_time_objects.push(placeholder());
                    slot
                })
                .collect();
            impl_rule_slots.insert(*iface_idx, slots);
        }
        let package_slot = compile_time_objects.len();
        compile_time_objects.push(placeholder());
        layout.push(PackageSlots {
            package_slot,
            impl_rule_slots,
        });
    }
    layout
}

#[derive(Default)]
pub struct PackageIndex {
    packages: Vec<HeapPtr>,
    root: HeapPtr,
    lang: [HeapPtr; LangPackage::ALL.len()],
    impl_rules: IndexMap<HeapPtr, Vec<HeapPtr>>,
}

impl PackageIndex {
    pub fn package_at(&self, ordinal: usize) -> Option<HeapPtr> {
        self.packages.get(ordinal).copied()
    }

    pub fn root(&self) -> HeapPtr {
        self.root
    }

    pub fn accessible(&self, name: &Name) -> Option<HeapPtr> {
        if self.root.is_null() {
            return None;
        }
        #[expect(unsafe_code, reason = "deref a compile-time package pointer")]
        let root = (unsafe { self.root.get() }).as_package()?;
        root.accessible(self.root, name)
    }

    pub fn package_ptrs(&self) -> impl Iterator<Item = HeapPtr> + '_ {
        self.packages.iter().copied()
    }

    pub fn lang_package(&self, package: LangPackage) -> Option<HeapPtr> {
        let ptr = self.lang[package as usize];
        (!ptr.is_null()).then_some(ptr)
    }

    pub fn lang_declaration(&self, item: LangItem) -> Option<HeapPtr> {
        let package_ptr = self.lang_package(item.package())?;
        #[expect(unsafe_code, reason = "deref a compile-time package pointer")]
        let package = (unsafe { package_ptr.get() }).as_package()?;
        package.declaration(item.namespace(), item.name())
    }

    pub fn lang_head(&self, item: LangItem) -> Option<TypeHead> {
        let ptr = self.lang_declaration(item)?;
        #[expect(unsafe_code, reason = "deref a compile-time declaration pointer")]
        let tag = match unsafe { ptr.get() } {
            Object::Class(class) => class.type_tag,
            Object::Enum(enm) => enm.type_tag,
            Object::Interface(interface) => interface.type_tag,
            Object::TypeAlias(alias) => alias.type_tag,
            _ => return None,
        };
        Some(TypeHead::new(ptr, tag))
    }

    pub fn impl_rules_of(&self, iface_ptr: HeapPtr) -> &[HeapPtr] {
        self.impl_rules
            .get(&iface_ptr)
            .map_or(&[], |rules| rules.as_slice())
    }
}

fn resolve_members(
    heap: &BexHeap,
    members: &IndexMap<LocalName, ObjectIndex>,
) -> IndexMap<LocalName, HeapPtr> {
    members
        .iter()
        .map(|(ln, idx)| (ln.clone(), heap.compile_time_ptr(idx.into_raw())))
        .collect()
}

fn resolve_impl_rule(heap: &BexHeap, rule: &ProgramImplRule) -> RuntimeImplRule {
    RuntimeImplRule {
        interface_head: heap.compile_time_ptr(rule.interface_head.into_raw()),
        for_ty_pattern: rule.for_ty_pattern.clone(),
        generic_param_bounds: rule.generic_param_bounds.clone(),
        interface_args: rule.interface_args.clone(),
        interface_assoc: rule.interface_assoc.clone(),
        methods: rule
            .methods
            .iter()
            .map(|(n, m)| {
                (
                    n.clone(),
                    MethodImpl {
                        fqn: heap.compile_time_ptr(m.fqn.into_raw()),
                        frame: m.frame.clone(),
                    },
                )
            })
            .collect(),
        field_links: rule.field_links.clone(),
    }
}

fn fill_package_slots(
    heap: &mut BexHeap,
    packages: &[ProgramPackage],
    root: u32,
    layout: &[PackageSlots],
) -> PackageIndex {
    let package_ptrs: Vec<HeapPtr> = layout
        .iter()
        .map(|slots| heap.compile_time_ptr(slots.package_slot))
        .collect();
    let mut index = PackageIndex {
        packages: package_ptrs.clone(),
        root: package_ptrs[root as usize],
        lang: [HeapPtr::null(); LangPackage::ALL.len()],
        impl_rules: IndexMap::new(),
    };
    for (pkg, &ptr) in packages.iter().zip(&package_ptrs) {
        if let PackageKind::Language(language) = pkg.kind {
            debug_assert!(index.lang[language as usize].is_null());
            index.lang[language as usize] = ptr;
        }
    }
    for (pkg, slots) in packages.iter().zip(layout) {
        let mut impl_rules: IndexMap<HeapPtr, Vec<HeapPtr>> = IndexMap::new();
        for (iface_idx, rules) in &pkg.impl_rules {
            let iface_ptr = heap.compile_time_ptr(iface_idx.into_raw());
            let rule_slots = &slots.impl_rule_slots[iface_idx];
            debug_assert_eq!(
                rules.len(),
                rule_slots.len(),
                "impl-rule reserve/fill count mismatch for an interface",
            );
            let mut rule_ptrs = Vec::with_capacity(rules.len());
            for (rule, &slot) in rules.iter().zip(rule_slots) {
                let resolved = resolve_impl_rule(heap, rule);
                heap.set_compile_time_object(slot, Object::ImplRule(Box::new(resolved)));
                rule_ptrs.push(heap.compile_time_ptr(slot));
            }
            index
                .impl_rules
                .entry(iface_ptr)
                .or_default()
                .extend(rule_ptrs.iter().copied());
            impl_rules.insert(iface_ptr, rule_ptrs);
        }
        let package = Package {
            name: pkg.name.clone(),
            kind: pkg.kind,
            edges: pkg
                .edges
                .iter()
                .map(|edge| {
                    (
                        edge.name.clone(),
                        bex_vm_types::types::Edge {
                            target: package_ptrs[edge.target as usize],
                            kind: edge.kind,
                        },
                    )
                })
                .collect(),
            metadata: pkg.metadata.clone(),
            build_id: None,
            classes: resolve_members(heap, &pkg.classes),
            enums: resolve_members(heap, &pkg.enums),
            interfaces: resolve_members(heap, &pkg.interfaces),
            impl_rules,
            type_aliases: resolve_members(heap, &pkg.type_aliases),
            globals: pkg.globals.clone(),
            slots: bex_vm_types::types::Slots::Program {
                base: pkg.slot_base,
            },
            objects: bex_vm_types::types::Objects::Program,
            surface: bex_vm_types::types::ExportSurface::Compiled(pkg.interface_blob.clone()),
            init: pkg
                .init
                .map(|index| heap.compile_time_ptr(index.into_raw())),
            diagnostics: Vec::new(),
        };
        heap.set_compile_time_object(slots.package_slot, Object::Package(Box::new(package)));
        let owner = heap.compile_time_ptr(slots.package_slot);
        for index in pkg
            .classes
            .values()
            .chain(pkg.enums.values())
            .chain(pkg.interfaces.values())
            .chain(pkg.type_aliases.values())
        {
            match heap.compile_time_object_mut(index.into_raw()) {
                Object::Class(class) => class.owner = bex_vm_types::types::Owner::Package(owner),
                Object::Enum(enm) => enm.owner = bex_vm_types::types::Owner::Package(owner),
                Object::Interface(interface) => interface.owner = owner,
                Object::TypeAlias(alias) => alias.owner = owner,
                other => unreachable!(
                    "a package's declaration table names a {:?} object",
                    bex_vm_types::ObjectType::of(other)
                ),
            }
        }
        for index in pkg.objects.clone() {
            if let Object::Function(function) = heap.compile_time_object_mut(index as usize) {
                function.owner = owner;
            }
        }
    }
    index
}

impl crate::BexVm {
    pub fn is_language_package(&self, ptr: HeapPtr) -> bool {
        matches!(
            self.get_object(ptr),
            Object::Package(package) if matches!(package.kind, PackageKind::Language(_))
        )
    }

    pub fn prelude(&self) -> impl Iterator<Item = (Name, HeapPtr)> + '_ {
        let root = self.packages.root();
        let root = (!root.is_null())
            .then(|| self.get_object(root).as_package())
            .flatten();
        root.into_iter().flat_map(|root| {
            root.edges
                .iter()
                .filter(|(_, edge)| self.is_language_package(edge.target))
                .map(|(name, edge)| (name.clone(), edge.target))
        })
    }

    pub fn add_prelude(&self, edges: &mut IndexMap<Name, bex_vm_types::types::Edge>) {
        for (name, target) in self.prelude() {
            let previous = edges.insert(
                name,
                bex_vm_types::types::Edge {
                    target,
                    kind: bex_vm_types::types::EdgeKind::Dependency,
                },
            );
            debug_assert!(
                previous.is_none(),
                "a runtime package's own edges cannot take a prelude name: they are `$`-named \
                 or aliases validated against the reserved names"
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeClass {
    Instant,
    PlainDate,
    PlainDateTime,
}

#[derive(Debug, Default)]
pub struct StdlibHeads {
    time: Vec<(TimeClass, TypeHead)>,
    media: Vec<(ConcreteMediaKind, TypeHead)>,
    json: Option<TypeHead>,
    classes: Vec<(StdlibClass, TypeHead)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StdlibClass {
    PromptRole,
    Prompt,
    InterfaceImplementation,
    WithMeta,
    EnumValue,
    Meta,
    CacheDelimiter,
}

impl StdlibClass {
    const ALL: [Self; 7] = [
        Self::PromptRole,
        Self::Prompt,
        Self::InterfaceImplementation,
        Self::WithMeta,
        Self::EnumValue,
        Self::Meta,
        Self::CacheDelimiter,
    ];

    const fn item(self) -> LangItem {
        match self {
            Self::PromptRole => crate::lang_items::AI_ROLE,
            Self::Prompt => crate::lang_items::AI_PROMPT,
            Self::InterfaceImplementation => crate::lang_items::REFLECT_INTERFACE_IMPLEMENTATION,
            Self::WithMeta => crate::lang_items::REFLECT_WITH_META,
            Self::EnumValue => crate::lang_items::REFLECT_ENUM_VALUE,
            Self::Meta => crate::lang_items::REFLECT_META,
            Self::CacheDelimiter => crate::lang_items::AI_CACHE_DELIMITER,
        }
    }
}

impl StdlibHeads {
    pub fn resolve(packages: &PackageIndex) -> Self {
        let head = |item: LangItem| packages.lang_head(item);
        let time = [
            (TimeClass::Instant, crate::lang_items::BAML_TIME_INSTANT),
            (
                TimeClass::PlainDate,
                crate::lang_items::BAML_TIME_PLAIN_DATE,
            ),
            (
                TimeClass::PlainDateTime,
                crate::lang_items::BAML_TIME_PLAIN_DATE_TIME,
            ),
        ]
        .into_iter()
        .filter_map(|(class, item)| Some((class, head(item)?)))
        .collect();
        let media = ConcreteMediaKind::ALL
            .into_iter()
            .filter_map(|kind| Some((kind, head(kind.wrapper_class())?)))
            .collect();
        let classes = StdlibClass::ALL
            .into_iter()
            .filter_map(|class| Some((class, head(class.item())?)))
            .collect();
        Self {
            time,
            media,
            json: head(crate::lang_items::BAML_JSON_JSON),
            classes,
        }
    }

    pub fn time_class(&self, head: TypeHead) -> Option<TimeClass> {
        self.time
            .iter()
            .find(|(_, h)| *h == head)
            .map(|(class, _)| *class)
    }

    pub fn media_wrapper(&self, kind: ConcreteMediaKind) -> Option<TypeHead> {
        self.media
            .iter()
            .find(|(k, _)| *k == kind)
            .map(|(_, head)| *head)
    }

    pub fn json_alias(&self) -> Option<TypeHead> {
        self.json
    }

    pub fn is_json_alias(&self, head: TypeHead) -> bool {
        self.json == Some(head)
    }

    pub fn is_class(&self, class: StdlibClass, tag: baml_type::typetag::TypeTag) -> bool {
        self.classes
            .iter()
            .any(|(known, head)| *known == class && head.tag() == tag)
    }
}

pub fn all_recursive_type_aliases(
    packages: &PackageIndex,
) -> IndexMap<baml_type::TaggedTypeName, bex_vm_types::RealizedTy> {
    let mut out = IndexMap::new();
    for pkg_ptr in packages.package_ptrs() {
        #[expect(unsafe_code, reason = "deref a compile-time package pointer")]
        let object = unsafe { pkg_ptr.get() };
        let Some(package) = object.as_package() else {
            continue;
        };
        let pkg_name = &package.name;
        for (local, alias_ptr) in &package.type_aliases {
            #[expect(unsafe_code, reason = "deref a compile-time alias pointer")]
            let alias_object = unsafe { alias_ptr.get() };
            let Object::TypeAlias(alias) = alias_object else {
                continue;
            };
            let qtn = baml_type::TypeName::new(
                pkg_name.clone(),
                local.namespace.clone(),
                local.name.clone(),
            );
            out.insert(
                baml_type::TaggedTypeName::new(
                    alias.type_tag,
                    baml_type::DeclarationName::Declared(qtn),
                ),
                alias.definition.clone(),
            );
        }
    }
    out
}

pub fn build_heap_with_packages(
    mut compile_time_objects: Vec<Object>,
    packages: &[ProgramPackage],
    root: u32,
    gc: bex_heap::gc_policy::GcSettings,
) -> (Arc<BexHeap>, PackageIndex) {
    let layout = reserve_package_slots(&mut compile_time_objects, packages);
    let mut heap = BexHeap::build_unsealed_default_with_gc(compile_time_objects, gc);
    let index = fill_package_slots(&mut heap, packages, root, &layout);
    heap.bind_type_heads();
    heap.assert_switch_tables_dispatch();
    (heap.seal(), index)
}

#[cfg(test)]
mod tests {
    use bex_heap::Tlab;
    use bex_vm_types::{ForwardRoots, RootHaverExt, types::Object};

    use super::*;

    fn empty_rule(interface: HeapPtr, class: bex_vm_types::TypeHead) -> RuntimeImplRule {
        RuntimeImplRule {
            interface_head: interface,
            for_ty_pattern: bex_vm_types::TyTemplate::Class(class, Box::new([])),
            generic_param_bounds: Vec::new(),
            interface_args: Vec::new(),
            interface_assoc: Vec::new(),
            methods: IndexMap::new(),
            field_links: Box::default(),
        }
    }

    fn register_witnesses(
        heap: &Arc<BexHeap>,
        tables: &DynDispatchTables,
        interface: HeapPtr,
        n: u64,
    ) -> (Tlab, Vec<HeapPtr>) {
        let mut tlab = Tlab::new(Arc::clone(heap));
        let mut owners = Vec::new();
        for index in 0..n {
            let owner = tlab.alloc_string(format!("runtime class {index}"));
            let head =
                bex_vm_types::TypeHead::new(owner, baml_type::typetag::TypeTag::fresh_dynamic());
            let rule = tlab.alloc(Object::ImplRule(Box::new(empty_rule(interface, head))));
            tables.register_rule(interface, owner, rule);
            owners.push(owner);
        }
        (tlab, owners)
    }

    #[test]
    fn a_class_finds_only_its_own_witnesses() {
        let heap = BexHeap::new(vec![Object::String(bex_str::BexStr::from(
            "static interface",
        ))]);
        let interface = heap.compile_time_ptr(0);
        let tables = DynDispatchTables::default();
        let (_tlab, owners) = register_witnesses(&heap, &tables, interface, 1000);

        assert_eq!(tables.rules_of(interface).len(), 1000);
        for &owner in &owners {
            let rules = tables.rules_of_class(interface, owner);
            assert_eq!(rules.len(), 1);
            assert_eq!(rules, tables.rules_for_class(owner));
        }
        assert!(tables.rules_of_class(interface, interface).is_empty());
    }

    #[test]
    fn dynamic_dispatch_entries_are_forwarded_then_swept_with_owners() {
        let heap = BexHeap::new(vec![Object::String(bex_str::BexStr::from(
            "static interface",
        ))]);
        let interface = heap.compile_time_ptr(0);
        let tables = Arc::new(DynDispatchTables::default());
        let mut hook = DynDispatchRoot::new(Arc::clone(&tables));
        let (mut tlab, owners) = register_witnesses(&heap, &tables, interface, 128);

        let mut live: Vec<_> = owners.iter().step_by(2).copied().collect();
        live.extend(tables.rules_of(interface).into_iter().step_by(2));
        #[expect(unsafe_code, reason = "standalone stop-the-world GC test")]
        let (_stats, _remapped, forwarding) = unsafe { heap.collect_garbage(&live) };
        hook.forward_roots(&mut ForwardRoots::new(&forwarding, &*heap));
        assert_eq!(
            tables.rule_count(),
            64,
            "dead owners must sweep their rules"
        );
        let forwarded_owner = forwarding
            .get(owners[0])
            .expect("live owner must be forwarded");
        assert!(
            !tables.rules_for_class(forwarded_owner).is_empty(),
            "live owner pointers must follow relocation"
        );
        assert_eq!(
            tables.rules_of_class(interface, forwarded_owner),
            tables.rules_for_class(forwarded_owner),
            "the per-class index must follow relocation too"
        );
        for rule in tables.rules_of(interface) {
            #[expect(unsafe_code, reason = "reading a just-forwarded pointer")]
            let obj = unsafe { rule.get() };
            assert!(
                matches!(obj, Object::ImplRule(_)),
                "rule pointers must follow relocation"
            );
        }

        tlab.invalidate();
        #[expect(unsafe_code, reason = "standalone stop-the-world GC test")]
        let (_stats, _remapped, forwarding) = unsafe { heap.collect_garbage(&[]) };
        hook.forward_roots(&mut ForwardRoots::new(&forwarding, &*heap));
        assert_eq!(
            tables.rule_count(),
            0,
            "dropping the last runtime class/witness reachability must sweep every rule"
        );
    }
}
