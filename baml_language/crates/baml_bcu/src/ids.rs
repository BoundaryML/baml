use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    io::{Read, Write},
    marker::PhantomData,
};

use baml_type::WireName;
use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeDef {}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Global {}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Func {}

/// Zero-cost typed `u32` index into a [`SymbolTable`] of kind `K`.
///
/// Serializes with Borsh as a plain 4-byte `u32`.
#[repr(transparent)]
pub struct Id<K>(pub u32, PhantomData<K>);

impl<K> Id<K> {
    pub const fn new(raw: u32) -> Self {
        Self(raw, PhantomData)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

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

impl<K> fmt::Debug for Id<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Id({})", self.0)
    }
}

/// The impls a derive would give a newtype over `$inner` tagged by a
/// `PhantomData<K>`, without bounding the uninhabited tag `K`.
macro_rules! tagged_newtype_impls {
    ($ty:ident($inner:ty)) => {
        impl<K> PartialEq for $ty<K> {
            fn eq(&self, other: &Self) -> bool {
                self.0 == other.0
            }
        }

        impl<K> Eq for $ty<K> {}

        impl<K> PartialOrd for $ty<K> {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        impl<K> Ord for $ty<K> {
            fn cmp(&self, other: &Self) -> Ordering {
                self.0.cmp(&other.0)
            }
        }

        impl<K> Hash for $ty<K> {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.0.hash(state);
            }
        }

        impl<K> BorshSerialize for $ty<K> {
            fn serialize<W: Write>(&self, writer: &mut W) -> std::io::Result<()> {
                BorshSerialize::serialize(&self.0, writer)
            }
        }

        impl<K> BorshDeserialize for $ty<K> {
            fn deserialize_reader<R: Read>(reader: &mut R) -> std::io::Result<Self> {
                Ok(Self(<$inner>::deserialize_reader(reader)?, PhantomData))
            }
        }
    };
}

tagged_newtype_impls!(Id(u32));
tagged_newtype_impls!(WireRef(WireName));

#[repr(transparent)]
pub struct WireRef<K>(pub WireName, PhantomData<K>);

impl<K> WireRef<K> {
    pub const fn new(name: WireName) -> Self {
        Self(name, PhantomData)
    }

    pub const fn wire_name(&self) -> &WireName {
        &self.0
    }
}

impl<K> Clone for WireRef<K> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), PhantomData)
    }
}

impl<K> fmt::Debug for WireRef<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("WireRef").field(&self.0).finish()
    }
}

pub type TypeDefId = Id<TypeDef>;

pub type GlobalId = Id<Global>;

pub type FuncId = Id<Func>;

pub type TypeDefRef = WireRef<TypeDef>;

pub type GlobalRef = WireRef<Global>;

#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct BcuFileId(pub u32);

impl BcuFileId {
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct BcuSpan {
    pub file: BcuFileId,
    pub start: u32,
    pub end: u32,
}

impl BcuSpan {
    pub const fn new(file: BcuFileId, start: u32, end: u32) -> Self {
        Self { file, start, end }
    }
}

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
    pub const fn new() -> Self {
        Self {
            locals: Vec::new(),
            imports: Vec::new(),
            _kind: PhantomData,
        }
    }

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

    pub fn locals(&self) -> &[Local] {
        &self.locals
    }

    pub fn locals_mut(&mut self) -> &mut [Local] {
        &mut self.locals
    }

    pub fn imports(&self) -> &[Import] {
        &self.imports
    }

    pub(crate) fn imports_mut(&mut self) -> &mut Vec<Import> {
        &mut self.imports
    }

    pub fn local_len(&self) -> usize {
        self.locals.len()
    }

    pub fn import_len(&self) -> usize {
        self.imports.len()
    }

    pub fn len(&self) -> usize {
        self.locals.len() + self.imports.len()
    }

    pub fn is_empty(&self) -> bool {
        self.locals.is_empty() && self.imports.is_empty()
    }

    pub fn is_local(&self, id: Id<K>) -> bool {
        id.as_usize() < self.locals.len()
    }

    pub fn is_import(&self, id: Id<K>) -> bool {
        let idx = id.as_usize();
        idx >= self.locals.len() && idx < self.len()
    }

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

    pub fn get_local(&self, id: Id<K>) -> Option<&Local> {
        self.locals.get(id.as_usize())
    }

    pub fn get_import(&self, id: Id<K>) -> Option<&Import> {
        id.as_usize()
            .checked_sub(self.locals.len())
            .and_then(|import_idx| self.imports.get(import_idx))
    }

    pub fn iter_locals(&self) -> impl Iterator<Item = (Id<K>, &Local)> {
        self.locals
            .iter()
            .enumerate()
            .map(|(idx, local)| (Id::new(u32::try_from(idx).expect("fits u32")), local))
    }

    pub fn iter_imports(&self) -> impl Iterator<Item = (Id<K>, &Import)> {
        let base = self.locals.len();
        self.imports.iter().enumerate().map(move |(idx, import)| {
            (
                Id::new(u32::try_from(base + idx).expect("fits u32")),
                import,
            )
        })
    }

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

const _: () = {
    const fn assert_head<T: baml_type::Head + Copy + BorshSerialize + BorshDeserialize>() {}
    assert_head::<TypeDefId>();
};
