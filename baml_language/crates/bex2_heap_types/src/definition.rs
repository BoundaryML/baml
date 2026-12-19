use std::{fmt::Debug, hash::Hash, marker::PhantomData};

use borsh::{BorshDeserialize, BorshSerialize};

use crate::FixupValue;

#[derive(Debug)]
pub struct Definition<Contents, Outside> {
    pub align: usize,
    pub contents: Contents,
    pub fixups: Vec<(usize, Fixup<Outside>)>,
}

impl<Contents, Outside> Definition<Contents, Outside> {
    pub fn fixups_fit(&self, size: usize) -> bool {
        let mut spans: Vec<(usize, usize)> = (self.fixups.iter())
            .map(|(offset, fixup)| (*offset, fixup.size()))
            .collect();
        spans.sort_unstable();
        let mut end = 0;
        spans.into_iter().all(|(offset, len)| {
            let apart = offset >= end;
            let Some(next) = offset.checked_add(len) else {
                return false;
            };
            end = next;
            apart && end <= size
        })
    }
}

pub type Fixup<Outside> = FixupValue<Symbol<Outside>, ImageTextId>;

pub trait DefinitionSink {
    type Outside;

    fn reserve(&mut self) -> IdIn<section::Data>;

    fn define(&mut self, id: IdIn<section::Data>, definition: Definition<Vec<u8>, Self::Outside>);

    fn text(&mut self, text: &str) -> ImageTextId;

    fn push(&mut self, definition: Definition<Vec<u8>, Self::Outside>) -> IdIn<section::Data> {
        let id = self.reserve();
        self.define(id, definition);
        id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IdIn<S> {
    index: usize,
    section: PhantomData<fn() -> S>,
}

impl<S> IdIn<S> {
    pub const fn new(index: usize) -> Self {
        Self {
            index,
            section: PhantomData,
        }
    }

    pub const fn index(self) -> usize {
        self.index
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AllocationId {
    section: ImageSection,
    index: usize,
}

impl AllocationId {
    pub const fn section(self) -> ImageSection {
        self.section
    }

    pub const fn index(self) -> usize {
        self.index
    }
}

impl<S: InSection> From<IdIn<S>> for AllocationId {
    fn from(id: IdIn<S>) -> Self {
        Self {
            section: S::SECTION,
            index: id.index,
        }
    }
}

pub mod section {
    use super::{ImageSection, InSection};

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ReadOnly {}

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Text {}

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Data {}

    impl InSection for ReadOnly {
        const SECTION: ImageSection = ImageSection::ReadOnly;
    }

    impl InSection for Text {
        const SECTION: ImageSection = ImageSection::Text;
    }

    impl InSection for Data {
        const SECTION: ImageSection = ImageSection::Data;
    }
}

pub trait InSection: Debug + Copy + Eq + Hash {
    const SECTION: ImageSection;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ImageSection {
    ReadOnly,
    Text,
    Data,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Symbol<Outside, Id = AllocationId> {
    Defined(Id),
    External(Outside),
}

pub type DeclarationSymbol<Outside> = Symbol<Outside, IdIn<section::Data>>;

impl<Outside, S: InSection> From<Symbol<Outside, IdIn<S>>> for Symbol<Outside> {
    fn from(symbol: Symbol<Outside, IdIn<S>>) -> Self {
        match symbol {
            Symbol::Defined(id) => Self::Defined(id.into()),
            Symbol::External(outside) => Self::External(outside),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageTextId(pub u32);
