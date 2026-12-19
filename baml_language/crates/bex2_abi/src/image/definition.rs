use std::{collections::HashMap, hash::Hash, marker::PhantomData};

#[cfg(doc)]
use bex2_heap_types::FixupValue;
use bex2_heap_types::{
    DeclarationSymbol, Definition, DefinitionSink, IdIn, ImageSection, ImageTextId, ImageTypeId,
    InSection, TypeDesc, section,
};

#[derive(Debug)]
pub struct ArenaDefinition<Code, Outside> {
    pub text: Section<section::Text, Code, Outside>,
    pub read_only: Section<section::ReadOnly, Vec<u8>, Outside>,
    pub data: Section<section::Data, DataContents, Outside>,
    pub texts: Vec<String>,
    text_ids: HashMap<String, ImageTextId>,
    pub types: Vec<TypeDesc<DeclarationSymbol<Outside>>>,
    type_ids: HashMap<TypeDesc<DeclarationSymbol<Outside>>, ImageTypeId>,
    pub packages: Vec<IdIn<section::Data>>,
}

#[derive(Debug)]
pub struct Section<S, Contents, Outside> {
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
    pub const fn kind(&self) -> ImageSection {
        S::SECTION
    }

    pub const fn len(&self) -> usize {
        self.definitions.len()
    }

    pub const fn is_empty(&self) -> bool {
        self.definitions.is_empty()
    }

    pub fn reserve(&mut self) -> IdIn<S> {
        self.definitions.push(None);
        IdIn::new(self.definitions.len() - 1)
    }

    pub fn define(&mut self, id: IdIn<S>, definition: Definition<Contents, Outside>) {
        let slot = &mut self.definitions[id.index()];
        assert!(slot.is_none(), "{id:?} is defined once");
        *slot = Some(definition);
    }

    pub fn is_defined(&self, id: IdIn<S>) -> bool {
        (self.definitions.get(id.index())).is_some_and(Option::is_some)
    }

    pub fn push(&mut self, definition: Definition<Contents, Outside>) -> IdIn<S> {
        self.definitions.push(Some(definition));
        IdIn::new(self.definitions.len() - 1)
    }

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

#[derive(Debug)]
pub enum DataContents {
    Bytes(Vec<u8>),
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
