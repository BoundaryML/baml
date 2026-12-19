use std::{
    hash::{Hash, Hasher},
    marker::PhantomData,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FunctionMarker;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClassMarker;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct EnumMarker;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct InterfaceMarker;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeAliasMarker;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LetMarker;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImplMarker;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct LocalItemId<T> {
    packed: u32,
    _phantom: PhantomData<T>,
}

impl<T> std::fmt::Debug for LocalItemId<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LocalItemId({:#010x})", self.packed)
    }
}

impl<T> LocalItemId<T> {
    pub const fn new(hash: u16, index: u16) -> Self {
        Self {
            packed: ((hash as u32) << 16) | (index as u32),
            _phantom: PhantomData,
        }
    }

    pub const fn as_u32(self) -> u32 {
        self.packed
    }
}

pub fn hash_name(name: &baml_base::Name) -> u16 {
    use std::collections::hash_map::DefaultHasher;

    let mut hasher = DefaultHasher::new();
    name.hash(&mut hasher);
    #[allow(clippy::cast_possible_truncation)]
    let h = hasher.finish() as u16;
    h
}

pub fn hash_impl_key(iface_head: &baml_base::Name, for_head: &baml_base::Name) -> u16 {
    use std::collections::hash_map::DefaultHasher;

    let mut hasher = DefaultHasher::new();
    iface_head.hash(&mut hasher);
    for_head.hash(&mut hasher);
    #[expect(clippy::cast_possible_truncation)]
    let h = hasher.finish() as u16;
    h
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Function,
    Class,
    Enum,
    Interface,
    TypeAlias,
    Let,
    Impl,
}
