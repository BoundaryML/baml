//! The loader for runtime-compiled output: one [`EmittedPackage`] grafted
//! onto the heap as a runtime package's image — a fresh `Package.compile`
//! package. The runtime twin of the
//! static linker: the same unit convention read the same way, with pointers
//! where the linker writes image indices and fresh dynamic tags where it
//! assigns image positions.
//!
//! # What binds what
//!
//! A unit names everything foreign by [`DeclKey`]: a dependency SLOT and a
//! declaration PATH. A slot binds to a package object — `SELF` is the
//! package being loaded, a direct edge is the package in its dependency
//! table (an artifact's pins), a prelude name is the
//! host image's package — and a path resolves through the bound package's
//! own tables, kind-directed. Nothing is looked up by a rendered spelling.
//!
//! An interface body has no name in any table. Within its own package it is
//! addressed through the package's slot entry — the tail reaching a body the
//! package pooled. From a dependency, a default body is the function its
//! interface binds, and a provided body is the function in the dependency's
//! cell for its path, exactly as a free function is.
//!
//! # The image
//!
//! The package's object table is the operand space: the unit's and the
//! tail's locals in their order, and one entry per distinct declaration the
//! package imports. An import the image already holds — the unit's own
//! reached from its tail, a prelude class named twice — is that entry, so the
//! table grows by what a load declares and first reaches, never by what it
//! repeats.
//!
//! # Publish once
//!
//! A load builds the package's next image in full — its objects and cells,
//! the declaration and slot tables that index them, its rules, and the
//! tail — and writes it into the package object once, at the end. The tail
//! names the unit's
//! declarations as `SELF` imports, so own resolution reads the image being
//! built, never the package object. A load that fails publishes nothing: the
//! package is exactly what it was, and what the load allocated is garbage.
//!
//! # Allocation and collection
//!
//! Every pointer here is held in plain locals across allocations. That is
//! sound for the same reason it is in the rest of the reflection natives: a
//! native call runs between safepoints, and the collector moves nothing
//! until the VM reaches one.

use std::collections::{HashMap, HashSet, VecDeque};

use baml_linker_types::{
    CompilationUnit, DeclKey, DepSlot, Digest, EmittedPackage, ImportEntry, InitTail, LocalRef,
    Locator, ProgramImplRuleFrag, import_ordinal,
};
use baml_type::typetag::TypeTag;
use bex_heap::{Reservation, TlabHolder};
use bex_vm_types::{
    AtomicValueSlot, BodyKey, ConstValue, DeclPath, FnPath, GlobalIndex, HeapPtr, Object,
    ObjectIndex, ObjectType, TyTemplate, TypeHead,
    bytecode::{SwitchDispatch, SwitchKey},
    head_walk::visit_object_heads_mut,
    relink::{IndexOperand, visit_object_operands},
    stack_effect::StackContext,
    types::{
        ExportSurface, LocalName, MethodImpl, Objects, Owner, Package, PackageKind,
        RuntimeImplRule, Slots, Value,
    },
};
use indexmap::IndexMap;

use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
};

/// Why a compiled unit failed to load into its package.
pub(crate) enum LinkError {
    /// The unit does not fit the package or the dependencies it binds.
    Link(String),
    Internal(VmInternalError),
}

impl LinkError {
    /// The error the loading native returns: a link failure throws
    /// `reflect.errors.InvalidArgument`, since `reflect` does not depend on
    /// `baml`.
    pub(super) fn into_native_error(self, vm: &mut BexVm) -> VmRustFnError {
        match self {
            Self::Link(message) => super::type_kinds::invalid_argument(vm, message),
            Self::Internal(error) => VmRustFnError::InternalError(error),
        }
    }
}

/// How a patch's unit relates to the package it updates.
#[derive(Clone, Copy)]
pub(crate) struct PatchPlan<'a> {
    pub(crate) live: HeapPtr,
    /// Whether the declaration at this path is the live one, unchanged.
    pub(crate) keep: &'a dyn Fn(&DeclPath) -> bool,
}

impl PatchPlan<'_> {
    fn live_package<'v>(&self, vm: &'v BexVm) -> &'v Package {
        let Object::Package(live) = vm.get_object(self.live) else {
            unreachable!("a patch updates a package")
        };
        live
    }
}

/// Whose image a load extends.
#[derive(Clone, Copy)]
pub(crate) enum LoadTarget<'a> {
    /// A fresh `Package.compile` package: its tables start empty, so its
    /// unit imports nothing at `SELF` — the static linker's malformed-unit
    /// rule — and only the tail names the unit just loaded.
    Package,
    /// A new version of a live package (a hot swap patch): what `keep`
    /// says is unchanged binds to the live package's objects.
    Patch(&'a PatchPlan<'a>),
}

/// What a load produced beyond the tables it filled.
pub(crate) struct Loaded {
    /// The package's `$init`, when its tail has one.
    pub(super) init: Option<HeapPtr>,
    /// A patch's commits in execution order: each helper's pointer and the
    /// package slot of the cell it commits into.
    pub(crate) commits: Vec<(HeapPtr, usize)>,
}

/// One initializer a hot swap patch runs: the tail slot of the helper
/// computing the value and the `let` whose cell receives it.
pub(crate) struct Commit<'a> {
    pub(crate) helper: u32,
    pub(crate) target: &'a LocalName,
}

/// Graft `emitted` onto `package_ptr`'s image. The package object already
/// exists (its dependency table is what slots bind through); on return its
/// declaration tables, slot table, object table, rules, and `$init`s hold
/// the output — written once, after the whole load succeeded — and the
/// tail's `$init` is returned for the caller to run.
///
/// # Errors
///
/// A dependency the package cannot bind, an import naming nothing in the
/// bound package, an operand outside the unit, a switch table no hash
/// separates, or a commit into a cell the package does not own: each is a
/// link error, never a dangling reference, and leaves the package untouched.
pub(crate) fn load_package(
    vm: &mut BexVm,
    package_ptr: HeapPtr,
    target: LoadTarget<'_>,
    emitted: &EmittedPackage,
    mount_digests: &[(Digest, HeapPtr)],
    commits: &[Commit<'_>],
) -> Result<Loaded, LinkError> {
    let unit = &emitted.unit;
    if let Some(misplaced) = unit
        .misplaced_object()
        .or_else(|| emitted.tail.as_ref().and_then(InitTail::misplaced_object))
    {
        return Err(link_error(format!(
            "the unit pools a {:?} object at offset {} of `{}`",
            ObjectType::of(misplaced.object),
            misplaced.offset,
            misplaced.bucket
        )));
    }
    // A package's unit imports nothing at `SELF` — the static linker's
    // malformed-unit rule — and only the tail names the unit just loaded.
    if let Some(entry) = unit
        .object_imports
        .iter()
        .chain(&unit.global_imports)
        .find(|entry| entry.key.dep.is_self())
    {
        return Err(link_error(format!(
            "the unit imports `{}` from the package it defines",
            entry.key.path
        )));
    }
    let slots = bind_slots(vm, package_ptr, &unit.dependencies, mount_digests)?;
    let mut image = Image::default();

    let reuse = match target {
        LoadTarget::Patch(plan) => reused_locals(vm, unit, plan),
        LoadTarget::Package => HashMap::new(),
    };
    let Placed {
        locals,
        imports,
        pending,
    } = place_objects(
        vm,
        &mut image,
        package_ptr,
        &slots,
        unit.objects(),
        &unit.object_imports,
        &reuse,
    )?;
    // The unit's own slots — every function and `let` in export order — then
    // one slot per global import that copies a dependency's value.
    let base_slot = image.cells.len();
    let local_count = unit.exports.globals.len();
    image
        .cells
        .extend((0..local_count).map(|_| AtomicValueSlot::new(Value::NULL)));
    let import_slots = place_globals(vm, &mut image, package_ptr, &slots, &unit.global_imports)?;
    let space = Space {
        locals,
        imports,
        local_slots: (base_slot..base_slot + local_count).collect(),
        import_slots,
    };

    // Relocation: every operand and head of every owned object, then the
    // rules the unit declares. The unit's slots are filled once the objects
    // are published, since filling them checks each object's kind.
    let mut functions = relocate_all(vm, &mut image, &space, pending)?;
    slot_unit_functions(vm, &mut image, unit, &space.locals, base_slot)?;
    if let LoadTarget::Patch(plan) = target {
        share_kept_lets(vm, &image, unit, plan, base_slot);
    }
    let type_count = unit.type_object_count();
    for rule in &unit.impl_rules {
        // A rule over a body the live package already has is the live rule:
        // dispatch finds the live body, and its redirect reaches a new one.
        if rule.methods.iter().any(|(_, body)| {
            reuse.contains_key(&(type_count + body.code_offset as usize))
                || matches!(target, LoadTarget::Patch(plan)
                    if patch_replaces_body(vm, plan, unit, body.code_offset))
        }) {
            continue;
        }
        let (interface_ptr, rule_ptr) = load_rule(vm, rule, &space, &image, type_count)?;
        image.add(vm, rule_ptr);
        image
            .impl_rules
            .entry(interface_ptr)
            .or_default()
            .push(rule_ptr);
    }

    let mut slot_table: IndexMap<DeclPath, u32> = IndexMap::new();
    for (path, slot) in &unit.exports.globals {
        let ordinal = u32::try_from(base_slot + *slot as usize)
            .map_err(|_| link_error("the package's slot table outgrew u32".to_string()))?;
        slot_table.insert(path.clone(), ordinal);
    }
    image.declare(vm, unit, &space, &slot_table)?;
    image.globals.extend(slot_table);

    let tail = match &emitted.tail {
        Some(tail) => load_tail(vm, package_ptr, tail, mount_digests, commits, &mut image)?,
        None => {
            if let Some(commit) = commits.first() {
                return Err(link_error(format!(
                    "a commit into `{}` is recorded, but the patch has no tail",
                    commit.target
                )));
            }
            LoadedTail::default()
        }
    };
    let LoadedTail {
        init,
        commits,
        functions: tail_functions,
    } = tail;
    functions.extend(tail_functions);
    verify_operand_stacks(vm, &image, &functions)?;
    publish(vm, package_ptr, image, init);
    Ok(Loaded { init, commits })
}

/// What a tail added to the image beyond its objects and cells.
#[derive(Default)]
struct LoadedTail {
    init: Option<HeapPtr>,
    commits: Vec<(HeapPtr, usize)>,
    /// The tail's functions, for [`verify_operand_stacks`].
    functions: Vec<HeapPtr>,
}

/// Graft a package's tail after its unit: the `let` helpers and `$init`,
/// each in a slot of its own.
fn load_tail(
    vm: &mut BexVm,
    package_ptr: HeapPtr,
    tail: &InitTail,
    mount_digests: &[(Digest, HeapPtr)],
    commits: &[Commit<'_>],
    image: &mut Image,
) -> Result<LoadedTail, LinkError> {
    let slots = bind_slots(vm, package_ptr, &tail.dependencies, mount_digests)?;
    let Placed {
        locals,
        imports,
        pending,
    } = place_objects(
        vm,
        image,
        package_ptr,
        &slots,
        tail.objects.iter(),
        &tail.object_imports,
        &HashMap::new(),
    )?;
    let base_slot = image.cells.len();
    for &object in &tail.slot_objects {
        let local = *locals
            .get(object as usize)
            .ok_or_else(|| link_error(format!("tail slot object {object} is outside the tail")))?;
        image.add_cell(Value::object(image.objects[local]));
    }
    let import_slots = place_globals(vm, image, package_ptr, &slots, &tail.global_imports)?;
    let space = Space {
        locals,
        imports,
        local_slots: (base_slot..base_slot + tail.slot_objects.len()).collect(),
        import_slots,
    };
    let functions = relocate_all(vm, image, &space, pending)?;

    let tail_object = |index: u32| -> Result<HeapPtr, LinkError> {
        space
            .locals
            .get(index as usize)
            .map(|&local| image.objects[local])
            .ok_or_else(|| link_error(format!("tail object {index} is outside the tail")))
    };
    let init = tail.init.map(tail_object).transpose()?;
    let mut bound = Vec::with_capacity(commits.len());
    for commit in commits {
        let helper = tail
            .slot_objects
            .get(commit.helper as usize)
            .copied()
            .ok_or_else(|| {
                link_error(format!(
                    "commit helper slot {} is outside the tail",
                    commit.helper
                ))
            })?;
        let cell = image
            .globals
            .get(&DeclPath::Let(commit.target.clone()))
            .copied()
            .ok_or_else(|| {
                link_error(format!(
                    "a commit into `{}` names no cell the package owns",
                    commit.target
                ))
            })?;
        bound.push((tail_object(helper)?, cell as usize));
    }
    Ok(LoadedTail {
        init,
        commits: bound,
        functions,
    })
}

/// The one write of a load into its package: every table, the cells and
/// objects, the rules, and the tail's `$init`.
fn publish(vm: &mut BexVm, package_ptr: HeapPtr, image: Image, init: Option<HeapPtr>) {
    // SAFETY: a package being loaded is reachable through its pointer, but no
    // reader consults its tables until this write makes the load visible.
    #[expect(unsafe_code, reason = "write a package before its load is visible")]
    let mut metered = unsafe { vm.get_object_mut(package_ptr) };
    let Object::Package(package) = &mut *metered else {
        unreachable!("a graft target is a package")
    };
    let initialized = matches!(
        package.slots,
        Slots::Own {
            initialized: true,
            ..
        }
    );
    package.classes = image.classes;
    package.enums = image.enums;
    package.interfaces = image.interfaces;
    package.type_aliases = image.type_aliases;
    package.impl_rules = image.impl_rules;
    package.globals = image.globals;
    package.slots = Slots::Own {
        cells: image.cells.into_boxed_slice(),
        initialized,
    };
    package.objects = Objects::Own(image.objects.into_boxed_slice());
    package.init = init;
    // The package's rule tables changed in place, under the same pointer
    // every cached resolver answer keys this world by.
    vm.dynamic_dispatch.bump_generation();
}

/// The live object behind each local a patch keeps, by unit-local index.
fn reused_locals(
    vm: &BexVm,
    unit: &CompilationUnit,
    plan: &PatchPlan<'_>,
) -> HashMap<usize, HeapPtr> {
    let live = plan.live_package(vm);
    let mut reuse = HashMap::new();
    for (path, local) in &unit.exports.objects {
        if !(plan.keep)(path) {
            continue;
        }
        let object = match path {
            DeclPath::Class(name) => live.classes.get(name).copied(),
            DeclPath::Enum(name) => live.enums.get(name).copied(),
            DeclPath::Interface(name) => live.interfaces.get(name).copied(),
            DeclPath::TypeAlias(name) => live.type_aliases.get(name).copied(),
            DeclPath::Function(_) | DeclPath::InterfaceBody(_) => live
                .globals
                .get(path)
                .and_then(|&cell| cell_value(vm, live, cell))
                .and_then(|value| value.as_object_ptr()),
            DeclPath::Let(_) => None,
        };
        if let Some(object) = object {
            reuse.insert(unit.local_index(*local), object);
        }
    }
    reuse
}

/// Whether the impl body at `code_offset` is one a patch replaces: its rule
/// stays the live one either way.
fn patch_replaces_body(
    vm: &BexVm,
    plan: &PatchPlan<'_>,
    unit: &CompilationUnit,
    code_offset: u32,
) -> bool {
    let live = plan.live_package(vm);
    unit.exports.objects.iter().any(|(path, local)| {
        matches!(local, LocalRef::Code(offset) if *offset == code_offset)
            && live.globals.contains_key(path)
    })
}

/// A patch never re-runs an unchanged `let`: its cell holds the live value.
fn share_kept_lets(
    vm: &BexVm,
    image: &Image,
    unit: &CompilationUnit,
    plan: &PatchPlan<'_>,
    base_slot: usize,
) {
    let live = plan.live_package(vm);
    for (path, slot) in &unit.exports.globals {
        if !matches!(path, DeclPath::Let(_)) || !(plan.keep)(path) {
            continue;
        }
        if let Some(value) = live
            .globals
            .get(path)
            .and_then(|&cell| cell_value(vm, live, cell))
        {
            image.cells[base_slot + *slot as usize].store(value);
        }
    }
}

fn link_error(message: impl std::fmt::Display) -> LinkError {
    LinkError::Link(format!("runtime link: {message}"))
}

fn live(ptr: HeapPtr) -> Option<HeapPtr> {
    (!ptr.is_null()).then_some(ptr)
}

/// The package's image as this load extends it, and what [`publish`]
/// writes: the object table with each entry's declaration tag beside it
/// (what a head relocates to and a switch table is solved over), the entry
/// each pointer holds, the cells, and the tables that index them — the
/// declarations by kind and item, the slot each `let`, function, and body
/// owns, and the rules by interface. Own resolution reads these, so the tail
/// sees the unit's declarations before either is published.
#[derive(Default)]
struct Image {
    objects: Vec<HeapPtr>,
    tags: Vec<Option<TypeTag>>,
    entry_of: HashMap<HeapPtr, usize>,
    cells: Vec<AtomicValueSlot>,
    classes: IndexMap<LocalName, HeapPtr>,
    enums: IndexMap<LocalName, HeapPtr>,
    interfaces: IndexMap<LocalName, HeapPtr>,
    type_aliases: IndexMap<LocalName, HeapPtr>,
    globals: IndexMap<DeclPath, u32>,
    impl_rules: IndexMap<HeapPtr, Vec<HeapPtr>>,
}

impl Image {
    /// Enter the unit's declarations from its export table: each from the
    /// bucket its path says, of the kind its path says, once — checked
    /// against the slot table the unit's own exports produced.
    fn declare(
        &mut self,
        vm: &BexVm,
        unit: &CompilationUnit,
        space: &Space,
        slots: &IndexMap<DeclPath, u32>,
    ) -> Result<(), LinkError> {
        let mut exported: HashSet<&DeclPath> = HashSet::with_capacity(unit.exports.objects.len());
        for (path, local_ref) in &unit.exports.objects {
            if !exported.insert(path) {
                return Err(link_error(format!("the unit exports `{path}` twice")));
            }
            if !local_ref.holds(path) {
                return Err(link_error(format!(
                    "the unit exports `{path}` from the {local_ref:?} bucket"
                )));
            }
            let local = space
                .locals
                .get(unit.local_index(*local_ref))
                .copied()
                .ok_or_else(|| link_error(format!("`{path}` points outside the unit")))?;
            let ptr = self.objects[local];
            // The buckets hold their kind (checked before placement); a code
            // export must be the function its path says.
            if let DeclPath::Function(_) | DeclPath::InterfaceBody(_) = path {
                let is_body = matches!(path, DeclPath::InterfaceBody(_));
                if !matches!(
                    vm.get_object(ptr),
                    Object::Function(function) if function.is_interface_body() == is_body
                ) {
                    return Err(link_error(format!(
                        "the unit exports `{path}` as a {:?} object",
                        ObjectType::of(vm.get_object(ptr))
                    )));
                }
            }
            match path {
                DeclPath::Class(item) => {
                    self.classes.insert(item.clone(), ptr);
                }
                DeclPath::Enum(item) => {
                    self.enums.insert(item.clone(), ptr);
                }
                DeclPath::Interface(item) => {
                    self.interfaces.insert(item.clone(), ptr);
                }
                DeclPath::TypeAlias(item) => {
                    self.type_aliases.insert(item.clone(), ptr);
                }
                // A callable is reached through its cell (a method also
                // through its class's method table).
                DeclPath::Function(_) => {}
                DeclPath::InterfaceBody(_) => {
                    if !slots.contains_key(path) {
                        return Err(link_error(format!("`{path}` is pooled but owns no slot")));
                    }
                }
                DeclPath::Let(_) => {
                    return Err(link_error(format!(
                        "`{path}` is exported as an object, but a `let` owns none"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Append `ptr` as a new entry.
    fn add(&mut self, vm: &BexVm, ptr: HeapPtr) -> usize {
        self.add_tagged(ptr, bex_heap::BexHeap::declaration_tag(vm.get_object(ptr)))
    }

    /// Append `ptr` as a new entry whose declaration tag is already known:
    /// an object not yet published at that address.
    fn add_tagged(&mut self, ptr: HeapPtr, tag: Option<TypeTag>) -> usize {
        let index = self.objects.len();
        self.objects.push(ptr);
        self.tags.push(tag);
        self.entry_of.entry(ptr).or_insert(index);
        index
    }

    /// The entry holding `ptr`, appended if the image has none.
    fn place(&mut self, vm: &BexVm, ptr: HeapPtr) -> usize {
        match self.entry_of.get(&ptr) {
            Some(&index) => index,
            None => self.add(vm, ptr),
        }
    }

    fn add_cell(&mut self, value: Value) -> usize {
        let slot = self.cells.len();
        self.cells.push(AtomicValueSlot::new(value));
        slot
    }

    /// The tag of the entry at `index`, where it is a declaration.
    fn tag(&self, index: usize) -> Option<TypeTag> {
        self.tags.get(index).copied().flatten()
    }

    /// The head of the declaration at `index`.
    fn head(&self, index: usize) -> Result<TypeHead, LinkError> {
        match self.tag(index) {
            Some(tag) => Ok(TypeHead::new(self.objects[index], tag)),
            None => Err(link_error(format!(
                "a type head names object {index}, which is not a declaration"
            ))),
        }
    }
}

/// A table's owned objects, placed but not yet published: each has its
/// address in the image and awaits relocation ([`relocate_all`]).
struct Pending {
    index: usize,
    reservation: Reservation,
    object: Object,
}

/// What [`place_objects`] produced: the owned entries' and the imports' image
/// indices, each in table order, and the owned objects awaiting publication.
struct Placed {
    locals: Vec<usize>,
    imports: Vec<usize>,
    pending: Vec<Pending>,
}

/// Reserve a table's owned objects' addresses and place its object imports.
///
/// Owned objects name each other, so each gets its address first and is
/// published only once every operand can be bound — the objects' own slots
/// hold tombstones until [`relocate_all`] fills them, and nothing between
/// reads through those addresses.
fn place_objects<'a>(
    vm: &mut BexVm,
    image: &mut Image,
    package_ptr: HeapPtr,
    slots: &[Bound],
    owned: impl IntoIterator<Item = &'a Object>,
    imports: &[ImportEntry],
    reuse: &HashMap<usize, HeapPtr>,
) -> Result<Placed, LinkError> {
    // A declaration is minted with its identity here — the only place a
    // runtime tag comes from.
    let mut locals = Vec::new();
    let mut pending = Vec::new();
    for (local, object) in owned.into_iter().enumerate() {
        if let Some(&live) = reuse.get(&local) {
            locals.push(image.place(vm, live));
            continue;
        }
        let mut object = object.clone();
        adopt(&mut object, package_ptr);
        // A class with a finalizer joins the heap: the collector's
        // finalizer scan must run from now on, whatever the host's classes
        // declare.
        if let Object::Class(class) = &object
            && class.cleanup.is_some()
        {
            vm.heap.note_finalizable_class();
        }
        let reservation = vm.tlab.reserve();
        let index = image.add_tagged(
            reservation.ptr(),
            bex_heap::BexHeap::declaration_tag(&object),
        );
        locals.push(index);
        pending.push(Pending {
            index,
            reservation,
            object,
        });
    }
    let mut placed = Vec::with_capacity(imports.len());
    for entry in imports {
        let resolved = resolve_object(vm, image, package_ptr, slots, &entry.key)?;
        placed.push(image.place(vm, resolved));
    }
    Ok(Placed {
        locals,
        imports: placed,
        pending,
    })
}

/// Place a table's global imports: the slot each ordinal reads.
fn place_globals(
    vm: &BexVm,
    image: &mut Image,
    package_ptr: HeapPtr,
    slots: &[Bound],
    imports: &[ImportEntry],
) -> Result<Vec<usize>, LinkError> {
    let mut placed = Vec::with_capacity(imports.len());
    for entry in imports {
        placed.push(
            match resolve_global(vm, image, package_ptr, slots, &entry.key)? {
                GlobalBinding::Slot(slot) => slot,
                GlobalBinding::Value(value) => image.add_cell(value),
            },
        );
    }
    Ok(placed)
}

/// Fill the unit's own function and body slots with their objects, checking
/// the slot table on the way: every slot within the table, none owned twice.
/// A `let`'s slot stays `null` for its initializer.
fn slot_unit_functions(
    vm: &BexVm,
    image: &mut Image,
    unit: &CompilationUnit,
    locals: &[usize],
    base_slot: usize,
) -> Result<(), LinkError> {
    let mut owned = vec![false; unit.exports.globals.len()];
    for (path, slot) in &unit.exports.globals {
        let Some(seen) = owned.get_mut(*slot as usize) else {
            return Err(link_error(format!(
                "`{path}` owns slot {slot}, outside the unit's slot table"
            )));
        };
        if std::mem::replace(seen, true) {
            return Err(link_error(format!(
                "the unit places two globals at local slot {slot}"
            )));
        }
    }
    let code_of: HashMap<&DeclPath, u32> = unit
        .exports
        .objects
        .iter()
        .filter_map(|(path, local)| match local {
            LocalRef::Code(offset) => Some((path, *offset)),
            LocalRef::Class(_)
            | LocalRef::Enum(_)
            | LocalRef::Interface(_)
            | LocalRef::TypeAlias(_) => None,
        })
        .collect();
    let type_count = unit.type_object_count();
    for (path, slot) in &unit.exports.globals {
        let offset = match path {
            DeclPath::Let(_) => continue,
            DeclPath::Function(_) | DeclPath::InterfaceBody(_) => {
                *code_of.get(path).ok_or_else(|| {
                    link_error(format!(
                        "`{path}` owns a slot, but the unit pools no function for it"
                    ))
                })?
            }
            DeclPath::Class(_)
            | DeclPath::Enum(_)
            | DeclPath::Interface(_)
            | DeclPath::TypeAlias(_) => {
                return Err(link_error(format!(
                    "`{path}` is a type, which owns no slot"
                )));
            }
        };
        let object = *locals.get(type_count + offset as usize).ok_or_else(|| {
            link_error(format!(
                "`{path}` references code offset {offset} outside the unit"
            ))
        })?;
        let global = base_slot + *slot as usize;
        let function = image.objects[object];
        if !matches!(vm.get_object(function), Object::Function(_)) {
            return Err(link_error(format!(
                "`{path}` owns a slot, but the unit pools a {:?} object for it",
                ObjectType::of(vm.get_object(function))
            )));
        }
        *image.cells.get_mut(global).ok_or_else(|| {
            link_error(format!(
                "`{path}` owns slot {slot}, outside the unit's slot table"
            ))
        })? = AtomicValueSlot::new(Value::object(function));
    }
    Ok(())
}

/// Relocate every pending local of `space` and publish it at its reserved
/// address, keeping the float constants it boxes (the few with no inline
/// encoding) in the image.
fn relocate_all(
    vm: &mut BexVm,
    image: &mut Image,
    space: &Space,
    pending: Vec<Pending>,
) -> Result<Vec<HeapPtr>, LinkError> {
    let mut functions = Vec::new();
    for Pending {
        index,
        reservation,
        mut object,
    } in pending
    {
        let floats = relocate(vm, &mut object, space, image)?;
        if matches!(object, Object::Function(_)) {
            functions.push(image.objects[index]);
        }
        // A runtime function takes its telemetry identity as it is published.
        // SAFETY: the load runs no code and reaches no safepoint, so no
        // collection has run since `place_objects` reserved the slot.
        #[expect(unsafe_code, reason = "publish a reserved object")]
        let ptr = unsafe { vm.publish_runtime_object(reservation, object) }
            .map_err(LinkError::Internal)?;
        debug_assert_eq!(
            ptr, image.objects[index],
            "a published object lands at its reserved address"
        );
        for float in floats {
            image.add(vm, float);
        }
    }
    Ok(functions)
}

/// Verify every function this load grafted and give it compact code a frame
/// can run ([`bex_vm_types::Bytecode::lower_verified`]). A call without a
/// recorded layout passes its callee's arity, read through the package's
/// slots, so this runs once every object is published and every slot bound,
/// and before [`publish`] makes any of them reachable.
fn verify_operand_stacks(
    vm: &BexVm,
    image: &Image,
    functions: &[HeapPtr],
) -> Result<(), LinkError> {
    let global_arity = |global: GlobalIndex| -> Option<usize> {
        let callee = image.cells.get(global.raw())?.load().as_object_ptr()?;
        match vm.get_object(callee) {
            Object::Function(function) => Some(function.arity),
            _ => None,
        }
    };
    let ctx = StackContext::new(&global_arity);
    for &ptr in functions {
        let Object::Function(function) = vm.get_object(ptr) else {
            unreachable!("only functions were collected")
        };
        let compact = function
            .bytecode
            .lower_verified(&ctx, function.real_local_count)
            .map_err(|error| {
                link_error(format!(
                    "function `{}` fails the operand-stack check: {error}",
                    function.name()
                ))
            })?;
        // SAFETY: as in `publish`: nothing reaches the package's objects
        // until its load is published, so no reader observes this write.
        #[expect(unsafe_code, reason = "complete an object before its load is visible")]
        let mut metered = unsafe { vm.get_object_mut(ptr) };
        let Object::Function(function) = &mut *metered else {
            unreachable!("only functions were collected")
        };
        function.bytecode.compact = Some(compact);
    }
    Ok(())
}

/// What a dependency slot binds to: a package, or — through an anonymous
/// edge — a class or enum declaration belonging to no package, which exports
/// exactly itself.
#[derive(Clone, Copy)]
enum Bound {
    Package(HeapPtr),
    Declaration(HeapPtr),
}

/// Bind a dependency table's slots (slot `k + 1` is `entries[k]`):
/// - `Prelude(language)` binds the executable's language package by identity.
/// - `Direct { edge, digest }` locates `edge` in `package_ptr`'s own edge table
///   and verifies its compiled interface payload against `digest`.
/// - `Transitive { digest }` binds directly by content digest against the
///   mounted packages and anonymous declarations reachable from `package_ptr`'s
///   edges (compiled packages by their live `.bmeta` digest; projected views
///   and anonymous declarations via `mount_digests` validated against reachable
///   heap pointers).
fn bind_slots(
    vm: &BexVm,
    package_ptr: HeapPtr,
    entries: &[Locator],
    mount_digests: &[(Digest, HeapPtr)],
) -> Result<Vec<Bound>, LinkError> {
    let Object::Package(root_package) = vm.get_object(package_ptr) else {
        unreachable!("a bound dependency slot is a package")
    };
    let mut transitive_by_digest: Option<HashMap<Digest, Option<HeapPtr>>> = None;
    let mut bound: Vec<Bound> = Vec::with_capacity(entries.len());

    let to_bound = |ptr: HeapPtr| match vm.get_object(ptr) {
        Object::Package(_) => Bound::Package(ptr),
        Object::Class(_) | Object::Enum(_) => Bound::Declaration(ptr),
        other => unreachable!(
            "a dependency edge targets a package or an anonymous declaration, found {:?}",
            ObjectType::of(other)
        ),
    };

    for (index, locator) in entries.iter().enumerate() {
        match locator {
            Locator::Prelude(language) => {
                let target = vm.packages.lang_package(*language).ok_or_else(|| {
                    link_error(format!(
                        "the language package `{}` is not loaded",
                        language.manifest_name()
                    ))
                })?;
                bound.push(Bound::Package(target));
            }
            Locator::Direct { edge, digest } => {
                let target_edge = root_package.edges.get(edge).ok_or_else(|| {
                    link_error(format!(
                        "dependency `{edge}` names no package the compile was given"
                    ))
                })?;
                verify_direct_fingerprint(vm, edge, *digest, target_edge.target)?;
                bound.push(to_bound(target_edge.target));
            }
            Locator::Transitive { digest } => {
                let by_digest = transitive_by_digest.get_or_insert_with(|| {
                    index_reachable_by_digest(vm, package_ptr, mount_digests)
                });
                match by_digest.get(digest) {
                    Some(Some(target)) => bound.push(to_bound(*target)),
                    Some(None) => {
                        return Err(link_error(format!(
                            "transitive dependency slot {} with digest {digest:02x?} is ambiguous \
                             across multiple reachable mounted packages",
                            index + 1
                        )));
                    }
                    None => {
                        return Err(link_error(format!(
                            "transitive dependency slot {} with digest {digest:02x?} names no \
                             reachable mounted package",
                            index + 1
                        )));
                    }
                }
            }
        }
    }
    Ok(bound)
}

/// Walk every mounted package and anonymous declaration reachable from
/// `package_ptr`'s edges and index them by their `.bmeta` content digest.
///
/// Maps each digest to `Some(ptr)` when unique among reachable mounts, or
/// `None` when two distinct reachable mounts share the same digest.
fn index_reachable_by_digest(
    vm: &BexVm,
    package_ptr: HeapPtr,
    mount_digests: &[(Digest, HeapPtr)],
) -> HashMap<Digest, Option<HeapPtr>> {
    let mut visited: HashSet<HeapPtr> = HashSet::new();
    let mut queue: VecDeque<HeapPtr> = VecDeque::new();
    let mut by_digest: HashMap<Digest, Option<HeapPtr>> = HashMap::new();
    let record =
        |by_digest: &mut HashMap<Digest, Option<HeapPtr>>, digest: Digest, ptr: HeapPtr| {
            by_digest
                .entry(digest)
                .and_modify(|slot| {
                    if *slot != Some(ptr) {
                        *slot = None;
                    }
                })
                .or_insert(Some(ptr));
        };

    visited.insert(package_ptr);
    if let Object::Package(root) = vm.get_object(package_ptr) {
        for edge in root.edges.values() {
            if visited.insert(edge.target) {
                queue.push_back(edge.target);
            }
        }
    }

    while let Some(ptr) = queue.pop_front() {
        if let Object::Package(pkg) = vm.get_object(ptr) {
            if matches!(pkg.kind, PackageKind::Ordinary)
                && let ExportSurface::Compiled(blob) = &pkg.surface
                && let Ok(digest) = baml_artifact::payload_digest(
                    baml_artifact::ArtifactKind::PackageInterface,
                    blob,
                )
            {
                record(&mut by_digest, digest, ptr);
            }
            for edge in pkg.edges.values() {
                if visited.insert(edge.target) {
                    queue.push_back(edge.target);
                }
            }
        }
    }

    // Also bind projected views and anonymous declarations (which carry no
    // compiled `.bmeta` blob on the heap) strictly against live heap pointers
    // reachable from `package_ptr`'s edges.
    for &(digest, ptr) in mount_digests {
        if ptr != package_ptr && visited.contains(&ptr) {
            record(&mut by_digest, digest, ptr);
        }
    }

    by_digest
}

/// The static linker's fingerprint law, as a consistency assertion over the
/// package objects the artifact's pins already bound by identity: a direct
/// entry carries the digest of the interface payload the compile read, and a
/// package served from a compiled blob must still carry those bytes. A
/// projected surface (a `with_types` view, an anonymous declaration) has no
/// payload — the compile read the seam's projection of it — so the pin is its
/// whole identity.
fn verify_direct_fingerprint(
    vm: &BexVm,
    edge: &baml_base::Name,
    expected: Digest,
    target: HeapPtr,
) -> Result<(), LinkError> {
    let target = vm.get_object(target);
    let is_language = matches!(
        target,
        Object::Package(package) if matches!(package.kind, PackageKind::Language(_))
    );
    if is_language {
        return Err(link_error(format!(
            "dependency `{edge}` is a prelude package but carries an interface fingerprint"
        )));
    }
    let blob = match target {
        Object::Package(target) => match &target.surface {
            ExportSurface::Compiled(blob) => blob,
            ExportSurface::Projected { .. } => return Ok(()),
        },
        // An anonymous declaration is mounted as a projected root of one row.
        Object::Class(_) | Object::Enum(_) => return Ok(()),
        other => unreachable!(
            "a dependency edge targets a package or an anonymous declaration, found {:?}",
            ObjectType::of(other)
        ),
    };
    let found = baml_artifact::payload_digest(baml_artifact::ArtifactKind::PackageInterface, blob)
        .map_err(|error| {
            link_error(format!(
                "dependency `{edge}` carries an interface payload that does not decode: {error}"
            ))
        })?;
    if found != expected {
        return Err(link_error(format!(
            "dependency `{edge}` is not the interface the artifact was compiled against"
        )));
    }
    Ok(())
}

fn slot_binding(package_ptr: HeapPtr, slots: &[Bound], dep: DepSlot) -> Result<Bound, LinkError> {
    match dep.dependency_index() {
        None => Ok(Bound::Package(package_ptr)),
        Some(index) => slots.get(index).copied().ok_or_else(|| {
            link_error(format!(
                "dependency slot {} names no entry of the table of {}",
                dep.0,
                slots.len()
            ))
        }),
    }
}

/// The object an anonymous declaration exports under `path`: itself, under
/// its own kind and item name, and nothing else — it has no members a
/// consumer imports (a minted class has no inherent methods).
fn anonymous_export(vm: &BexVm, declaration: HeapPtr, path: &DeclPath) -> Option<HeapPtr> {
    let exported = match (vm.get_object(declaration), path) {
        (Object::Class(class), DeclPath::Class(item)) => {
            item.namespace.is_empty() && item.name == *class.path.name
        }
        (Object::Enum(enm), DeclPath::Enum(item)) => {
            item.namespace.is_empty() && item.name == *enm.path.name
        }
        _ => false,
    };
    exported.then_some(declaration)
}

/// The tables a path resolves through: the image being built when the slot
/// is the package itself, the live package object for a dependency. A
/// package's own declarations are never read off its object mid-load —
/// they are not there until [`publish`].
#[derive(Clone, Copy)]
enum Tables<'a> {
    Own(&'a Image),
    Dependency(&'a Package),
}

impl Tables<'_> {
    fn class(self, item: &LocalName) -> Option<HeapPtr> {
        match self {
            Self::Own(image) => image.classes.get(item).copied(),
            Self::Dependency(package) => package.classes.get(item).copied(),
        }
    }

    fn enum_(self, item: &LocalName) -> Option<HeapPtr> {
        match self {
            Self::Own(image) => image.enums.get(item).copied(),
            Self::Dependency(package) => package.enums.get(item).copied(),
        }
    }

    fn interface(self, item: &LocalName) -> Option<HeapPtr> {
        match self {
            Self::Own(image) => image.interfaces.get(item).copied(),
            Self::Dependency(package) => package.interfaces.get(item).copied(),
        }
    }

    fn type_alias(self, item: &LocalName) -> Option<HeapPtr> {
        match self {
            Self::Own(image) => image.type_aliases.get(item).copied(),
            Self::Dependency(package) => package.type_aliases.get(item).copied(),
        }
    }

    /// The slot `path` owns.
    fn slot(self, path: &DeclPath) -> Option<u32> {
        match self {
            Self::Own(image) => image.globals.get(path).copied(),
            Self::Dependency(package) => package.globals.get(path).copied(),
        }
    }

    /// The value in the cell at `ordinal`.
    fn cell(self, vm: &BexVm, ordinal: u32) -> Option<Value> {
        match self {
            Self::Own(image) => image.cells.get(ordinal as usize).map(AtomicValueSlot::load),
            Self::Dependency(package) => cell_value(vm, package, ordinal),
        }
    }
}

/// What `dep` resolves through: tables, or the declaration it binds.
enum BoundTables<'a> {
    Tables(Tables<'a>),
    Declaration(HeapPtr),
}

fn bound_tables<'a>(
    vm: &'a BexVm,
    image: &'a Image,
    package_ptr: HeapPtr,
    slots: &[Bound],
    dep: DepSlot,
) -> Result<BoundTables<'a>, LinkError> {
    Ok(match slot_binding(package_ptr, slots, dep)? {
        Bound::Package(owner) if owner == package_ptr => BoundTables::Tables(Tables::Own(image)),
        Bound::Package(owner) => {
            let Object::Package(package) = vm.get_object(owner) else {
                unreachable!("a bound dependency slot is a package")
            };
            BoundTables::Tables(Tables::Dependency(package))
        }
        Bound::Declaration(declaration) => BoundTables::Declaration(declaration),
    })
}

/// The object `key` names, through the bound package's tables.
fn resolve_object(
    vm: &BexVm,
    image: &Image,
    package_ptr: HeapPtr,
    slots: &[Bound],
    key: &DeclKey,
) -> Result<HeapPtr, LinkError> {
    let tables = match bound_tables(vm, image, package_ptr, slots, key.dep)? {
        BoundTables::Tables(tables) => tables,
        BoundTables::Declaration(declaration) => {
            return anonymous_export(vm, declaration, &key.path).ok_or_else(|| {
                link_error(format!(
                    "`{}` is not the declaration bound at dependency slot {}",
                    key.path, key.dep.0
                ))
            });
        }
    };
    let found = match &key.path {
        DeclPath::Class(item) => tables.class(item),
        DeclPath::Enum(item) => tables.enum_(item),
        DeclPath::Interface(item) => tables.interface(item),
        DeclPath::TypeAlias(item) => tables.type_alias(item),
        DeclPath::Function(FnPath::Free(_)) => tables
            .slot(&key.path)
            .and_then(|cell| tables.cell(vm, cell))
            .and_then(|value| value.as_object_ptr()),
        DeclPath::Function(FnPath::Method { class, name }) => {
            tables
                .class(class)
                .and_then(|class_ptr| match vm.get_object(class_ptr) {
                    Object::Class(class) => class
                        .methods
                        .get(name)
                        .and_then(|method| live(method.function_ptr)),
                    _ => None,
                })
        }
        DeclPath::InterfaceBody(body) => match resolve_body(vm, tables, &key.path, body) {
            Some(BoundBody::Own(cell)) => tables
                .cell(vm, cell)
                .and_then(|value| value.as_object_ptr()),
            Some(BoundBody::Function(function)) => Some(function),
            None => None,
        },
        DeclPath::Let(_) => {
            return Err(link_error(format!(
                "`{}` is a `let`, which owns no object",
                key.path
            )));
        }
    };
    found.ok_or_else(|| {
        link_error(format!(
            "`{}` names no declaration of the package bound at dependency slot {}",
            key.path, key.dep.0
        ))
    })
}

/// A body, as the package that binds it holds it.
enum BoundBody {
    /// The package's own: the cell holding it, as an ordinal into its slots.
    Own(u32),
    /// A dependency's body: the function its interface binds for a default,
    /// the function in its cell for a provided body.
    Function(HeapPtr),
}

/// The value in the cell at `ordinal` of `package`'s slots.
pub(crate) fn cell_value(vm: &BexVm, package: &Package, ordinal: u32) -> Option<Value> {
    match &package.slots {
        Slots::Program { base } => Some(vm.globals.get(
            vm.proof(),
            GlobalIndex::from_raw(base.raw() + ordinal as usize),
        )),
        Slots::Own { cells, .. } => cells.get(ordinal as usize).map(AtomicValueSlot::load),
    }
}

/// The body `key` names in `tables`. Within its own package a body is
/// addressed through its slot entry; from a dependency a default body is the
/// function its interface object binds, and a provided body is the function
/// in the dependency's cell for its path, read as a free function's is.
fn resolve_body(
    vm: &BexVm,
    tables: Tables<'_>,
    path: &DeclPath,
    key: &BodyKey,
) -> Option<BoundBody> {
    if let Tables::Own(image) = tables {
        return image.globals.get(path).copied().map(BoundBody::Own);
    }
    match key {
        BodyKey::Default { interface, method } => tables
            .interface(interface)
            .and_then(|interface_ptr| match vm.get_object(interface_ptr) {
                Object::Interface(interface) => interface
                    .methods
                    .iter()
                    .find(|row| row.name == *method)
                    .and_then(|row| live(row.default_fn)),
                _ => None,
            })
            .map(BoundBody::Function),
        BodyKey::ImplMethod(_) => tables
            .slot(path)
            .and_then(|cell| tables.cell(vm, cell))
            .and_then(|value| value.as_object_ptr())
            .map(BoundBody::Function),
    }
}

/// How a global import binds.
enum GlobalBinding {
    /// The package's own existing slot — a function the package already
    /// holds.
    Slot(usize),
    /// A dependency's slot value, copied at load. A compiled package's cells
    /// are immutable after its `$init`.
    Value(Value),
}

fn resolve_global(
    vm: &BexVm,
    image: &Image,
    package_ptr: HeapPtr,
    slots: &[Bound],
    key: &DeclKey,
) -> Result<GlobalBinding, LinkError> {
    let tables = match bound_tables(vm, image, package_ptr, slots, key.dep)? {
        BoundTables::Tables(tables) => tables,
        BoundTables::Declaration(_) => {
            return Err(link_error(format!(
                "`{}` names a cell of a declaration, which owns none",
                key.path
            )));
        }
    };
    if let DeclPath::InterfaceBody(body) = &key.path {
        return match resolve_body(vm, tables, &key.path, body) {
            Some(BoundBody::Own(cell)) => Ok(GlobalBinding::Slot(cell as usize)),
            Some(BoundBody::Function(function)) => {
                Ok(GlobalBinding::Value(Value::object(function)))
            }
            None => Err(link_error(format!(
                "`{}` names no body of the package bound at dependency slot {}",
                key.path, key.dep.0
            ))),
        };
    }
    let slot = tables.slot(&key.path).ok_or_else(|| {
        link_error(format!(
            "`{}` owns no slot of the package bound at dependency slot {}",
            key.path, key.dep.0
        ))
    })?;
    if let Tables::Own(_) = tables {
        return Ok(GlobalBinding::Slot(slot as usize));
    }
    tables
        .cell(vm, slot)
        .map(GlobalBinding::Value)
        .ok_or_else(|| link_error(format!("`{}` names a slot outside its package", key.path)))
}

/// Give a freshly cloned unit object its runtime identity and owner edges
/// before it is allocated: a declaration's tag (the one mint) and the package
/// that owns it — the edge that keeps the package, and so its globals and
/// dependencies, alive from any member — and a body's owning package.
fn adopt(object: &mut Object, package_ptr: HeapPtr) {
    match object {
        Object::Class(class) => {
            class.type_tag = TypeTag::fresh_dynamic();
            class.owner = Owner::Package(package_ptr);
        }
        Object::Enum(enm) => {
            enm.type_tag = TypeTag::fresh_dynamic();
            enm.owner = Owner::Package(package_ptr);
        }
        Object::Interface(interface) => {
            interface.type_tag = TypeTag::fresh_dynamic();
            interface.owner = package_ptr;
        }
        Object::TypeAlias(alias) => {
            alias.type_tag = TypeTag::fresh_dynamic();
            alias.owner = package_ptr;
        }
        Object::Function(function) => function.owner = package_ptr,
        Object::GenericFunction(function) => function.runtime_package = package_ptr,
        // Neither a declaration nor a body: nothing to mint or own.
        Object::String(_)
        | Object::Bigint(_)
        | Object::Uint8Array(_)
        | Object::Type(_)
        | Object::Package(_)
        | Object::ImplRule(_)
        | Object::Instance
        | Object::Variant(_)
        | Object::Closure(_)
        | Object::BoundMethod(_)
        | Object::HostClosure(_)
        | Object::Cell(_)
        | Object::Array(_)
        | Object::Tuple(_)
        | Object::Map(_)
        | Object::Float(_)
        | Object::Int(_)
        | Object::Future(_)
        | Object::RustInstance(_)
        | Object::Tombstone => {}
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(_) => {}
    }
}

/// One table's operand space: what each local index and import ordinal is
/// in the package's object and slot tables.
struct Space {
    locals: Vec<usize>,
    imports: Vec<usize>,
    local_slots: Vec<usize>,
    import_slots: Vec<usize>,
}

impl Space {
    fn object(&self, raw: usize) -> Result<usize, LinkError> {
        match import_ordinal(raw) {
            Some(ordinal) => self.imports.get(ordinal).copied(),
            None => self.locals.get(raw).copied(),
        }
        .ok_or_else(|| link_error(format!("object operand {raw} is outside the unit")))
    }

    fn global(&self, raw: usize) -> Result<usize, LinkError> {
        match import_ordinal(raw) {
            Some(ordinal) => self.import_slots.get(ordinal).copied(),
            None => self.local_slots.get(raw).copied(),
        }
        .ok_or_else(|| link_error(format!("global operand {raw} is outside the unit")))
    }
}

/// Rewrite `object`'s operands and heads into the package's tables, solve its
/// switch tables, resolve its constants, and bind the pointers its wire
/// operands stood for. Returns the boxed float constants it allocated (the few
/// with no inline encoding), which the package's object table must keep alive.
fn relocate(
    vm: &mut BexVm,
    object: &mut Object,
    space: &Space,
    image: &Image,
) -> Result<Vec<HeapPtr>, LinkError> {
    let mut failure = None;
    visit_object_operands(object, |operand| {
        if failure.is_some() {
            return;
        }
        match operand {
            IndexOperand::Object(index) => match space.object(index.raw()) {
                Ok(relocated) => *index = ObjectIndex::from_raw(relocated),
                Err(error) => failure = Some(error),
            },
            IndexOperand::Global(slot) => match space.global(slot.raw()) {
                Ok(relocated) => *slot = GlobalIndex::from_raw(relocated),
                Err(error) => failure = Some(error),
            },
        }
    });
    visit_object_heads_mut(object, &mut |head| {
        if failure.is_some() {
            return;
        }
        match head_operand(head)
            .and_then(|operand| space.object(operand.raw()))
            .and_then(|index| image.head(index))
        {
            Ok(relocated) => *head = relocated,
            Err(error) => failure = Some(error),
        }
    });
    if let Some(error) = failure {
        return Err(error);
    }
    let mut floats = Vec::new();
    match object {
        Object::Function(function) => {
            for switch in &mut function.bytecode.switch_tables {
                let SwitchDispatch::Keys(keys) = &switch.dispatch else {
                    return Err(link_error(format!(
                        "function `{}` states a switch by values instead of keys",
                        function.name()
                    )));
                };
                if let Some(index) = keys.iter().find_map(|key| match key {
                    SwitchKey::Declaration(declaration)
                        if image.tag(declaration.raw()).is_none() =>
                    {
                        Some(declaration.raw())
                    }
                    SwitchKey::Declaration(_) | SwitchKey::Kind(_) => None,
                }) {
                    return Err(link_error(format!(
                        "a type switch keys on object {index}, which is not a declaration"
                    )));
                }
                switch.dispatch = SwitchDispatch::solved(keys, |declaration| {
                    image
                        .tag(declaration.raw())
                        .unwrap_or_else(|| unreachable!("every declaration key was checked"))
                });
            }
            let mut resolved = Vec::with_capacity(function.bytecode.constants.len());
            for constant in &function.bytecode.constants {
                resolved.push(match constant {
                    // Materialized at execution from `constants` itself.
                    ConstValue::Type(_)
                    | ConstValue::ClassWithTypeArgs { .. }
                    | ConstValue::Literal(_) => Value::NULL,
                    ConstValue::Float(value) => {
                        let float = vm.float_value(value.get());
                        // An inline float needs no rooting; a boxed one
                        // (NaN, `±inf`, extreme magnitudes) lives in the image.
                        if let Some(boxed) = float.as_object_ptr() {
                            floats.push(boxed);
                        }
                        float
                    }
                    ConstValue::Int(value) => {
                        let int = vm.int_value(*value);
                        // Likewise a boxed int (outside the inline range).
                        if let Some(boxed) = int.as_object_ptr() {
                            floats.push(boxed);
                        }
                        int
                    }
                    other => other.to_value(|index| image.objects[index.raw()]),
                });
            }
            function.bytecode.resolved_constants = resolved;
            // Unverified until `verify_operand_stacks` replaces it once every
            // callee is published; unverified code cannot enter a frame.
            function.bytecode.compact = Some(function.bytecode.lower_to_compact());
        }
        Object::Interface(interface) => {
            if let Some(default) = &mut interface.structural_default {
                default.method_ptrs = default
                    .methods
                    .iter()
                    .map(|(m, idx)| (m.clone(), image.objects[idx.raw()]))
                    .collect();
            }
            for method in &mut interface.methods {
                if let Some(default) = method.default {
                    method.default_fn = image.objects[default.raw()];
                }
            }
        }
        Object::Class(class) => {
            for method in class.methods.values_mut() {
                method.function_ptr = image.objects[method.function.raw()];
            }
            if let Some(cleanup) = &mut class.cleanup {
                cleanup.function_ptr = image.objects[cleanup.function.raw()];
            }
        }
        // No pointers to bind beyond the operand and head walks above.
        Object::Enum(_)
        | Object::TypeAlias(_)
        | Object::GenericFunction(_)
        | Object::String(_)
        | Object::Bigint(_)
        | Object::Uint8Array(_)
        | Object::Type(_)
        | Object::Package(_)
        | Object::ImplRule(_)
        | Object::Instance
        | Object::Variant(_)
        | Object::Closure(_)
        | Object::BoundMethod(_)
        | Object::HostClosure(_)
        | Object::Cell(_)
        | Object::Array(_)
        | Object::Tuple(_)
        | Object::Map(_)
        | Object::Float(_)
        | Object::Int(_)
        | Object::Future(_)
        | Object::RustInstance(_)
        | Object::Tombstone => {}
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(_) => {}
    }
    Ok(floats)
}

/// Relocate every head of a template through the space.
fn relocate_template(
    template: &mut TyTemplate,
    space: &Space,
    image: &Image,
) -> Result<(), LinkError> {
    let mut failure = None;
    template.visit_heads_mut(&mut |head| {
        if failure.is_some() {
            return;
        }
        match head_operand(head)
            .and_then(|operand| space.object(operand.raw()))
            .and_then(|index| image.head(index))
        {
            Ok(relocated) => *head = relocated,
            Err(error) => failure = Some(error),
        }
    });
    failure.map_or(Ok(()), Err)
}

/// The declaration operand of a unit-convention head; a head outside the
/// convention is a link error.
fn head_operand(head: &TypeHead) -> Result<ObjectIndex, LinkError> {
    head.try_operand()
        .ok_or_else(|| link_error("the unit carries a type head outside the unit convention"))
}

/// Build and allocate one `implements` rule from its fragment: the
/// interface it implements, its provided bodies by code offset, and its
/// patterns with every head relocated.
fn load_rule(
    vm: &mut BexVm,
    rule: &ProgramImplRuleFrag,
    space: &Space,
    image: &Image,
    type_count: usize,
) -> Result<(HeapPtr, HeapPtr), LinkError> {
    let interface_ptr = image.objects[space.object(rule.interface_head.raw())?];
    if !matches!(vm.get_object(interface_ptr), Object::Interface(_)) {
        return Err(link_error(
            "an `implements` rule names an object that is not an interface",
        ));
    }
    let mut methods = IndexMap::new();
    for (name, body) in &rule.methods {
        let local = space
            .locals
            .get(type_count + body.code_offset as usize)
            .ok_or_else(|| {
                link_error(format!(
                    "impl method `{name}` references code offset {} outside the unit",
                    body.code_offset
                ))
            })?;
        let fqn = image.objects[*local];
        if !matches!(vm.get_object(fqn), Object::Function(function) if function.is_interface_body())
        {
            return Err(link_error(format!(
                "impl method `{name}` resolves to an object that is not an interface body"
            )));
        }
        let mut frame = body.frame.clone();
        for template in &mut frame {
            relocate_template(template, space, image)?;
        }
        methods.insert(name.clone(), MethodImpl { fqn, frame });
    }
    let mut for_ty_pattern = rule.for_ty_pattern.clone();
    relocate_template(&mut for_ty_pattern, space, image)?;
    let mut generic_param_bounds = rule.generic_param_bounds.clone();
    for bound in generic_param_bounds.iter_mut().flatten() {
        bound.interface = image.head(space.object(head_operand(&bound.interface)?.raw())?)?;
        for arg in &mut bound.args {
            relocate_template(arg, space, image)?;
        }
        for (_, assoc) in &mut bound.assoc {
            relocate_template(assoc, space, image)?;
        }
    }
    let mut interface_args = rule.interface_args.clone();
    for arg in &mut interface_args {
        relocate_template(arg, space, image)?;
    }
    let mut interface_assoc = rule.interface_assoc.clone();
    for (_, assoc) in &mut interface_assoc {
        relocate_template(assoc, space, image)?;
    }
    let rule_ptr = vm.alloc(Object::ImplRule(Box::new(RuntimeImplRule {
        interface_head: interface_ptr,
        for_ty_pattern,
        generic_param_bounds,
        interface_args,
        interface_assoc,
        methods,
        field_links: rule.field_links.clone(),
    })));
    Ok((interface_ptr, rule_ptr))
}

/// The unit's objects in operand order and the bucket arithmetic behind it.
trait UnitObjects {
    fn objects(&self) -> impl Iterator<Item = &Object>;
    fn type_object_count(&self) -> usize;
    fn local_index(&self, local: LocalRef) -> usize;
}

impl UnitObjects for CompilationUnit {
    fn objects(&self) -> impl Iterator<Item = &Object> {
        self.classes
            .iter()
            .chain(&self.enums)
            .chain(&self.interfaces)
            .chain(&self.type_alias_objects)
            .chain(&self.code)
    }

    fn type_object_count(&self) -> usize {
        self.classes.len()
            + self.enums.len()
            + self.interfaces.len()
            + self.type_alias_objects.len()
    }

    fn local_index(&self, local: LocalRef) -> usize {
        let classes = self.classes.len();
        let enums = self.enums.len();
        let interfaces = self.interfaces.len();
        let aliases = self.type_alias_objects.len();
        match local {
            LocalRef::Class(k) => k as usize,
            LocalRef::Enum(k) => classes + k as usize,
            LocalRef::Interface(k) => classes + enums + k as usize,
            LocalRef::TypeAlias(k) => classes + enums + interfaces + k as usize,
            LocalRef::Code(k) => classes + enums + interfaces + aliases + k as usize,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, atomic::AtomicBool};

    use baml_base::{LangPackage, Name};
    use baml_linker_types::PackageRecord;
    use bex_vm_types::types::{Edge, EdgeKind};

    use super::*;

    fn package(vm: &BexVm, ptr: HeapPtr) -> &Package {
        let Object::Package(package) = vm.get_object(ptr) else {
            unreachable!("a package pointer names a package")
        };
        package
    }

    /// The function in `owner`'s cell for `path`.
    fn exported(vm: &BexVm, owner: HeapPtr, path: &DeclPath) -> HeapPtr {
        let owner = package(vm, owner);
        let ordinal = *owner
            .globals
            .get(path)
            .expect("the package exports the path");
        cell_value(vm, owner, ordinal)
            .and_then(|value| value.as_object_ptr())
            .expect("the cell holds a function")
    }

    /// The path of the body `method` that one of `owner`'s `implements`
    /// blocks provides, chosen by `pick` among the blocks providing one.
    fn impl_body(
        vm: &BexVm,
        owner: HeapPtr,
        method: &str,
        pick: impl Fn(&bex_vm_types::ImplBodyKey) -> bool,
    ) -> DeclPath {
        package(vm, owner)
            .globals
            .keys()
            .find(|path| {
                matches!(path, DeclPath::InterfaceBody(BodyKey::ImplMethod(key))
                    if key.method.as_str() == method && pick(key))
            })
            .cloned()
            .expect("the package exports the body")
    }

    /// A package loaded at run time binds a dependency's impl-provided body
    /// as it binds the dependency's free function: the function the
    /// dependency's cell holds under the path. One dependency is the host's
    /// root, reached through an edge; the other is the language package
    /// `baml`, reached by identity, whose array `iter` is the body every
    /// `for` over an array runs.
    #[test]
    fn a_runtime_package_binds_a_dependencys_impl_body() {
        let mut vm = BexVm::from_program(
            baml_test_support::compile_source(
                r#"
interface Greeter {
  function greet(self) -> int throws never
}
class Dog {}
implements Greeter for Dog {
  function greet(self) -> int throws never { 7 }
}
function control() -> int { 1 }
"#,
            ),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let host = vm.packages.root();
        let baml = vm
            .packages
            .lang_package(LangPackage::Baml)
            .expect("the language package is loaded");
        let greet = impl_body(&vm, host, "greet", |_| true);
        let control = DeclPath::Function(FnPath::Free(LocalName::new(
            Vec::new(),
            Name::new("control"),
        )));
        let iter = impl_body(&vm, baml, "iter", |key| {
            matches!(key.coherence.for_ty_pattern, baml_type::TyTemplate::List(_))
        });
        let runtime = vm.alloc(Object::Package(Box::new(Package {
            name: Name::new("runtime"),
            kind: PackageKind::Ordinary,
            edges: IndexMap::from([(
                Name::new("host"),
                Edge {
                    target: host,
                    kind: EdgeKind::Dependency,
                },
            )]),
            build_id: None,
            metadata: None,
            classes: IndexMap::new(),
            enums: IndexMap::new(),
            interfaces: IndexMap::new(),
            impl_rules: IndexMap::new(),
            type_aliases: IndexMap::new(),
            globals: IndexMap::new(),
            slots: Slots::Own {
                cells: Box::new([]),
                initialized: false,
            },
            objects: Objects::Own(Box::new([])),
            surface: ExportSurface::projected(),
            init: None,
            diagnostics: Vec::new(),
        })));
        let import = |dep: u32, path: &DeclPath| ImportEntry {
            key: DeclKey {
                dep: DepSlot(dep),
                path: path.clone(),
            },
        };
        let host_digest = match &package(&vm, host).surface {
            ExportSurface::Compiled(blob) => {
                baml_artifact::payload_digest(baml_artifact::ArtifactKind::PackageInterface, blob)
                    .expect("host interface blob decodes")
            }
            ExportSurface::Projected { .. } => [0; 32],
        };
        let emitted = EmittedPackage {
            unit: CompilationUnit {
                dependencies: vec![
                    Locator::Direct {
                        edge: Name::new("host"),
                        digest: host_digest,
                    },
                    Locator::Prelude(LangPackage::Baml),
                ],
                global_imports: vec![import(1, &greet), import(1, &control), import(2, &iter)],
                ..CompilationUnit::default()
            },
            record: PackageRecord {
                interface_blob: Vec::new(),
                metadata: None,
            },
            tail: None,
        };
        if let Err(error) = load_package(&mut vm, runtime, LoadTarget::Package, &emitted, &[], &[])
        {
            match error {
                LinkError::Link(message) => panic!("{message}"),
                LinkError::Internal(error) => panic!("{error:?}"),
            }
        }
        // The unit has no slots of its own: its cells are its imports, in order.
        let bound: Vec<HeapPtr> = (0..3)
            .map(|ordinal| {
                cell_value(&vm, package(&vm, runtime), ordinal)
                    .and_then(|value| value.as_object_ptr())
                    .expect("an imported cell holds a function")
            })
            .collect();
        assert_eq!(
            bound,
            vec![
                exported(&vm, host, &greet),
                exported(&vm, host, &control),
                exported(&vm, baml, &iter),
            ]
        );
    }
}
