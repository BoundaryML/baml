mod definition;
mod layout;

use bex2_heap_types::{
    FixupValue, ImageExtents, ImageSection, ImageTextId, ImageTypeId, LangPackage, TypeDesc,
};
use borsh::{BorshDeserialize, BorshSerialize};
pub use definition::*;
pub use layout::*;

use crate::RuntimeSymbol;

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LaidOutImage<Outside> {
    pub read_only: Vec<u8>,
    pub text: Vec<u8>,
    pub data: Vec<u8>,
    pub zeroed: u64,
    pub fixups: Vec<ImageFixup<Outside>>,
    pub texts: Vec<String>,
    pub types: Vec<TypeDesc<ImageTarget<Outside>>>,
    pub own_tags: u32,
    pub packages: Vec<ImageAddress>,
}

impl<Outside> LaidOutImage<Outside> {
    pub fn extents(&self) -> Option<ImageExtents> {
        Some(ImageExtents {
            read_only: self.read_only.len() as u64,
            text: self.text.len() as u64,
            data: (self.data.len() as u64).checked_add(self.zeroed)?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ArenaImage {
    pub contents: LaidOutImage<HostSymbol>,
    pub dependencies: Vec<ImageDependency>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ImageFixup<Outside> {
    pub at: ImageAddress,
    pub value: FixupValue<ImageTarget<Outside>, ImageTextId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ImageTarget<Outside> {
    Image(ImageAddress),
    Outside(Outside),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum DependencyItemKind {
    Class,
    ClassTag,
    Enum,
    EnumTag,
    EnumVariant,
    Interface,
    InterfaceTag,
    TypeAlias,
    Function,
    FunctionEntry,
    ClassMethod,
    ClassMethodEntry,
    InterfaceDefault,
    InterfaceDefaultEntry,
    ImplMethod {
        iface_dep: ImageDependencyId,
        rule_key: ImageTypeId,
    },
    ImplMethodEntry {
        iface_dep: ImageDependencyId,
        rule_key: ImageTypeId,
    },
    GlobalSlot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum HostSymbol {
    Runtime(RuntimeSymbol),
    Dependency(ImageDependencyId),
    DependencyItem {
        dep: ImageDependencyId,
        kind: DependencyItemKind,
        namespace: ImageTextId,
        name: ImageTextId,
        member: Option<ImageTextId>,
    },
    WasmTableEntry(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ImageDependency {
    Direct {
        package: u32,
        edge: String,
    },
    Transitive {
        parent: ImageDependencyId,
        edge: String,
    },
    Language(LangPackage),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageDependencyId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImageAddress {
    pub section: ImageSection,
    pub offset: u64,
}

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
                texts: vec!["name".to_owned(), "sub".to_owned(), "Point".to_owned()],
                types: vec![
                    TypeDesc::Int,
                    TypeDesc::Class {
                        class: ImageTarget::Image(at(ImageSection::Data, 0)),
                        type_args: vec![ImageTypeId(0)],
                    },
                    TypeDesc::Class {
                        class: ImageTarget::Outside(HostSymbol::DependencyItem {
                            dep: ImageDependencyId(1),
                            kind: DependencyItemKind::Class,
                            namespace: ImageTextId(1),
                            name: ImageTextId(2),
                            member: None,
                        }),
                        type_args: Vec::new(),
                    },
                ],
                own_tags: 2,
                packages: vec![at(ImageSection::Data, 0)],
            },
            dependencies: vec![
                ImageDependency::Direct {
                    package: 0,
                    edge: "http".to_owned(),
                },
                ImageDependency::Transitive {
                    parent: ImageDependencyId(0),
                    edge: "geom".to_owned(),
                },
                ImageDependency::Language(LangPackage::Baml),
            ],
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
