//! Canonical compiler spellings and the declarations that carry builtin members.
//!
//! A carrier is a declaration anchor, never a second nominal runtime type. Keep
//! lookup, lowering, documentation and construction policy together so adding a
//! builtin does not require independent name tables in each consumer.
//!
//! Carriers live in the language packages the compiler knows by identity
//! ([`LangPackage`]); which root each one is installed at is the caller's
//! `LangRoots`, so a compile-time head (`DeclName`) is matched by root and
//! a wire name ([`TypeName`]) by the package's manifest spelling. Neither
//! lookup compares a package name string of its own.

#[cfg(feature = "salsa")]
use baml_base::LangRoots;
use baml_base::{LangItem, LangPackage, Name, Path, static_path};

#[cfg(feature = "salsa")]
use crate::DeclName;
use crate::{MediaKind, PrimitiveType, QualifiedTypeName, TypeName};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AliasTarget {
    Primitive(PrimitiveType),
    /// `image`, `audio`, `video`, `pdf`: the `baml.media` class of that kind.
    Media(MediaKind),
    List,
    Map,
    /// `set<T>`: the `baml.Set<T>` class.
    Set,
    /// `ReadOnly<T>`: built-in deep read-only compiler type qualifier.
    ReadOnly,
    /// `Mutex<T>`: the `baml.sync.Mutex<T>` shared handle class.
    Mutex,
    Future,
    Type,
    Json,
    Void,
    Never,
    Unknown,
}

/// Arrays are syntax, not a bare `array` type name. Named constructors such as
/// `map` carry their arity separately from their unparameterized spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spelling {
    Named(&'static str),
    PostfixArray,
}

/// The declaration that carries a builtin's members: a language package and
/// the declaration's path, spelled as the compiler writes it —
/// `[package name, ...namespace, name]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Definition {
    pub package: LangPackage,
    /// `package`'s fixed name, then the namespace path, then the item
    /// ([`static_path!`](baml_base::static_path)). The first segment is
    /// `package.manifest_name()`: the spelling a compiler-written path
    /// carries, which HIR reads back as the package by identity
    /// (`compiler_path_head`); `package` states the same fact directly.
    pub spelled: &'static [Name],
}

impl Definition {
    /// The declaration by identity: its package and its path there.
    pub const fn item(self) -> LangItem {
        LangItem::new(self.package, self.path())
    }

    /// The declaration's compile-time head, or `None` when `lang` has no
    /// installation of its package (a database without the standard library).
    #[cfg(feature = "salsa")]
    pub fn decl_name(self, lang: LangRoots) -> Option<DeclName> {
        DeclName::of_lang_item(lang, self.item())
    }

    /// The declaration's wire name (`baml.media.Image`, `reflect.Type`): a
    /// dependency edge names a language package by its manifest spelling.
    pub fn type_name(self) -> TypeName {
        TypeName::of_lang_item(self.item())
    }

    /// The declaration as the compiler writes it (`json` → `baml.json.json`):
    /// a path into its package by identity, which no name in the scope it
    /// lands in captures.
    pub const fn source_path(self) -> Path {
        Path::compiler(self.spelled)
    }

    /// The declaration as source spells it, `[package, ...path]`.
    pub fn source_segments(self) -> impl Iterator<Item = &'static str> {
        self.spelled.iter().map(Name::as_str)
    }

    /// Whether `name` is this declaration under `lang`'s installation.
    #[cfg(feature = "salsa")]
    pub fn matches(self, lang: LangRoots, name: &DeclName) -> bool {
        lang.is(self.package, name.root()) && self.matches_path(name)
    }

    /// `Self::matches` for a wire name.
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

    /// The path inside the package: the spelling without its package segment.
    pub const fn path(self) -> &'static [Name] {
        let Some((_, path)) = self.spelled.split_first() else {
            panic!("a builtin definition is spelled under its package");
        };
        path
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Construction {
    /// A builtin value cannot be made by constructing the carrier's fields.
    Builtin {
        origin: &'static str,
        carries_methods: bool,
    },
    /// An alias expands through the ordinary alias resolver, not a constructor.
    Alias,
    /// The spelling names a class declared in a language package, which is an
    /// ordinary class: source constructs it and it implements interfaces.
    Class,
    /// A compiler type with no value constructor or addressable declaration.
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
    /// Diagnostic spelling; arrays have no standalone keyword.
    pub fn display_name(&self) -> &'static str {
        match self.spelling {
            Spelling::Named(name) => name,
            Spelling::PostfixArray => "array",
        }
    }

    /// Whether source reaches this entry's members WITHOUT naming its
    /// carrier class — so the carrier's own path is a spelling nobody
    /// writes, and a surface that enumerates what a reader can type should
    /// offer the spelling instead.
    ///
    /// Two independent conditions, both read off this entry rather than
    /// listed per carrier:
    ///
    /// 1. The spelling must be able to ROOT A PATH. `int.max_value()`
    ///    parses; `int[].filled` and `map<string, int>.of` do not, because
    ///    postfix-array syntax has no bare keyword and a generic
    ///    application is not a path root. That is what `arity == 0` on a
    ///    [`Spelling::Named`] entry means here.
    /// 2. The spelling must be a DIFFERENT name from the carrier's own
    ///    path. `int` stands in for `baml.Int`, but `reflect.Type`'s
    ///    spelling IS its declaration — there is no shorter alias to offer,
    ///    so hiding the class would hide the only handle on its members.
    ///
    /// Derived rather than declared so a new carrier cannot be added with
    /// the answer left wrong, and so the two rules have one home. It
    /// encodes what the grammar admits, so a grammar change moves it — were
    /// `map<K, V>.of` to parse, condition 1 would be the line to revisit.
    /// Getting it wrong fails safe: a carrier stays offered under its path
    /// rather than disappearing.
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

    /// The structural type this entry's class declaration denotes when it is
    /// applied to `arity` arguments: `class baml.media.Image` IS `image`,
    /// `class baml.Array<T>` IS `T[]`. Json stays on the alias resolver path,
    /// and intrinsics without declarations are not class carriers. Callers
    /// diagnose bad generic arity before constructing a class type, so a
    /// mismatched arity simply keeps the nominal class.
    pub fn class_carrier(&self, arity: usize) -> Option<AliasTarget> {
        match self.construction {
            Construction::Builtin { .. } if arity == self.arity => Some(self.target),
            _ => None,
        }
    }

    /// [`class_carrier`](Self::class_carrier) in the interned vocabulary: the
    /// type the carrier's class spelling denotes, or `None` to stay nominal.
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
            | AliasTarget::Set
            | AliasTarget::ReadOnly
            | AliasTarget::Mutex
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
        target: AliasTarget::Set,
        spelling: Spelling::Named("set"),
        arity: 1,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled: static_path!(baml.Set),
        }),
        construction: Construction::Class,
    },
    CompilerAlias {
        target: AliasTarget::ReadOnly,
        spelling: Spelling::Named("ReadOnly"),
        arity: 1,
        definition: None,
        construction: Construction::None,
    },
    CompilerAlias {
        target: AliasTarget::Mutex,
        spelling: Spelling::Named("Mutex"),
        arity: 1,
        definition: Some(Definition {
            package: LangPackage::Baml,
            spelled: static_path!(baml.sync.Mutex),
        }),
        construction: Construction::Class,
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

/// The member declaration and its type arguments for a structural receiver.
/// Aliases must be expanded by the caller's type-definition oracle first.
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

/// The entry whose carrier declaration is `name` under `lang`'s installed
/// language packages. Keyed on the full definition path, so a user's own
/// `class Int` and `reflect.Class` stay nominal.
#[cfg(feature = "salsa")]
pub fn by_definition(lang: LangRoots, name: &DeclName) -> Option<&'static CompilerAlias> {
    ALL.iter().find(|entry| {
        entry
            .definition
            .is_some_and(|definition| definition.matches(lang, name))
    })
}

/// The media kind of the `baml.media` class `name` under `lang`, or `None`
/// when `name` is not one of the four.
#[cfg(feature = "salsa")]
pub fn media_class(lang: LangRoots, name: &DeclName) -> Option<MediaKind> {
    match by_definition(lang, name)?.target {
        AliasTarget::Media(kind) => Some(kind),
        _ => None,
    }
}

/// `by_definition` for a wire name.
pub fn by_type_name(name: &TypeName) -> Option<&'static CompilerAlias> {
    ALL.iter().find(|entry| {
        entry
            .definition
            .is_some_and(|definition| definition.matches_type_name(name))
    })
}

/// `by_definition` for a path inside a language package.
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

    /// Every carrier's reachability, stated exhaustively so adding one to
    /// [`ALL`] fails here until its answer is considered. The two that must
    /// read `false` for a reason other than arity are the ones whose
    /// spelling IS their declaration: hiding those classes would leave a
    /// reader no way to name their members at all.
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
                // `T[]` is postfix syntax with no bare keyword, and
                // `int[].filled` does not parse.
                ("array", false),
                // `baml.future.Future` is spelled by its own path.
                ("baml.future.Future", false),
                ("bigint", true),
                ("bool", true),
                ("float", true),
                ("int", true),
                // `map<string, int>.of` does not parse.
                ("map", false),
                ("null", true),
                // `reflect.Type` is spelled by its own path.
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

    /// `path` as a compile-time head over the test roots (`user.X` is the
    /// nameless workspace root), the shape [`TypeName::from_dotted_path`]
    /// gives on the wire.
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
        // Syntax is not a second, accidentally accepted name for T[].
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
        // A package that merely spells itself `baml` is not the language's
        // `baml`: only the root `lang` installed as `LangPackage::Baml` is.
        let head = decl("baml.media.Image");
        assert!(by_definition(test_roots::lang(), &head).is_some());
        assert!(by_definition(LangRoots::default(), &head).is_none());
        let other = LangRoots::default().with(LangPackage::Baml, test_roots::root("other"));
        assert!(by_definition(other, &head).is_none());
        // And with no standard library installed, a carrier has no head at all.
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
        // A media spelling names its class, which stays a class.
        assert!(
            by_target(AliasTarget::Media(MediaKind::Image))
                .lower_class(&[])
                .is_none()
        );
        // `set<T>` names `baml.Set<T>`, which stays a nominal class.
        let set_alias = by_spelling("set").expect("`set` compiler alias");
        assert_eq!(set_alias.target, AliasTarget::Set);
        assert_eq!(set_alias.arity, 1);
        assert_eq!(set_alias.construction, Construction::Class);
        let image = Ty::intern(InferTy::String);
        assert!(
            set_alias
                .lower_class(std::slice::from_ref(&image))
                .is_none()
        );
        let list = by_target(AliasTarget::List)
            .lower_class(std::slice::from_ref(&image))
            .unwrap();
        assert!(matches!(list.kind(), InferTy::List(element) if element == &image));
        assert!(by_target(AliasTarget::List).lower_class(&[]).is_none());
        // JSON's recursive expansion belongs to ordinary alias lowering.
        assert!(by_target(AliasTarget::Json).lower_class(&[]).is_none());
        let error = Ty::intern(InferTy::Never);
        let result = Ty::intern(InferTy::String);
        assert!(
            matches!(by_target(AliasTarget::Future).lower_class(&[result.clone(), error.clone()]).unwrap().kind(), InferTy::Future(value, thrown) if value == &result && thrown == &error)
        );
    }
}
