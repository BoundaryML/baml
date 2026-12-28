//! Laying an arena out: giving every definition its place in its section,
//! and listing every fixup at its place.

use std::{convert::Infallible, marker::PhantomData};

use bex2_heap_types::{
    AllocationId, Definition, FixupValue, IdIn, ImageExtents, ImageSection, InSection, Symbol,
    section,
};

use super::{
    ArenaDefinition, DataContents, ImageAddress, ImageFixup, ImageTarget, LaidOutImage, Section,
};

/// A function's machine code, as far as laying an arena out is concerned:
/// how long it is, and what its bytes are once everything has a place.
///
/// How far apart the sections end up is only something code cares about,
/// so nothing here says: code that encodes distances knows it for itself.
pub trait ImageCode: Sized {
    type Error;

    /// How many bytes of the text it takes.
    fn size(&self) -> usize;

    /// Its bytes, for being `function` in an arena laid out as `layout`
    /// says. There are as many of them as [`Self::size`] said: the layout
    /// was made from that.
    fn into_bytes(
        self,
        function: IdIn<section::Text>,
        layout: &ImageLayout,
    ) -> Result<Vec<u8>, Self::Error>;
}

/// An arena with no code in it.
impl ImageCode for Infallible {
    type Error = Infallible;

    fn size(&self) -> usize {
        match *self {}
    }

    fn into_bytes(self, _: IdIn<section::Text>, _: &ImageLayout) -> Result<Vec<u8>, Infallible> {
        match self {}
    }
}

/// Where each definition of an arena is in its image.
#[derive(Debug)]
pub struct ImageLayout {
    text: SectionLayout,
    read_only: SectionLayout,
    data: SectionLayout,
}

impl ImageLayout {
    /// Lays `arena` out: the image, and where each definition went in it.
    ///
    /// Definitions are placed in the order they were named. In the data,
    /// the ones that are zeros follow the ones with contents, so that they
    /// are the end of the section and take no bytes in the image.
    ///
    /// What is outside the arena is named as whoever defined the arena
    /// named it. A name that is past what the arena holds is an error: it
    /// was given by another arena.
    pub fn lay_out<Code: ImageCode, Outside: Copy>(
        arena: ArenaDefinition<Code, Outside>,
    ) -> Result<(LaidOutImage<Outside>, Self), LayOutError<Code::Error>> {
        let text = Defined::new(arena.text)?;
        let read_only = Defined::new(arena.read_only)?;
        let data = Defined::new(arena.data)?;
        let layout = Self {
            text: SectionLayout::new(&text)?,
            read_only: SectionLayout::new(&read_only)?,
            data: SectionLayout::new(&data)?,
        };

        let fixups: Vec<_> = (layout.fixups(&text))
            .chain(layout.fixups(&read_only))
            .chain(layout.fixups(&data))
            .collect::<Result<_, _>>()?;
        // One more than the largest offset any of them names.
        let own_tags = (fixups.iter())
            .filter_map(|fixup| match fixup.value {
                FixupValue::OwnTag { offset } => Some(offset),
                FixupValue::Address { .. }
                | FixupValue::Arena
                | FixupValue::String(_)
                | FixupValue::Template(_)
                | FixupValue::Realized(_)
                | FixupValue::ForeignTag(_)
                | FixupValue::OwnGlobal { .. }
                | FixupValue::ForeignGlobal(_)
                | FixupValue::OwnTypeIndex(_)
                | FixupValue::OwnPackageId
                | FixupValue::DependencyPackageId(_) => None,
            })
            .max()
            .map_or(Some(0), |largest| largest.checked_add(1))
            .ok_or(LayOutError::TooLarge)?;

        let image = LaidOutImage {
            text: layout.bytes(text)?,
            read_only: layout.bytes(read_only)?,
            data: layout.bytes(data)?,
            zeroed: layout.data.zeroed as u64,
            fixups,
            texts: arena.texts,
            types: (arena.types.into_iter())
                .map(|ty| ty.try_map_head(|head| layout.target(head)))
                .collect::<Result<_, _>>()?,
            own_tags,
            packages: (arena.packages.into_iter())
                .map(|package| layout.address(package))
                .collect::<Result<_, _>>()?,
        };
        Ok((image, layout))
    }

    /// Where `allocation` is.
    pub fn address(
        &self,
        allocation: impl Into<AllocationId>,
    ) -> Result<ImageAddress, NotOfTheArena> {
        let allocation = allocation.into();
        let section = allocation.section();
        match self.section(section).offsets.get(allocation.index()) {
            Some(&offset) => Ok(ImageAddress {
                section,
                offset: offset as u64,
            }),
            None => Err(NotOfTheArena(allocation)),
        }
    }

    /// The size of each section.
    pub fn extents(&self) -> ImageExtents {
        ImageExtents {
            read_only: self.read_only.len() as u64,
            text: self.text.len() as u64,
            data: self.data.len() as u64,
        }
    }

    const fn section(&self, section: ImageSection) -> &SectionLayout {
        match section {
            ImageSection::ReadOnly => &self.read_only,
            ImageSection::Text => &self.text,
            ImageSection::Data => &self.data,
        }
    }

    /// What `symbol` is called once the arena is laid out.
    fn target<Outside, Id: Into<AllocationId>>(
        &self,
        symbol: Symbol<Outside, Id>,
    ) -> Result<ImageTarget<Outside>, NotOfTheArena> {
        Ok(match symbol {
            Symbol::Defined(allocation) => ImageTarget::Image(self.address(allocation)?),
            Symbol::External(external) => ImageTarget::Outside(external),
        })
    }

    /// The fixups that the definitions of `section` hold, each at its
    /// place in the image.
    fn fixups<'a, S: InSection, C, Outside: Copy>(
        &'a self,
        section: &'a Defined<S, C, Outside>,
    ) -> impl Iterator<Item = Result<ImageFixup<Outside>, NotOfTheArena>> + 'a {
        let placed = self.section(S::SECTION);
        assert_eq!(placed.offsets.len(), section.definitions.len());
        (placed.offsets.iter().zip(&section.definitions)).flat_map(move |(&at, definition)| {
            (definition.fixups.iter()).map(move |&(offset, fixup)| {
                Ok(ImageFixup {
                    at: ImageAddress {
                        section: S::SECTION,
                        offset: (at + offset) as u64,
                    },
                    value: fixup.try_map_target(|symbol| self.target(symbol))?,
                })
            })
        })
    }

    /// The bytes of `section` in the image: those of each of its
    /// definitions that has any, at its place, and zeros between them.
    fn bytes<S: InSection, C: Contents<S, E>, E, Outside>(
        &self,
        section: Defined<S, C, Outside>,
    ) -> Result<Vec<u8>, LayOutError<E>> {
        let placed = self.section(S::SECTION);
        assert_eq!(placed.offsets.len(), section.definitions.len());
        let mut image = vec![0; placed.initialized];

        for (index, (&offset, definition)) in
            (placed.offsets.iter().zip(section.definitions)).enumerate()
        {
            if let Extent::Bytes(len) = definition.contents.extent() {
                // In bounds: it was placed inside the section for `len`
                // bytes.
                (definition.contents).write(IdIn::new(index), self, &mut image[offset..][..len])?;
            }
        }
        Ok(image)
    }
}

/// A section every name of which is defined, as something an image can
/// hold.
struct Defined<S, C, Outside> {
    /// By the number of its name.
    definitions: Vec<Definition<C, Outside>>,
    section: PhantomData<fn() -> S>,
}

impl<S: InSection, C, Outside> Defined<S, C, Outside> {
    /// An alignment something in an image can have is a power of two of at
    /// most [`ImageExtents::MAX_ALIGN`]. A section starts at a multiple of
    /// that, so an offset in it is aligned exactly when its address is.
    fn new<E>(section: Section<S, C, Outside>) -> Result<Self, LayOutError<E>>
    where
        C: Contents<S, E>,
    {
        let definitions = (section.into_iter().enumerate())
            .map(|(index, definition)| {
                let allocation = AllocationId::from(IdIn::<S>::new(index));
                let definition = definition.ok_or(LayOutError::Undefined(allocation))?;
                let align = definition.align;
                if !(align.is_power_of_two() && align as u64 <= ImageExtents::MAX_ALIGN) {
                    return Err(LayOutError::Alignment { allocation, align });
                }
                if !definition.fixups_fit(definition.contents.extent().size()) {
                    return Err(LayOutError::FixupOutOfPlace(allocation));
                }
                Ok(definition)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            definitions,
            section: PhantomData,
        })
    }
}

/// How much of its section a definition takes.
#[derive(Clone, Copy)]
enum Extent {
    /// This many bytes, which are in the image.
    Bytes(usize),
    /// This many bytes of zeros, which are not.
    Zeros(usize),
}

impl Extent {
    /// How many bytes, whether or not they are in the image.
    const fn size(self) -> usize {
        match self {
            Self::Bytes(size) | Self::Zeros(size) => size,
        }
    }
}

/// What the section `S` holds, which takes some of it.
///
/// `E` is what can be wrong with an arena's code.
trait Contents<S, E>: Sized {
    /// How much of its section it takes.
    fn extent(&self) -> Extent;

    /// Writes its bytes in the image, for being `allocation` in an arena
    /// laid out as `layout` says.
    ///
    /// Only something whose [`Self::extent`] is [`Extent::Bytes`] is asked,
    /// and `into` is that many bytes: the ones the layout gave it.
    fn write(
        self,
        allocation: IdIn<S>,
        layout: &ImageLayout,
        into: &mut [u8],
    ) -> Result<(), LayOutError<E>>;
}

impl<Code: ImageCode> Contents<section::Text, Code::Error> for Code {
    fn extent(&self) -> Extent {
        Extent::Bytes(self.size())
    }

    fn write(
        self,
        function: IdIn<section::Text>,
        layout: &ImageLayout,
        into: &mut [u8],
    ) -> Result<(), LayOutError<Code::Error>> {
        let bytes = (self.into_bytes(function, layout))
            .map_err(|error| LayOutError::Code { function, error })?;
        // Fails if it is not as long as it said it would be.
        into.copy_from_slice(&bytes);
        Ok(())
    }
}

impl<S, E> Contents<S, E> for Vec<u8> {
    fn extent(&self) -> Extent {
        Extent::Bytes(self.len())
    }

    fn write(self, _: IdIn<S>, _: &ImageLayout, into: &mut [u8]) -> Result<(), LayOutError<E>> {
        into.copy_from_slice(&self);
        Ok(())
    }
}

impl<S, E> Contents<S, E> for DataContents {
    fn extent(&self) -> Extent {
        match self {
            Self::Bytes(bytes) => Extent::Bytes(bytes.len()),
            Self::Zeros(size) => Extent::Zeros(*size),
        }
    }

    fn write(self, _: IdIn<S>, _: &ImageLayout, into: &mut [u8]) -> Result<(), LayOutError<E>> {
        match self {
            Self::Bytes(bytes) => into.copy_from_slice(&bytes),
            // Not asked: zeros have no bytes in the image.
            Self::Zeros(_) => {}
        }
        Ok(())
    }
}

/// Where each definition of one section is in it.
#[derive(Debug)]
struct SectionLayout {
    /// The offset of each definition, by its number.
    offsets: Vec<usize>,
    /// How many bytes of the section are in the image.
    initialized: usize,
    /// How many bytes of zeros follow those, which are not.
    zeroed: usize,
}

impl SectionLayout {
    /// Places each definition of `section`. The ones with bytes come
    /// first, in the order they were named, then the ones that are zeros.
    fn new<S, C: Contents<S, E>, E, Outside>(
        section: &Defined<S, C, Outside>,
    ) -> Result<Self, LayOutError<E>> {
        let mut run = Run::default();
        // Zeros have no place until everything with bytes has one.
        let mut offsets = (section.definitions.iter())
            .map(|definition| match definition.contents.extent() {
                Extent::Bytes(size) => run.push(definition.align, size),
                Extent::Zeros(_) => Some(0),
            })
            .collect::<Option<Vec<_>>>()
            .ok_or(LayOutError::TooLarge)?;
        let initialized = run.end;
        for (definition, offset) in section.definitions.iter().zip(&mut offsets) {
            if let Extent::Zeros(size) = definition.contents.extent() {
                *offset = (run.push(definition.align, size)).ok_or(LayOutError::TooLarge)?;
            }
        }
        Ok(Self {
            offsets,
            initialized,
            zeroed: run.end - initialized,
        })
    }

    /// How long the section is.
    const fn len(&self) -> usize {
        self.initialized + self.zeroed
    }
}

/// Things placed one after another.
#[derive(Default)]
struct Run {
    /// The offset after the last of them.
    end: usize,
}

impl Run {
    /// Places something `size` bytes long and aligned to `align` after the
    /// last, and gives its offset. `None` if that is past what an offset
    /// can be.
    fn push(&mut self, align: usize, size: usize) -> Option<usize> {
        let offset = self.end.checked_next_multiple_of(align)?;
        self.end = offset.checked_add(size)?;
        Some(offset)
    }
}

/// Why an arena could not be laid out. `E` is what can be wrong with its
/// code.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LayOutError<E> {
    #[error("{0:?} was reserved and never defined")]
    Undefined(AllocationId),
    #[error(
        "the alignment of {allocation:?}, {align}, is not a power of two of at most {max}",
        max = ImageExtents::MAX_ALIGN
    )]
    Alignment {
        allocation: AllocationId,
        align: usize,
    },
    #[error("a fixup of {0:?} runs past its end or overlaps another")]
    FixupOutOfPlace(AllocationId),
    #[error("what was defined is too large for an arena image")]
    TooLarge,
    #[error("the code of {function:?} could not be made: {error}")]
    Code {
        function: IdIn<section::Text>,
        error: E,
    },
    #[error(transparent)]
    NotOfTheArena(#[from] NotOfTheArena),
}

/// A name the arena did not give: its number is past what its section
/// holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} is not a name of this arena")]
pub struct NotOfTheArena(pub AllocationId);

// Rust tests: laying an arena out is not something BAML code can do.
#[cfg(test)]
mod tests {
    use bex2_heap_types::{ImageTextId, ImageTypeId, TypeDesc};

    use super::*;
    use crate::{HostSymbol, ImageDependencyId};

    type CodeLess = ArenaDefinition<Infallible, HostSymbol>;

    const fn in_data(offset: u64) -> ImageAddress {
        ImageAddress {
            section: ImageSection::Data,
            offset,
        }
    }

    fn bytes(
        len: usize,
        fixups: Vec<(usize, bex2_heap_types::Fixup<HostSymbol>)>,
    ) -> Definition<DataContents, HostSymbol> {
        Definition {
            align: 8,
            contents: DataContents::Bytes(vec![0xaa; len]),
            fixups,
        }
    }

    #[test]
    fn an_arena_with_no_code_is_laid_out() {
        let mut arena = CodeLess::default();
        let name = arena.text("pkg");
        let outside = HostSymbol::Dependency(ImageDependencyId(0));
        let address = |target| FixupValue::Address { target, addend: 0 };

        // Two declarations that each hold the other's address.
        let package = arena.data.reserve();
        let class = arena.data.reserve();
        let ty = arena.type_desc(TypeDesc::Class {
            class: Symbol::Defined(class),
            type_args: Vec::new(),
        });
        let elsewhere = arena.type_desc(TypeDesc::Enum(Symbol::External(outside)));
        // A type is wider than an address, so each is last in what holds
        // it.
        let realized = FixupValue::Realized(ty);
        let template = FixupValue::Template(elsewhere);
        let class_len = 16 + realized.size();
        let package_len = 32 + template.size();
        arena.data.define(
            class,
            bytes(
                class_len,
                vec![
                    (0, FixupValue::OwnTag { offset: 2 }),
                    (8, address(Symbol::Defined(package.into()))),
                    (16, realized),
                ],
            ),
        );
        arena.data.define(
            package,
            bytes(
                package_len,
                vec![
                    (0, address(Symbol::External(outside))),
                    (8, FixupValue::String(name)),
                    (16, address(Symbol::Defined(class.into()))),
                    (24, FixupValue::Arena),
                    (32, template),
                ],
            ),
        );
        let constant = arena.read_only.push(Definition {
            align: 4,
            contents: b"constant".to_vec(),
            fixups: Vec::new(),
        });
        arena.packages.push(package);

        let (image, layout) = ImageLayout::lay_out(arena).unwrap();
        // In the order they were named, whatever order they were defined
        // in.
        assert_eq!(layout.address(package), Ok(in_data(0)));
        let class_at = package_len.next_multiple_of(8) as u64;
        assert_eq!(layout.address(class), Ok(in_data(class_at)));
        assert_eq!(layout.address(constant).unwrap().offset, 0);
        assert_eq!(image.read_only, b"constant");
        assert!(image.text.is_empty());
        assert_eq!(image.data.len() as u64, class_at + class_len as u64);
        assert_eq!(image.own_tags, 3);
        assert_eq!(image.packages, [in_data(0)]);
        assert_eq!(image.texts, ["pkg"]);

        let dependency = ImageTarget::Outside(HostSymbol::Dependency(ImageDependencyId(0)));
        let fixup = |at, value| ImageFixup {
            at: in_data(at),
            value,
        };
        let to = |target| FixupValue::Address { target, addend: 0 };
        assert_eq!(
            image.fixups,
            [
                fixup(0, to(dependency)),
                fixup(8, FixupValue::String(ImageTextId(0))),
                fixup(16, to(ImageTarget::Image(in_data(class_at)))),
                fixup(24, FixupValue::Arena),
                fixup(32, FixupValue::Template(ImageTypeId(1))),
                fixup(class_at, FixupValue::OwnTag { offset: 2 }),
                fixup(class_at + 8, to(ImageTarget::Image(in_data(0)))),
                fixup(class_at + 16, FixupValue::Realized(ImageTypeId(0))),
            ]
        );
        assert_eq!(
            image.types,
            [
                TypeDesc::Class {
                    class: ImageTarget::Image(in_data(class_at)),
                    type_args: Vec::new(),
                },
                TypeDesc::Enum(dependency),
            ]
        );
    }

    #[test]
    fn zeros_end_the_data_and_take_no_bytes() {
        let mut arena = CodeLess::default();
        let table = arena.data.push(Definition {
            align: 8,
            contents: DataContents::Zeros(24),
            fixups: Vec::new(),
        });
        let counter = arena.data.push(bytes(8, Vec::new()));

        let (image, layout) = ImageLayout::lay_out(arena).unwrap();
        assert_eq!(layout.address(counter), Ok(in_data(0)));
        assert_eq!(layout.address(table), Ok(in_data(8)));
        assert_eq!(image.data, [0xaa; 8]);
        assert_eq!(image.zeroed, 24);
        assert_eq!(
            image.extents(),
            Some(ImageExtents {
                read_only: 0,
                text: 0,
                data: 32,
            })
        );
        assert_eq!(layout.extents(), image.extents().unwrap());
    }

    #[test]
    fn what_cannot_be_laid_out_is_an_error() {
        let mut arena = CodeLess::default();
        let reserved = arena.data.reserve();
        assert_eq!(
            ImageLayout::lay_out(arena).unwrap_err(),
            LayOutError::Undefined(reserved.into())
        );

        let mut arena = CodeLess::default();
        let allocation = arena.data.push(Definition {
            align: 8192,
            contents: DataContents::Zeros(8),
            fixups: Vec::new(),
        });
        assert_eq!(
            ImageLayout::lay_out(arena).unwrap_err(),
            LayOutError::Alignment {
                allocation: allocation.into(),
                align: 8192,
            }
        );

        // A fixup past the end of what holds it, and two over each other.
        for fixups in [
            vec![(12, FixupValue::Arena)],
            vec![
                (0, FixupValue::Arena),
                (4, FixupValue::OwnTag { offset: 0 }),
            ],
        ] {
            let mut arena = CodeLess::default();
            let allocation = arena.data.push(bytes(16, fixups));
            assert_eq!(
                ImageLayout::lay_out(arena).unwrap_err(),
                LayOutError::FixupOutOfPlace(allocation.into())
            );
        }
    }

    #[test]
    fn a_name_of_another_arena_is_an_error() {
        // Three names, where the arena laid out has one.
        let mut other = CodeLess::default();
        other.data.reserve();
        other.data.reserve();
        let foreign = other.data.reserve();
        let not_of_the_arena = LayOutError::NotOfTheArena(NotOfTheArena(foreign.into()));

        // As what an address is of.
        let mut arena = CodeLess::default();
        let address = FixupValue::Address {
            target: Symbol::Defined(foreign.into()),
            addend: 0,
        };
        arena.data.push(bytes(8, vec![(0, address)]));
        assert_eq!(ImageLayout::lay_out(arena).unwrap_err(), not_of_the_arena);

        // As the declaration a type names.
        let mut arena = CodeLess::default();
        arena.data.push(bytes(8, Vec::new()));
        arena.type_desc(TypeDesc::Enum(Symbol::Defined(foreign)));
        assert_eq!(ImageLayout::lay_out(arena).unwrap_err(), not_of_the_arena);

        // As a package.
        let mut arena = CodeLess::default();
        arena.data.push(bytes(8, Vec::new()));
        arena.packages.push(foreign);
        assert_eq!(ImageLayout::lay_out(arena).unwrap_err(), not_of_the_arena);

        let mut arena = CodeLess::default();
        arena.data.push(bytes(8, Vec::new()));
        assert!(!arena.data.is_defined(foreign));
        let (_, layout) = ImageLayout::lay_out(arena).unwrap();
        assert_eq!(layout.address(foreign), Err(NotOfTheArena(foreign.into())));
    }
}
