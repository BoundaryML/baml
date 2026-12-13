//! An arena image: an arena's contents, laid out.
//!
//! A [`LaidOutImage`] is three runs of bytes (constants, machine code and
//! data), each definition at its place in its section. The data holds
//! declarations too, as the bytes they are in an arena.
//!
//! What cannot be written as bytes is in the image's [`ImageFixup`]s: each
//! is a place and what goes there. Placing an image is copying its
//! sections and writing each fixup. It involves no knowledge of any
//! processor's instructions, or of which declaration a place belongs to.
//!
//! Every arena is laid out this way, by [`ImageLayout::lay_out`]. What
//! differs is what is done with the result. A package made at run time is
//! an [`ArenaImage`], which the runtime places in an arena it maps. The
//! static program's is written into the executable, where the system
//! linker does what it can of the fixups.

mod definition;
mod layout;

use bex2_heap_types::{FixupValue, ImageExtents, ImageSection, ImageTextId, TypeDesc};
use borsh::{BorshDeserialize, BorshSerialize};
pub use definition::*;
pub use layout::*;

use crate::RuntimeSymbol;

/// An arena's contents, laid out.
///
/// `Outside` is how something outside the arena is named, by whoever
/// defined the arena.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LaidOutImage<Outside> {
    /// Constants. Not writable once placed.
    pub read_only: Vec<u8>,
    /// Machine code. Executable and not writable once placed.
    pub text: Vec<u8>,
    /// The initial contents of the data that has any. Stays writable.
    pub data: Vec<u8>,
    /// How many zero bytes of data follow [`Self::data`].
    pub zeroed: u64,
    /// The places whose contents are written when the image is placed.
    pub fixups: Vec<ImageFixup<Outside>>,
    /// The strings a [`FixupValue::String`] names.
    pub texts: Vec<String>,
    /// The types a [`FixupValue::Template`] or [`FixupValue::Realized`]
    /// names, each described in terms of the others and of the
    /// declarations it names.
    pub types: Vec<TypeDesc<ImageTarget<Outside>>>,
    /// How many type tags of its own the image needs: every
    /// [`FixupValue::OwnTag`] is the first of them plus an offset below
    /// this.
    pub own_tags: u32,
    /// Where the image's packages are, in the order whoever asked for the
    /// image named them. Everything else it declares is reached from
    /// them, or by the image's own code.
    pub packages: Vec<ImageAddress>,
}

impl<Outside> LaidOutImage<Outside> {
    /// The size of each section once placed, or `None` if one does not fit
    /// a `u64`.
    pub fn extents(&self) -> Option<ImageExtents> {
        Some(ImageExtents {
            read_only: self.read_only.len() as u64,
            text: self.text.len() as u64,
            data: (self.data.len() as u64).checked_add(self.zeroed)?,
        })
    }
}

/// An arena's contents as the runtime places them in an arena it maps.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ArenaImage {
    pub contents: LaidOutImage<HostSymbol>,
    /// Each edge from one of the image's packages to a package that is
    /// not in it. Whoever places the image supplies a package for each,
    /// and every [`HostSymbol::Dependency`] names one.
    pub dependencies: Vec<ImageDependency>,
}

/// A place in an image and what placing the image writes there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ImageFixup<Outside> {
    /// In the code, this is 8 bytes among the instructions, at any
    /// alignment.
    pub at: ImageAddress,
    pub value: FixupValue<ImageTarget<Outside>, ImageTextId>,
}

/// What an image names by where it is: what an address is the address
/// of, or the declaration a type names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ImageTarget<Outside> {
    /// A place in the image.
    Image(ImageAddress),
    Outside(Outside),
}

/// Something outside an [`ArenaImage`], of whatever it is placed into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum HostSymbol {
    Runtime(RuntimeSymbol),
    /// The package at the other end of an edge that leaves the image: the
    /// package itself, as the edge holds it.
    Dependency(ImageDependencyId),
}

/// An edge from one of an image's packages to a package that is not in
/// the image.
///
/// A package knows a dependency only by what it calls the edge, so that
/// and the package are all that identify one. Two of an image's packages
/// that depend on the same package have an edge each: nothing here says
/// they are the same.
///
/// An edge between two of the image's own packages is not one of these.
/// It is an address in the image.
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageDependency {
    /// Which of [`LaidOutImage::packages`] has the edge.
    pub package: u32,
    /// What that package calls it.
    pub edge: String,
}

/// One of [`ArenaImage::dependencies`], by its number among them. The
/// number means nothing outside the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageDependencyId(pub u32);

/// A place in an image: a byte offset from the start of a section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageAddress {
    pub section: ImageSection,
    pub offset: u64,
}

// Rust tests: an image is not something BAML code can make or read.
#[cfg(test)]
mod tests {
    use bex2_heap_types::ImageTypeId;

    use super::*;
    use crate::CRoutine;

    #[test]
    fn image_round_trips() {
        let at = |section, offset| ImageAddress { section, offset };
        let image = ArenaImage {
            contents: LaidOutImage {
                read_only: b"constant".to_vec(),
                text: vec![0xc0, 0x03, 0x5f, 0xd6],
                data: vec![0; 48],
                zeroed: 16,
                fixups: vec![
                    ImageFixup {
                        at: at(ImageSection::Data, 0),
                        value: FixupValue::Address {
                            target: ImageTarget::Outside(HostSymbol::Runtime(
                                RuntimeSymbol::CRoutine(CRoutine::Memcpy),
                            )),
                            addend: 0,
                        },
                    },
                    ImageFixup {
                        at: at(ImageSection::Data, 8),
                        value: FixupValue::Address {
                            target: ImageTarget::Image(at(ImageSection::Text, 0)),
                            addend: -4,
                        },
                    },
                    ImageFixup {
                        at: at(ImageSection::Data, 16),
                        value: FixupValue::Realized(ImageTypeId(1)),
                    },
                    ImageFixup {
                        at: at(ImageSection::Data, 40),
                        value: FixupValue::Address {
                            target: ImageTarget::Outside(HostSymbol::Dependency(
                                ImageDependencyId(0),
                            )),
                            addend: 0,
                        },
                    },
                    ImageFixup {
                        at: at(ImageSection::Data, 24),
                        value: FixupValue::String(ImageTextId(0)),
                    },
                    ImageFixup {
                        at: at(ImageSection::Data, 32),
                        value: FixupValue::OwnTag { offset: 1 },
                    },
                ],
                texts: vec!["name".to_owned()],
                types: vec![
                    TypeDesc::Int,
                    TypeDesc::Class {
                        class: ImageTarget::Image(at(ImageSection::Data, 0)),
                        type_args: vec![ImageTypeId(0)],
                    },
                ],
                own_tags: 2,
                packages: vec![at(ImageSection::Data, 0)],
            },
            dependencies: vec![ImageDependency {
                package: 0,
                edge: "http".to_owned(),
            }],
        };
        let bytes = borsh::to_vec(&image).unwrap();
        assert_eq!(borsh::from_slice::<ArenaImage>(&bytes).unwrap(), image);
        assert_eq!(
            image.contents.extents(),
            Some(ImageExtents {
                read_only: 8,
                text: 4,
                data: 64,
            })
        );
    }
}
