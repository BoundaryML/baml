#[cfg(feature = "salsa")]
use baml_base::LangRoots;
use baml_base::{LangItem, LangPackage, Name, Path, static_path};

#[cfg(feature = "salsa")]
use crate::DeclName;
use crate::{MediaKind, PrimitiveType, QualifiedTypeName, TypeName};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AliasTarget {
    Primitive(PrimitiveType),
    Media(MediaKind),
    List,
    Map,
    Future,
    Type,
    Json,
    Void,
    Never,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spelling {
    Named(&'static str),
    PostfixArray,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Definition {
    pub package: LangPackage,
    pub spelled: &'static [Name],
}

impl Definition {
    pub const fn item(self) -> LangItem {
        LangItem::new(self.package, self.path())
    }

    #[cfg(feature = "salsa")]
    pub fn decl_name(self, lang: LangRoots) -> Option<DeclName> {
        DeclName::of_lang_item(lang, self.item())
    }

    pub fn type_name(self) -> TypeName {
        TypeName::of_lang_item(self.item())
    }

    pub const fn source_path(self) -> Path {
        Path::compiler(self.spelled)
    }

    pub fn source_segments(self) -> impl Iterator<Item = &'static str> {
        self.spelled.iter().map(Name::as_str)
    }

    #[cfg(feature = "salsa")]
    pub fn matches(self, lang: LangRoots, name: &DeclName) -> bool {
        lang.is(self.package, name.root()) && self.matches_path(name)
    }

    pub fn matches_type_name(self, name: &TypeName) -> bool {
        !name.is_local()
            && name.package().as_str() == self.package.manifest_name()
            && self.matches_path(name)
    }

    fn matches_path<P>(self, name: &QualifiedTypeName<P>) -> bool {
        name.namespace()
            .iter()
            .chain(std::iter::once(name.name()))
            .eq(self.path())
    }

    pub const fn path(self) -> &'static [Name] {
        let Some((_, path)) = self.spelled.split_first() else {
            panic!("a builtin definition is spelled under its package");
        };
        path
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Construction {
    Builtin {
        origin: &'static str,
        carries_methods: bool,
    },
    Alias,
    Class,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CompilerAlias {
    pub target: AliasTarget,
    pub spelling: Spelling,
    pub arity: usize,
    pub definition: Option<Definition>,
    pub construction: Construction,
}

impl CompilerAlias {
    pub fn display_name(&self) -> &'static str {
        match self.spelling {
            Spelling::Named(name) => name,
            Spelling::PostfixArray => "array",
        }
    }

    pub fn members_reachable_without_carrier(&self) -> bool {
        let Spelling::Named(spelling) = self.spelling else {
            return false;
        };
        if self.arity != 0 {
            return false;
        }
        self.definition
            .is_none_or(|definition| !definition.source_segments().eq(spelling.split('.')))
    }

    pub fn class_carrier(&self, arity: usize) -> Option<AliasTarget> {
        match self.construction {
            Construction::Builtin { .. } if arity == self.arity => Some(self.target),
            _ => None,
        }
    }

    pub fn lower_class(&self, args: &[crate::interned::Ty]) -> Option<crate::interned::Ty> {
        use crate::interned::{InferTy, Ty};
        let kind = match self.class_carrier(args.len())? {
            AliasTarget::Primitive(primitive) => {
                return Some(Ty::from_plain(&crate::Ty::from_primitive(primitive)));
            }
            AliasTarget::List => InferTy::List(args[0].clone()),
            AliasTarget::Map => InferTy::Map {
                key: args[0].clone(),
                value: args[1].clone(),
            },
            AliasTarget::Future => InferTy::Future(args[0].clone(), args[1].clone()),
            AliasTarget::Type => InferTy::Type,
            AliasTarget::Media(_)
            | AliasTarget::Json
            | AliasTarget::Void
            | AliasTarget::Never
            | AliasTarget::Unknown => {
                return None;
            }
        };
        Some(Ty::intern(kind))
    }
}

const fn primitive(
    primitive: PrimitiveType,
    spelling: &'static str,
    spelled: &'static [Name],
    origin: &'static str,
    carries_methods: bool,
) -> CompilerAlias {
    CompilerAlias {
        target: AliasTarget::Primitive(primitive),
        spelling: Spelling::Named(spelling),
        arity: 0,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled,
        }),
        construction: Construction::Builtin {
            origin,
            carries_methods,
        },
    }
}

const fn intrinsic(target: AliasTarget, spelling: &'static str) -> CompilerAlias {
    CompilerAlias {
        target,
        spelling: Spelling::Named(spelling),
        arity: 0,
        definition: None,
        construction: Construction::None,
    }
}

const fn media(kind: MediaKind, spelling: &'static str, spelled: &'static [Name]) -> CompilerAlias {
    CompilerAlias {
        target: AliasTarget::Media(kind),
        spelling: Spelling::Named(spelling),
        arity: 0,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled,
        }),
        construction: Construction::Class,
    }
}

pub const ALL: &[CompilerAlias] = &[
    primitive(
        PrimitiveType::Int,
        "int",
        static_path!(baml.Int),
        "literals",
        true,
    ),
    primitive(
        PrimitiveType::Bigint,
        "bigint",
        static_path!(baml.Bigint),
        "literals",
        true,
    ),
    primitive(
        PrimitiveType::Float,
        "float",
        static_path!(baml.Float),
        "literals",
        true,
    ),
    primitive(
        PrimitiveType::String,
        "string",
        static_path!(baml.String),
        "literals",
        true,
    ),
    primitive(
        PrimitiveType::Bool,
        "bool",
        static_path!(baml.Bool),
        "literals",
        false,
    ),
    primitive(
        PrimitiveType::Null,
        "null",
        static_path!(baml.Null),
        "the `null` literal",
        false,
    ),
    primitive(
        PrimitiveType::Uint8Array,
        "uint8array",
        static_path!(baml.Uint8Array),
        "byte-string literals",
        true,
    ),
    media(MediaKind::Image, "image", static_path!(baml.media.Image)),
    media(MediaKind::Audio, "audio", static_path!(baml.media.Audio)),
    media(MediaKind::Video, "video", static_path!(baml.media.Video)),
    media(MediaKind::Pdf, "pdf", static_path!(baml.media.Pdf)),
    CompilerAlias {
        target: AliasTarget::List,
        spelling: Spelling::PostfixArray,
        arity: 1,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled: static_path!(baml.Array),
        }),
        construction: Construction::Builtin {
            origin: "array literals",
            carries_methods: true,
        },
    },
    CompilerAlias {
        target: AliasTarget::Map,
        spelling: Spelling::Named("map"),
        arity: 2,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled: static_path!(baml.Map),
        }),
        construction: Construction::Builtin {
            origin: "map literals",
            carries_methods: true,
        },
    },
    CompilerAlias {
        target: AliasTarget::Future,
        spelling: Spelling::Named("baml.future.Future"),
        arity: 2,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled: static_path!(baml.future.Future),
        }),
        construction: Construction::Builtin {
            origin: "spawn expressions",
            carries_methods: true,
        },
    },
    CompilerAlias {
        target: AliasTarget::Type,
        spelling: Spelling::Named("reflect.Type"),
        arity: 0,
        definition: Some(Definition {
            package: LangPackage::Reflect,
            spelled: static_path!(reflect.Type),
        }),
        construction: Construction::Builtin {
            origin: "`reflect.Type.of<T>()` and reflection",
            carries_methods: true,
        },
    },
    CompilerAlias {
        target: AliasTarget::Json,
        spelling: Spelling::Named("json"),
        arity: 0,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled: static_path!(baml.json.json),
        }),
        construction: Construction::Alias,
    },
    intrinsic(AliasTarget::Void, "void"),
    intrinsic(AliasTarget::Never, "never"),
    intrinsic(AliasTarget::Unknown, "unknown"),
];

pub fn member_owner(
    receiver: &crate::interned::Ty,
) -> Option<(Definition, Vec<crate::interned::Ty>)> {
    use crate::interned::InferTy;
    let scalar = |primitive| (AliasTarget::Primitive(primitive), Vec::new());
    let (target, args) = match receiver.kind() {
        InferTy::Int => scalar(PrimitiveType::Int),
        InferTy::Bigint => scalar(PrimitiveType::Bigint),
        InferTy::Float => scalar(PrimitiveType::Float),
        InferTy::String => scalar(PrimitiveType::String),
        InferTy::Bool => scalar(PrimitiveType::Bool),
        InferTy::Null => scalar(PrimitiveType::Null),
        InferTy::Uint8Array => scalar(PrimitiveType::Uint8Array),
        InferTy::Literal(literal, _) => scalar(PrimitiveType::from_literal(literal)),
        InferTy::List(element) => (AliasTarget::List, vec![element.clone()]),
        InferTy::Map { key, value, .. } => (AliasTarget::Map, vec![key.clone(), value.clone()]),
        InferTy::Future(value, error) => (AliasTarget::Future, vec![value.clone(), error.clone()]),
        InferTy::Type => (AliasTarget::Type, Vec::new()),
        _ => return None,
    };
    Some((by_target(target).definition?, args))
}

pub fn by_target(target: AliasTarget) -> &'static CompilerAlias {
    ALL.iter()
        .find(|entry| entry.target == target)
        .expect("every builtin target has a compiler alias")
}

pub fn by_spelling(spelling: &str) -> Option<&'static CompilerAlias> {
    ALL.iter()
        .find(|entry| matches!(entry.spelling, Spelling::Named(name) if name == spelling))
}

#[cfg(feature = "salsa")]
pub fn by_definition(lang: LangRoots, name: &DeclName) -> Option<&'static CompilerAlias> {
    ALL.iter().find(|entry| {
        entry
            .definition
            .is_some_and(|definition| definition.matches(lang, name))
    })
}

#[cfg(feature = "salsa")]
pub fn media_class(lang: LangRoots, name: &DeclName) -> Option<MediaKind> {
    match by_definition(lang, name)?.target {
        AliasTarget::Media(kind) => Some(kind),
        _ => None,
    }
}

pub fn by_type_name(name: &TypeName) -> Option<&'static CompilerAlias> {
    ALL.iter().find(|entry| {
        entry
            .definition
            .is_some_and(|definition| definition.matches_type_name(name))
    })
}

pub fn by_definition_path(package: LangPackage, path: &[&str]) -> Option<&'static CompilerAlias> {
    ALL.iter().find(|entry| {
        entry.definition.is_some_and(|definition| {
            definition.package == package
                && definition
                    .path()
                    .iter()
                    .map(Name::as_str)
                    .eq(path.iter().copied())
        })
    })
}

#[cfg(all(test, feature = "salsa"))]
mod tests {
    use super::*;

    #[test]
    fn every_carrier_agrees_on_whether_its_members_need_the_carrier() {
        let mut actual: Vec<(&str, bool)> = ALL
            .iter()
            .filter(|alias| matches!(alias.construction, Construction::Builtin { .. }))
            .map(|alias| {
                (
                    alias.display_name(),
                    alias.members_reachable_without_carrier(),
                )
            })
            .collect();
        actual.sort();
        assert_eq!(
            actual,
            vec![
                ("array", false),
                ("baml.future.Future", false),
                ("bigint", true),
                ("bool", true),
                ("float", true),
                ("int", true),
                ("map", false),
                ("null", true),
                ("reflect.Type", false),
                ("string", true),
                ("uint8array", true),
            ],
            "got {actual:?}"
        );
    }

    use crate::{
        MediaKind,
        interned::{InferTy, Ty},
        test_roots,
    };

    fn decl(path: &str) -> DeclName {
        let wire = TypeName::from_dotted_path(path);
        test_roots::new(
            wire.package().clone(),
            wire.namespace().clone(),
            wire.name().clone(),
        )
    }

    #[test]
    fn registry_is_unambiguous_and_covers_every_primitive() {
        for (index, entry) in ALL.iter().enumerate() {
            for other in &ALL[..index] {
                assert_ne!(entry.target, other.target);
                assert_ne!(entry.spelling, other.spelling);
                if let Some(definition) = entry.definition {
                    assert_ne!(Some(definition), other.definition);
                }
            }
        }
        for primitive in PrimitiveType::ALL {
            assert_eq!(by_target(AliasTarget::Primitive(primitive)).arity, 0);
        }
        assert!(by_spelling("array").is_none());
        assert!(by_spelling("Array").is_none());
    }

    #[test]
    fn lowering_and_member_owners_agree_for_every_carrier() {
        let lang = test_roots::lang();
        let element = Ty::intern(InferTy::String);
        for alias in ALL {
            if !matches!(alias.construction, Construction::Builtin { .. }) {
                continue;
            }
            let args = vec![element.clone(); alias.arity];
            let ty = alias.lower_class(&args).expect("class carrier lowers");
            let (definition, recovered_args) = member_owner(&ty).expect("carrier has members");
            assert_eq!(Some(definition), alias.definition);
            assert_eq!(recovered_args, args);
            let head = definition
                .decl_name(lang)
                .expect("language package installed");
            assert_eq!(by_definition(lang, &head), Some(alias));
            assert_eq!(by_type_name(&definition.type_name()), Some(alias));
            assert_eq!(
                by_definition_path(
                    definition.package,
                    &definition
                        .path()
                        .iter()
                        .map(Name::as_str)
                        .collect::<Vec<_>>(),
                ),
                Some(alias)
            );
        }
    }

    #[test]
    fn lookup_checks_package_and_entire_namespace() {
        let lang = test_roots::lang();
        for path in [
            "user.Image",
            "user.String",
            "baml.Image",
            "baml.other.String",
            "reflect.Class",
        ] {
            assert!(by_definition(lang, &decl(path)).is_none(), "{path}");
            assert!(
                by_type_name(&TypeName::from_dotted_path(path)).is_none(),
                "{path}"
            );
        }
        let image = AliasTarget::Media(MediaKind::Image);
        assert_eq!(
            by_definition(lang, &decl("baml.media.Image"))
                .unwrap()
                .target,
            image
        );
        assert_eq!(
            by_type_name(&TypeName::from_dotted_path("baml.media.Image"))
                .unwrap()
                .target,
            image
        );
    }

    #[test]
    fn carriers_are_keyed_by_root_not_spelling() {
        let head = decl("baml.media.Image");
        assert!(by_definition(test_roots::lang(), &head).is_some());
        assert!(by_definition(LangRoots::default(), &head).is_none());
        let other = LangRoots::default().with(LangPackage::Baml, test_roots::root("other"));
        assert!(by_definition(other, &head).is_none());
        let image = by_target(AliasTarget::Media(MediaKind::Image));
        assert!(
            image
                .definition
                .unwrap()
                .decl_name(LangRoots::default())
                .is_none()
        );
    }

    #[test]
    fn carrier_lowering_keeps_media_classes_nominal_and_containers_structural() {
        assert!(
            by_target(AliasTarget::Media(MediaKind::Image))
                .lower_class(&[])
                .is_none()
        );
        let image = Ty::intern(InferTy::String);
        let list = by_target(AliasTarget::List)
            .lower_class(std::slice::from_ref(&image))
            .unwrap();
        assert!(matches!(list.kind(), InferTy::List(element) if element == &image));
        assert!(by_target(AliasTarget::List).lower_class(&[]).is_none());
        assert!(by_target(AliasTarget::Json).lower_class(&[]).is_none());
        let error = Ty::intern(InferTy::Never);
        let result = Ty::intern(InferTy::String);
        assert!(
            matches!(by_target(AliasTarget::Future).lower_class(&[result.clone(), error.clone()]).unwrap().kind(), InferTy::Future(value, thrown) if value == &result && thrown == &error)
        );
    }
}
