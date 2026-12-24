//! Relocatable compilation units — one package's compiled output for one
//! link — and the package-level products a link needs beside them.
//!
//! A [`CompilationUnit`] is what the emitter produces for ONE package. It is
//! a pure function of the package's sources and of the interfaces of the
//! packages it reaches: the package's own definitions in per-kind buckets, a
//! [dependency table](Locator), an [import table](ImportEntry) whose
//! entries name a declaration *inside* a dependency by that package's own
//! item coordinates, an [export table](ExportTable) in the same coordinates,
//! and code whose index operands are local-or-import ordinals. The linker
//! (`baml_linker`) binds each dependency slot to a package, matches every
//! import against the bound package's own exports, and lays the units out
//! into one runnable [`Program`](bex_vm_types::Program).
//!
//! The grain is the package because the package is the unit of naming and
//! dependency in the language — a file is not a semantic entity, and cutting
//! a package at file boundaries would turn every intra-package reference
//! into an import of the package itself.
//!
//! Nothing in a unit is a rendered spelling of a foreign declaration: a
//! declaration is addressed by *which dependency* and *which item path in
//! that package* — the way ELF, WebAssembly, the JVM constant pool, and
//! rustc's `CrateNum` + `DefPath` all address a foreign symbol. A package has
//! no intrinsic name and a unit never states one; the link set says which
//! package a unit is.
//!
//! # Operand convention
//!
//! The instruction and [`Object`] structs are unchanged; a unit reinterprets
//! their `ObjectIndex` / `GlobalIndex` VALUES — and every type head's, since a
//! head in a unit is the declaration's object operand
//! ([`TypeHead::unresolved_operand`](bex_vm_types::TypeHead::unresolved_operand)),
//! as is every class key of a type switch
//! ([`SwitchKey::Declaration`](bex_vm_types::bytecode::SwitchKey)):
//!
//! - an object operand `raw < n_local_objects` is unit-local, laid out
//!   bucket by bucket — classes, enums, interfaces, recursive aliases, then
//!   code — so class `k` is `k`, enum `k` is `C + k`, interface `k` is
//!   `C + E + k`, alias `k` is `C + E + I + k`, and code `k` is
//!   `C + E + I + A + k`;
//! - a global operand `raw < n_local_globals` is unit-local: functions and
//!   interface bodies in `[0, F)` in emit order, then `let`s in `[F, F + L)`
//!   (the partition [`ExportTable::globals`] records);
//! - an operand `raw >= IMPORT_BASE` is import ordinal `raw - IMPORT_BASE`
//!   into [`CompilationUnit::object_imports`] or
//!   [`CompilationUnit::global_imports`].
//!
//! Imports live in a fixed range rather than "past the locals" because the
//! import count is unknown until a unit closes, and rebasing operands at close
//! would collide with parallel codegen's fragment rebase. An [`InitTail`]
//! uses the same convention over its own tables.

use baml_base::Name;
use bex_vm_types::{DeclPath, InterfaceBound, Object, ObjectIndex, TyTemplate, types::LocalName};
use borsh::{BorshDeserialize, BorshSerialize};

/// The first import ordinal in every per-unit index space (see the module
/// doc). Kept below `2^32` so it is a valid `usize` on every target this crate
/// builds for — wasm32 has a 32-bit `usize` — while leaving `2^31` local
/// objects or slots, far beyond any real unit.
pub const IMPORT_BASE: usize = 1 << 31;

/// The import ordinal an operand encodes, or `None` for a local operand.
#[must_use]
pub fn import_ordinal(raw: usize) -> Option<usize> {
    raw.checked_sub(IMPORT_BASE)
}

/// The operand value encoding import ordinal `ordinal`.
#[must_use]
pub fn import_operand(ordinal: usize) -> usize {
    IMPORT_BASE + ordinal
}

/// A package-relative item coordinate: namespace path plus item name. The
/// owning package's own coordinates — never a consumer's spelling of them.
pub type ItemPath = LocalName;

/// The dependency table's vocabulary, shared with the package interface blob
/// so a unit's imports and an interface's rows locate packages the same way.
pub use baml_type::wire::{DepSlot, Dependencies, Digest, Locator};

/// An import: the declaration a unit references, addressed inside the package
/// bound to `dep`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct DeclKey {
    pub dep: DepSlot,
    pub path: DeclPath,
}

/// One entry of a unit's import table. The table is TOTAL over the foreign
/// declarations the unit references in any way: a type head is an object
/// operand like any other, so a declaration reached only through a type is
/// imported exactly as one reached by an instruction.
#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImportEntry {
    pub key: DeclKey,
}

/// Put `dependencies` in the order an artifact stores a table in
/// ([`Dependencies::arrange`]) and move every import's slot with it.
///
/// A unit's slots are handed out as its bodies are emitted. Its import
/// keys are the only other place a slot is written.
fn arrange_dependencies(dependencies: &mut Dependencies, imports: [&mut Vec<ImportEntry>; 2]) {
    let moved = dependencies.arrange();
    for entry in imports.into_iter().flatten() {
        if let Some(index) = entry.key.dep.dependency_index() {
            entry.key.dep = DepSlot::of_dependency_index(moved[index]);
        }
    }
}

/// Which per-unit bucket + offset an export points at. The linker places each
/// bucket at its own base, so a bare flat offset cannot name a definition.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum LocalRef {
    /// Offset into the unit's `classes` bucket.
    Class(u32),
    /// Offset into the unit's `enums` bucket.
    Enum(u32),
    /// Offset into the unit's `interfaces` bucket.
    Interface(u32),
    /// Offset into the unit's `type_alias_objects` bucket.
    TypeAlias(u32),
    /// Offset into the unit's `code` bucket.
    Code(u32),
}

/// An object pooled in a bucket of another kind: a malformed unit.
#[derive(Clone, Copy, Debug)]
pub struct MisplacedObject<'a> {
    /// The bucket, by the field it is pooled in.
    pub bucket: &'static str,
    pub offset: usize,
    pub object: &'a Object,
}

/// What a code bucket or a tail may hold: an object a link or graft copies
/// into the image unchanged. A declaration is not one — it would carry a tag
/// no link assigned and be a type no export names — and neither is a
/// package or a rule, which the link constructs itself.
#[must_use]
pub fn is_placed_as_is(object: &Object) -> bool {
    !matches!(
        object,
        Object::Class(_)
            | Object::Enum(_)
            | Object::Interface(_)
            | Object::TypeAlias(_)
            | Object::Package(_)
            | Object::ImplRule(_)
    )
}

impl CompilationUnit {
    /// The first object pooled in a bucket that does not hold its kind, if
    /// any: each type bucket holds declarations of its kind and the code
    /// bucket holds only what [`is_placed_as_is`]. The consumers of a unit
    /// refuse such a unit before reading its buckets by arithmetic.
    #[must_use]
    pub fn misplaced_object(&self) -> Option<MisplacedObject<'_>> {
        misplaced_in("classes", &self.classes, |object| {
            matches!(object, Object::Class(_))
        })
        .or_else(|| {
            misplaced_in("enums", &self.enums, |object| {
                matches!(object, Object::Enum(_))
            })
        })
        .or_else(|| {
            misplaced_in("interfaces", &self.interfaces, |object| {
                matches!(object, Object::Interface(_))
            })
        })
        .or_else(|| {
            misplaced_in("type_alias_objects", &self.type_alias_objects, |object| {
                matches!(object, Object::TypeAlias(_))
            })
        })
        .or_else(|| misplaced_in("code", &self.code, is_placed_as_is))
    }
}

impl InitTail {
    /// The first tail object that is not [`is_placed_as_is`], if any: a tail
    /// declares no types.
    #[must_use]
    pub fn misplaced_object(&self) -> Option<MisplacedObject<'_>> {
        misplaced_in("objects", &self.objects, is_placed_as_is)
    }
}

/// The first object of `bucket` that `holds` rejects.
fn misplaced_in<'a>(
    bucket: &'static str,
    objects: &'a [Object],
    holds: fn(&Object) -> bool,
) -> Option<MisplacedObject<'a>> {
    objects
        .iter()
        .enumerate()
        .find(|(_, object)| !holds(object))
        .map(|(offset, object)| MisplacedObject {
            bucket,
            offset,
            object,
        })
}

impl LocalRef {
    /// Is this the bucket a declaration at `path` is pooled in? Never true
    /// for a `let`, which owns no pool object.
    #[must_use]
    pub fn holds(self, path: &DeclPath) -> bool {
        matches!(
            (path, self),
            (DeclPath::Class(_), Self::Class(_))
                | (DeclPath::Enum(_), Self::Enum(_))
                | (DeclPath::Interface(_), Self::Interface(_))
                | (DeclPath::TypeAlias(_), Self::TypeAlias(_))
                | (
                    DeclPath::Function(_) | DeclPath::InterfaceBody(_),
                    Self::Code(_)
                )
        )
    }
}

/// What a unit provides, in its own package's coordinates. `Vec`s, not maps,
/// so the on-wire order is the deterministic emit order.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ExportTable {
    /// Every pooled declaration the unit defines — types, functions, and
    /// interface bodies — to its bucket + offset.
    pub objects: Vec<(DeclPath, LocalRef)>,
    /// The unit's COMPLETE local global-slot table: every
    /// [`DeclPath::Function`] / [`DeclPath::InterfaceBody`] at slots `[0, F)`
    /// in emit order, then every [`DeclPath::Let`] at `[F, F + L)`. The linker
    /// sizes and fills the slot pool from it; a slot holds `Object(the
    /// exported object)` for a function or body and `Null` (filled by `$init`)
    /// for a `let`.
    pub globals: Vec<(DeclPath, u32)>,
}

/// One `implements` rule a unit declares, in unit convention. Rules ride the
/// unit that declares them, so each rule's provided-method bodies are objects
/// in that unit's own `code` bucket.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct ProgramImplRuleFrag {
    /// The implemented interface, in the unit's object convention (a local
    /// interface or an import).
    pub interface_head: ObjectIndex,
    /// Pattern type this rule implements the interface for.
    pub for_ty_pattern: TyTemplate,
    /// Interface bounds on each generic parameter of the rule.
    pub generic_param_bounds: Vec<Vec<InterfaceBound>>,
    /// Interface type arguments.
    pub interface_args: Vec<TyTemplate>,
    /// Associated-type bindings, by associated-type name.
    pub interface_assoc: Vec<(Name, TyTemplate)>,
    /// Method name to its provided implementation. Provided-only: an adopted
    /// interface default is not in this table (the resolver adopts it at
    /// dispatch through the interface's `default_fn`).
    pub methods: Vec<(Name, ProgramMethodImplFrag)>,
    /// See [`RuntimeImplRule::field_links`](bex_vm_types::types::RuntimeImplRule::field_links).
    /// Slot indices are layout, not symbols, so they survive linking unchanged.
    pub field_links: Box<[u32]>,
}

/// A provided method's body: an offset into the declaring unit's `code`
/// bucket (a body has no name on any wire) plus the callee's type-argument
/// frame at the impl site.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct ProgramMethodImplFrag {
    pub code_offset: u32,
    pub frame: Vec<TyTemplate>,
}

/// One package's relocatable compiled output for one link.
///
/// Definitions are bucketed by kind so the linker can place each bucket at
/// its own base in the package-major image. Every index operand inside these
/// objects uses the module-level convention.
#[derive(Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct CompilationUnit {
    /// The packages this unit reaches, by slot (see [`DepSlot`]): the
    /// dependency table every import and head of the unit is addressed
    /// through.
    pub dependencies: Dependencies,

    // --- definitions, bucketed by kind ---
    /// `Object::Class` definitions, in declaration order.
    pub classes: Vec<Object>,
    /// `Object::Enum` definitions.
    pub enums: Vec<Object>,
    /// `Object::Interface` definitions.
    pub interfaces: Vec<Object>,
    /// `Object::TypeAlias` definitions (recursive aliases only).
    pub type_alias_objects: Vec<Object>,
    /// Functions, lambdas, interned literals, and this unit's own copies of
    /// the generic-function values it uses, in emit order.
    pub code: Vec<Object>,

    // --- cross-unit tables ---
    /// Every foreign object reference, by ordinal.
    pub object_imports: Vec<ImportEntry>,
    /// Every foreign global-slot reference, by ordinal.
    pub global_imports: Vec<ImportEntry>,
    /// What this unit provides.
    pub exports: ExportTable,
    /// The `implements` rules this unit declares. Their templates carry heads
    /// in the unit convention like every other object of the unit.
    pub impl_rules: Vec<ProgramImplRuleFrag>,
}

impl CompilationUnit {
    /// This unit with its dependency table in the order an artifact stores
    /// one in, and its imports addressed through it.
    #[must_use]
    pub fn in_deterministic_form(mut self) -> Self {
        arrange_dependencies(
            &mut self.dependencies,
            [&mut self.object_imports, &mut self.global_imports],
        );
        self
    }
}

/// The whole-package product of a compile, produced beside the unit
/// (rustc's crate metadata beside its codegen units): the interface a
/// dependent compiles against.
#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct PackageRecord {
    /// Versioned artifact containing the whole-package interface.
    pub interface_blob: Vec<u8>,
    /// What the compile recorded about the package: its content hashes and
    /// claimed identity. `None` only for a record no compile produced.
    pub metadata: Option<bex_vm_types::identity::PackageMetadata>,
}

/// One package's `$init` tail: the package's `$init_let.<global>` helpers
/// and `$init`, with tables of its own in the unit convention.
///
/// A tail is kept apart from the unit because it is placed apart: the linker
/// lays the image out package-major, each package's buckets then its tail,
/// and records the order tails EXECUTE in
/// separately (`Program::init_order`) — an `$init` cannot reach another
/// package's `let`s through a slot its own package has no edge for.
///
/// # Operand convention
///
/// Object operand `raw < objects.len()` is tail-local; global operand
/// `raw < slot_objects.len()` is a tail-local slot (the slot's ordinal). An
/// operand `>= IMPORT_BASE` indexes [`Self::object_imports`] /
/// [`Self::global_imports`], resolved through [`Self::dependencies`].
#[derive(Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct InitTail {
    /// The packages this tail reaches, by slot (see [`DepSlot`]).
    pub dependencies: Dependencies,
    /// Tail objects in pool order.
    pub objects: Vec<Object>,
    /// Every foreign object reference, by ordinal.
    pub object_imports: Vec<ImportEntry>,
    /// Every foreign global-slot reference, by ordinal.
    pub global_imports: Vec<ImportEntry>,
    /// Tail-local object index of each tail object that owns a global slot,
    /// in slot order. Every such slot holds `Object(that object)`.
    pub slot_objects: Vec<u32>,
    /// Tail-local index of the package's `$init`, when it has `let`s.
    pub init: Option<u32>,
}

impl InitTail {
    /// This tail with its dependency table in the order an artifact stores
    /// one in, and its imports addressed through it.
    #[must_use]
    pub fn in_deterministic_form(mut self) -> Self {
        arrange_dependencies(
            &mut self.dependencies,
            [&mut self.object_imports, &mut self.global_imports],
        );
        self
    }
}

/// One package's compiled output for one link: what the emitter produces for
/// a package and the linker consumes for it. Nothing in it is an identity
/// the linker binds by — the driver that emits or loads it knows which
/// package it is for — and every reference into another package is by
/// dependency slot and declaration path, so it is a pure function of the
/// package's sources, what its manifest claims it is, and its dependencies'
/// interfaces.
#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct EmittedPackage {
    pub unit: CompilationUnit,
    pub record: PackageRecord,
    pub tail: Option<InitTail>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_s_imports_follow_its_table_into_deterministic_form() {
        // Slots as an emitter hands them out: `zeta` first, then `alpha`.
        let mut dependencies = Dependencies::default();
        let zeta = dependencies.add_direct(Name::new("zeta"), [1; 32]);
        let alpha = dependencies.add_direct(Name::new("alpha"), [2; 32]);
        let import = |dep: DepSlot, name: &str| ImportEntry {
            key: DeclKey {
                dep,
                path: DeclPath::Class(ItemPath::new(Vec::new(), Name::new(name))),
            },
        };
        let unit = CompilationUnit {
            dependencies,
            object_imports: vec![import(zeta, "z"), import(DepSlot::SELF, "own")],
            global_imports: vec![import(alpha, "a")],
            ..CompilationUnit::default()
        }
        .in_deterministic_form();

        assert_eq!(unit.dependencies.arrangement_fault(), None);
        let digest_of = |entry: &ImportEntry| match unit.dependencies.get(entry.key.dep) {
            Some(Locator::Package { digest, .. }) => Some(digest[0]),
            Some(Locator::Prelude(_)) | None => None,
        };
        assert_eq!(digest_of(&unit.object_imports[0]), Some(1));
        assert_eq!(unit.object_imports[1].key.dep, DepSlot::SELF);
        assert_eq!(digest_of(&unit.global_imports[0]), Some(2));
        // `alpha` sorts first, so both slots moved.
        assert_eq!(unit.global_imports[0].key.dep, DepSlot(1));
        assert_eq!(unit.object_imports[0].key.dep, DepSlot(2));
    }
}
