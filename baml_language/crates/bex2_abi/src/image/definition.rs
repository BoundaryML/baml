//! An arena before it is laid out: what each of its sections holds.
//!
//! Whoever builds an arena image puts everything in an [`ArenaDefinition`]:
//! machine code, constants, static data, and declarations written as the
//! bytes they are. Each is a [`Definition`], named by an [`IdIn`] its
//! section until laying the image out gives it an address.
//!
//! A definition is made whole and handed over once. Two definitions can
//! each hold the address of the other, so a name can be had before what it
//! names: [`Section::reserve`], then [`Section::define`].

use std::{collections::HashMap, hash::Hash, marker::PhantomData};

#[cfg(doc)]
use bex2_heap_types::FixupValue;
use bex2_heap_types::{
    DeclarationSymbol, Definition, DefinitionSink, IdIn, ImageSection, ImageTextId, ImageTypeId,
    InSection, TypeDesc, section,
};

/// Everything an arena image is made from.
///
/// `Code` is what a function's machine code is to whoever compiles it.
/// Nothing here looks inside it.
#[derive(Debug)]
pub struct ArenaDefinition<Code, Outside> {
    /// Machine code: executable and not writable once the image is placed.
    pub text: Section<section::Text, Code, Outside>,
    /// Constants: not writable once the image is placed.
    pub read_only: Section<section::ReadOnly, Vec<u8>, Outside>,
    /// Static data and declarations: stays writable.
    pub data: Section<section::Data, DataContents, Outside>,
    /// The strings a [`FixupValue::String`] names, each once.
    pub texts: Vec<String>,
    text_ids: HashMap<String, ImageTextId>,
    /// The types a [`FixupValue::Template`] or [`FixupValue::Realized`]
    /// names, each once. A type that names a declaration names one of the
    /// data's, or one outside the arena.
    pub types: Vec<TypeDesc<DeclarationSymbol<Outside>>>,
    type_ids: HashMap<TypeDesc<DeclarationSymbol<Outside>>, ImageTypeId>,
    /// The packages the arena declares, in the order whoever asked for
    /// them named them. Everything else it declares is reached from them
    /// or from its code.
    pub packages: Vec<IdIn<section::Data>>,
}

/// What the section `S` of an arena holds, in the order the names were
/// given.
#[derive(Debug)]
pub struct Section<S, Contents, Outside> {
    /// `None` is a name that was reserved and has not been defined yet.
    definitions: Vec<Option<Definition<Contents, Outside>>>,
    section: PhantomData<fn() -> S>,
}

impl<S, Contents, Outside> Default for Section<S, Contents, Outside> {
    fn default() -> Self {
        Self {
            definitions: Vec::new(),
            section: PhantomData,
        }
    }
}

impl<S: InSection, Contents, Outside> Section<S, Contents, Outside> {
    /// Which of an arena's sections this is.
    pub const fn kind(&self) -> ImageSection {
        S::SECTION
    }

    /// How many names it has given.
    pub const fn len(&self) -> usize {
        self.definitions.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }

    /// A name for what [`Self::define`] is given later.
    pub fn reserve(&mut self) -> IdIn<S> {
        self.definitions.push(None);
        IdIn::new(self.definitions.len() - 1)
    }

    /// What `id` names.
    ///
    /// # Panics
    /// If `id` is not a name this section gave, or has been defined
    /// already.
    pub fn define(&mut self, id: IdIn<S>, definition: Definition<Contents, Outside>) {
        let slot = &mut self.definitions[id.index()];
        assert!(slot.is_none(), "{id:?} is defined once");
        *slot = Some(definition);
    }

    /// Whether `id` has been defined yet. A name this section did not give
    /// has not.
    pub fn is_defined(&self, id: IdIn<S>) -> bool {
        (self.definitions.get(id.index())).is_some_and(Option::is_some)
    }

    /// Something nothing needed to name before it was made.
    pub fn push(&mut self, definition: Definition<Contents, Outside>) -> IdIn<S> {
        self.definitions.push(Some(definition));
        IdIn::new(self.definitions.len() - 1)
    }

    /// What each name it has given names, in the order it gave them.
    pub fn iter(&self) -> impl Iterator<Item = Option<&Definition<Contents, Outside>>> + '_ {
        self.definitions.iter().map(Option::as_ref)
    }
}

impl<S, Contents, Outside> IntoIterator for Section<S, Contents, Outside> {
    type Item = Option<Definition<Contents, Outside>>;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.definitions.into_iter()
    }
}

/// What a definition in the data holds to start with.
#[derive(Debug)]
pub enum DataContents {
    Bytes(Vec<u8>),
    /// This many zero bytes, which take no bytes in the image.
    Zeros(usize),
}

impl<Code, Outside> Default for ArenaDefinition<Code, Outside> {
    fn default() -> Self {
        Self {
            text: Section::default(),
            read_only: Section::default(),
            data: Section::default(),
            texts: Vec::new(),
            text_ids: HashMap::new(),
            types: Vec::new(),
            type_ids: HashMap::new(),
            packages: Vec::new(),
        }
    }
}

impl<Code, Outside> ArenaDefinition<Code, Outside> {
    /// The number of `text` among the image's strings.
    pub fn text(&mut self, text: &str) -> ImageTextId {
        if let Some(&id) = self.text_ids.get(text) {
            return id;
        }
        let id = ImageTextId(
            u32::try_from(self.texts.len())
                .unwrap_or_else(|_| unreachable!("an image holds fewer than 2^32 strings")),
        );
        self.texts.push(text.to_owned());
        self.text_ids.insert(text.to_owned(), id);
        id
    }
}

impl<Code, Outside: Clone + Eq + Hash> ArenaDefinition<Code, Outside> {
    /// The number of `ty` among the image's types.
    pub fn type_desc(&mut self, ty: TypeDesc<DeclarationSymbol<Outside>>) -> ImageTypeId {
        if let Some(&id) = self.type_ids.get(&ty) {
            return id;
        }
        let id = ImageTypeId(
            u32::try_from(self.types.len())
                .unwrap_or_else(|_| unreachable!("an image holds fewer than 2^32 types")),
        );
        self.types.push(ty.clone());
        self.type_ids.insert(ty, id);
        id
    }
}

/// Declarations are baked into the data.
impl<Code, Outside> DefinitionSink for ArenaDefinition<Code, Outside> {
    type Outside = Outside;

    fn reserve(&mut self) -> IdIn<section::Data> {
        self.data.reserve()
    }

    fn define(&mut self, id: IdIn<section::Data>, definition: Definition<Vec<u8>, Outside>) {
        let Definition {
            align,
            contents,
            fixups,
        } = definition;
        self.data.define(
            id,
            Definition {
                align,
                contents: DataContents::Bytes(contents),
                fixups,
            },
        );
    }

    fn text(&mut self, text: &str) -> ImageTextId {
        self.text(text)
    }
}
