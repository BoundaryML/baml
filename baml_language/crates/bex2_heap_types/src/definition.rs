//! What an arena is defined from, before it is laid out.
//!
//! Whoever builds an arena image makes a [`Definition`] of each thing in
//! it, named by an [`IdIn`] its section until laying the image out gives
//! it an address. What a definition holds that is not bytes is a fixup, and
//! travels with it.
//!
//! This crate writes declarations as definitions, into whatever
//! [`DefinitionSink`] it is given. What an arena's definitions are kept in
//! and how they are laid out is not its concern.

use std::{fmt::Debug, hash::Hash, marker::PhantomData};

use borsh::{BorshDeserialize, BorshSerialize};

use crate::FixupValue;

/// Something in an arena: its alignment, what it holds, and the places in
/// it whose contents are written when the image is placed.
#[derive(Debug)]
pub struct Definition<Contents, Outside> {
    pub align: usize,
    pub contents: Contents,
    /// By byte offset from the start of the definition.
    pub fixups: Vec<(usize, Fixup<Outside>)>,
}

impl<Contents, Outside> Definition<Contents, Outside> {
    /// Whether every fixup is inside the definition, which is `size` bytes
    /// long, and apart from the others. Otherwise placing the image would
    /// write over a neighbour.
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

/// What goes at a place in a definition when the image is placed.
pub type Fixup<Outside> = FixupValue<Symbol<Outside>, ImageTextId>;

/// Where the definitions of an arena's data go as they are made.
///
/// A definition is made whole and handed over once. Two definitions can
/// each hold the address of the other, so a name can be had before what it
/// names: [`Self::reserve`], then [`Self::define`].
pub trait DefinitionSink {
    /// How something outside the arena is named.
    type Outside;

    /// A name among the data for what [`Self::define`] is given later.
    fn reserve(&mut self) -> IdIn<section::Data>;

    /// What `id` names, which is one of [`Self::reserve`]'s and is
    /// defined once.
    fn define(&mut self, id: IdIn<section::Data>, definition: Definition<Vec<u8>, Self::Outside>);

    /// The number of `text` among the arena's strings.
    fn text(&mut self, text: &str) -> ImageTextId;

    /// Something nothing needed to name before it was made.
    fn push(&mut self, definition: Definition<Vec<u8>, Self::Outside>) -> IdIn<section::Data> {
        let id = self.reserve();
        self.define(id, definition);
        id
    }
}

/// A definition of the section `S`, by its number in it.
///
/// Whatever keeps a section's definitions gives each the next number, and
/// nothing else makes one. A number says nothing of which arena it is of:
/// laying an arena out refuses one past what the arena holds, and cannot
/// tell one of another arena that is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IdIn<S> {
    index: usize,
    section: PhantomData<fn() -> S>,
}

impl<S> IdIn<S> {
    /// The name of the `index`th definition of a section, for what keeps
    /// the section's definitions to give.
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

/// A definition of any section, by its section and its number in it: what
/// an address can be the address of.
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

/// The sections, as types: which of them an [`IdIn`] is a name in.
pub mod section {
    use super::{ImageSection, InSection};

    /// The constants.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ReadOnly {}

    /// The machine code.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum Text {}

    /// Static data and declarations.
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

/// One of [`section`]'s types.
pub trait InSection: Debug + Copy + Eq + Hash {
    const SECTION: ImageSection;
}

/// One of the runs of bytes an arena image is laid out as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ImageSection {
    ReadOnly,
    Text,
    Data,
}

/// Something with an address.
///
/// `Id` is how something in the arena is named: by default anything in it,
/// and an [`IdIn`] one section where only that section's will do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Symbol<Outside, Id = AllocationId> {
    /// In the arena being defined.
    Defined(Id),
    /// Outside it, as whoever builds the image names such things. An
    /// arena that nothing is outside of has no such name.
    External(Outside),
}

/// A declaration: something in an arena's data, or outside the arena.
pub type DeclarationSymbol<Outside> = Symbol<Outside, IdIn<section::Data>>;

impl<Outside, S: InSection> From<Symbol<Outside, IdIn<S>>> for Symbol<Outside> {
    fn from(symbol: Symbol<Outside, IdIn<S>>) -> Self {
        match symbol {
            Symbol::Defined(id) => Self::Defined(id.into()),
            Symbol::External(outside) => Self::External(outside),
        }
    }
}

/// A string an image holds, by its number among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageTextId(pub u32);
