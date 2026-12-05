//! Zero-cost typed symbol indices, wire references, spans, and local-first
//! partitioned symbol tables for `.bcu` modules.

use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    io::{Read, Write},
    marker::PhantomData,
};

use baml_type::WireName;
use borsh::{BorshDeserialize, BorshSerialize};

/// Uninhabited marker tag for nominal type definitions (`Class`, `Enum`,
/// `Interface`, `RecursiveTypeAlias`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeDef {}

/// Uninhabited marker tag for top-level global value slots (`const` / `let`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Global {}

/// Uninhabited marker tag for local and imported callables.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Func {}

/// Zero-cost typed `u32` index into a [`SymbolTable`] of kind `K`.
///
/// Serializes with Borsh as a plain 4-byte `u32`.
#[repr(transparent)]
pub struct Id<K>(pub u32, PhantomData<K>);

impl<K> Id<K> {
    /// Construct a typed index from its raw `u32` slot.
    pub const fn new(raw: u32) -> Self {
        Self(raw, PhantomData)
    }

    /// Raw `u32` slot number.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// Slot number as a `usize` for slice indexing.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

impl<K> Copy for Id<K> {}

impl<K> Clone for Id<K> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<K> PartialEq for Id<K> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<K> Eq for Id<K> {}

impl<K> PartialOrd for Id<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for Id<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl<K> Hash for Id<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<K> fmt::Debug for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Id({})", self.0)
    }
}

impl<K> BorshSerialize for Id<K> {
    fn serialize<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.0, writer)
    }
}

impl<K> BorshDeserialize for Id<K> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> std::io::Result<Self> {
        Ok(Self::new(u32::deserialize_reader(reader)?))
    }
}

/// Zero-cost typed [`WireName`] reference for imported items of kind `K`.
#[repr(transparent)]
pub struct WireRef<K>(pub WireName, PhantomData<K>);

impl<K> WireRef<K> {
    /// Wrap a [`WireName`] as a typed reference of kind `K`.
    pub const fn new(name: WireName) -> Self {
        Self(name, PhantomData)
    }

    /// Borrow the underlying [`WireName`].
    pub const fn wire_name(&self) -> &WireName {
        &self.0
    }

    /// Unwrap the underlying [`WireName`].
    pub fn into_wire_name(self) -> WireName {
        self.0
    }
}

impl<K> Clone for WireRef<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<K> PartialEq for WireRef<K> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<K> Eq for WireRef<K> {}

impl<K> PartialOrd for WireRef<K> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<K> Ord for WireRef<K> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl<K> Hash for WireRef<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl<K> fmt::Debug for WireRef<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("WireRef").field(&self.0).finish()
    }
}

impl<K> BorshSerialize for WireRef<K> {
    fn serialize<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.0, writer)
    }
}

impl<K> BorshDeserialize for WireRef<K> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> std::io::Result<Self> {
        Ok(Self::new(WireName::deserialize_reader(reader)?))
    }
}

/// Typed index into [`crate::BcuModule::type_defs`].
pub type TypeDefId = Id<TypeDef>;

/// Typed index into [`crate::BcuModule::globals`].
pub type GlobalId = Id<Global>;

/// Typed index into [`crate::BcuModule::funcs`].
pub type FuncId = Id<Func>;

/// Imported nominal type definition reference.
pub type TypeDefRef = WireRef<TypeDef>;

/// Imported top-level global value reference.
pub type GlobalRef = WireRef<Global>;

/// Index into [`crate::BcuModule::files`] (package-relative source file paths).
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct BcuFileId(pub u32);

impl BcuFileId {
    /// Construct a file ID from a raw index.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Raw `u32` file index.
    pub const fn raw(self) -> u32 {
        self.0
    }

    /// File index as a `usize`.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Salsa-free source span inside a [`crate::BcuModule`].
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct BcuSpan {
    /// Source file index into [`crate::BcuModule::files`].
    pub file: BcuFileId,
    /// Inclusive UTF-8 byte offset within `file`.
    pub start: u32,
    /// Exclusive UTF-8 byte offset within `file`.
    pub end: u32,
}

impl BcuSpan {
    /// Construct a span covering `[start, end)` in `file`.
    pub const fn new(file: BcuFileId, start: u32, end: u32) -> Self {
        Self { file, start, end }
    }
}

/// Borrowed view of an entry looked up from a [`SymbolTable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableEntry<'a, L, I> {
    Local(&'a L),
    Import(&'a I),
}

/// Local-first partitioned symbol table addressed by [`Id<K>`].
///
/// Indices `0..locals.len()` name local definitions; indices
/// `locals.len()..(locals.len() + imports.len())` name imported entries.
/// Keeping locals contiguous at the start lets the linker assign global IDs
/// via O(packages) prefix sums and lets `Session.eval` submissions import
/// earlier `DepSlot::SELF` items without conflating locality with dependency
/// slots.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolTable<K, Local, Import> {
    locals: Vec<Local>,
    imports: Vec<Import>,
    _kind: PhantomData<K>,
}

impl<K, Local, Import> Default for SymbolTable<K, Local, Import> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, Local, Import> SymbolTable<K, Local, Import> {
    /// Create an empty symbol table.
    pub const fn new() -> Self {
        Self {
            locals: Vec::new(),
            imports: Vec::new(),
            _kind: PhantomData,
        }
    }

    /// Build a symbol table directly from pre-partitioned local and import lists.
    pub fn from_parts(locals: Vec<Local>, imports: Vec<Import>) -> Self {
        assert!(
            u32::try_from(locals.len().saturating_add(imports.len())).is_ok(),
            "SymbolTable length exceeds u32::MAX"
        );
        Self {
            locals,
            imports,
            _kind: PhantomData,
        }
    }

    /// Borrow all local definitions in index order (`0..local_len()`).
    pub fn locals(&self) -> &[Local] {
        &self.locals
    }

    /// Mutably borrow all local definitions in index order.
    pub fn locals_mut(&mut self) -> &mut [Local] {
        &mut self.locals
    }

    /// Borrow all imported entries in index order (`local_len()..len()`).
    pub fn imports(&self) -> &[Import] {
        &self.imports
    }

    /// Mutably borrow all imported entries in index order.
    pub fn imports_mut(&mut self) -> &mut [Import] {
        &mut self.imports
    }

    /// Number of local definitions in this table.
    pub fn local_len(&self) -> usize {
        self.locals.len()
    }

    /// Number of imported entries in this table.
    pub fn import_len(&self) -> usize {
        self.imports.len()
    }

    /// Total number of entries (`local_len() + import_len()`).
    pub fn len(&self) -> usize {
        self.locals.len() + self.imports.len()
    }

    /// Whether the table contains neither locals nor imports.
    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.imports.is_empty()
    }

    /// Whether `id` is a valid index within this table.
    pub fn contains(&self, id: Id<K>) -> bool {
        id.as_usize() < self.len()
    }

    /// Whether `id` refers to a local definition (`id < local_len()`).
    pub fn is_local(&self, id: Id<K>) -> bool {
        id.as_usize() < self.locals.len()
    }

    /// Whether `id` refers to an imported entry (`local_len() <= id < len()`).
    pub fn is_import(&self, id: Id<K>) -> bool {
        let idx = id.as_usize();
        idx >= self.locals.len() && idx < self.len()
    }

    /// Look up `id` as either a local definition or an import.
    pub fn get(&self, id: Id<K>) -> Option<TableEntry<'_, Local, Import>> {
        let idx = id.as_usize();
        if let Some(local) = self.locals.get(idx) {
            Some(TableEntry::Local(local))
        } else {
            self.imports
                .get(idx - self.locals.len())
                .map(TableEntry::Import)
        }
    }

    /// Look up `id` only if it is a local definition.
    pub fn get_local(&self, id: Id<K>) -> Option<&Local> {
        self.locals.get(id.as_usize())
    }

    /// Mutably look up `id` only if it is a local definition.
    pub fn get_local_mut(&mut self, id: Id<K>) -> Option<&mut Local> {
        self.locals.get_mut(id.as_usize())
    }

    /// Look up `id` only if it is an imported entry.
    pub fn get_import(&self, id: Id<K>) -> Option<&Import> {
        id.as_usize()
            .checked_sub(self.locals.len())
            .and_then(|import_idx| self.imports.get(import_idx))
    }

    /// Iterate over all local definitions paired with their [`Id<K>`].
    pub fn iter_locals(&self) -> impl Iterator<Item = (Id<K>, &Local)> {
        self.locals
            .iter()
            .enumerate()
            .map(|(idx, local)| (Id::new(u32::try_from(idx).expect("fits u32")), local))
    }

    /// Iterate over all imported entries paired with their [`Id<K>`].
    pub fn iter_imports(&self) -> impl Iterator<Item = (Id<K>, &Import)> {
        let base = self.locals.len();
        self.imports.iter().enumerate().map(move |(idx, import)| {
            (
                Id::new(u32::try_from(base + idx).expect("fits u32")),
                import,
            )
        })
    }

    /// Append a local definition and return its assigned [`Id<K>`].
    ///
    /// Locals must all be pushed before any imports are added so existing
    /// import IDs are never shifted.
    pub fn push_local(&mut self, local: Local) -> Id<K> {
        assert!(
            self.imports.is_empty(),
            "SymbolTable::push_local called after imports were already added"
        );
        let id =
            u32::try_from(self.locals.len()).expect("SymbolTable local count exceeds u32::MAX");
        self.locals.push(local);
        Id::new(id)
    }

    /// Append an imported entry and return its assigned [`Id<K>`].
    pub fn push_import(&mut self, import: Import) -> Id<K> {
        let id = u32::try_from(self.len()).expect("SymbolTable total count exceeds u32::MAX");
        self.imports.push(import);
        Id::new(id)
    }
}

impl<K, Local: BorshSerialize, Import: BorshSerialize> BorshSerialize
    for SymbolTable<K, Local, Import>
{
    fn serialize<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
        BorshSerialize::serialize(&self.locals, writer)?;
        BorshSerialize::serialize(&self.imports, writer)?;
        Ok(())
    }
}

impl<K, Local: BorshDeserialize, Import: BorshDeserialize> BorshDeserialize
    for SymbolTable<K, Local, Import>
{
    fn deserialize_reader<R: Read>(reader: &mut R) -> std::io::Result<Self> {
        let locals = Vec::<Local>::deserialize_reader(reader)?;
        let imports = Vec::<Import>::deserialize_reader(reader)?;
        if u32::try_from(locals.len().saturating_add(imports.len())).is_err() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "SymbolTable length exceeds u32::MAX",
            ));
        }
        Ok(Self {
            locals,
            imports,
            _kind: PhantomData,
        })
    }
}

// Compile-time check: `TypeDefId` satisfies `baml_type::Head`, `Copy`, and Borsh.
const _: () = {
    const fn assert_head<T: baml_type::Head + Copy + BorshSerialize + BorshDeserialize>() {}
    assert_head::<TypeDefId>();
};
