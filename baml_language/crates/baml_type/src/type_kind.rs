//! Closed BEP-066 reflection-kind classification.

use baml_base::{LangItem, lang_item};
#[cfg(feature = "salsa")]
use baml_base::{LangPackage, LangRoots, SourceRoot};

#[cfg(feature = "salsa")]
use crate::DeclName;
use crate::{
    Name, QualifiedTypeName, RealizedTy, TypeName,
    compiler_aliases::{self, CompilerAlias, Construction},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeKind {
    Class,
    GenericClass,
    Enum,
    EnumVariant,
    Union,
    Literal,
    Array,
    Map,
    Interface,
    GenericInterface,
    Primitive,
    Function,
    Tuple,
    TypeAlias,
}

impl TypeKind {
    pub const ALL: [Self; 14] = [
        Self::Class,
        Self::GenericClass,
        Self::Enum,
        Self::EnumVariant,
        Self::Union,
        Self::Literal,
        Self::Array,
        Self::Map,
        Self::Interface,
        Self::GenericInterface,
        Self::Primitive,
        Self::Function,
        Self::Tuple,
        Self::TypeAlias,
    ];

    /// The kind's lowercase name, as messages spell it (`class-kind`).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::GenericClass => "generic-class",
            Self::Enum => "enum",
            Self::EnumVariant => "enum-variant",
            Self::Union => "union",
            Self::Literal => "literal",
            Self::Array => "array",
            Self::Map => "map",
            Self::Interface => "interface",
            Self::GenericInterface => "generic-interface",
            Self::Primitive => "primitive",
            Self::Function => "function",
            Self::Tuple => "tuple",
            Self::TypeAlias => "type-alias",
        }
    }

    /// The builtin class that is the sealed view for this kind, by identity:
    /// `reflect.<Kind>` at the root of the package. [`Self::class_name`] and
    /// `Self::class_decl` derive from it.
    pub const fn class(self) -> LangItem {
        match self {
            Self::Class => lang_item!(Reflect: Class),
            Self::GenericClass => lang_item!(Reflect: GenericClass),
            Self::Enum => lang_item!(Reflect: Enum),
            Self::EnumVariant => lang_item!(Reflect: EnumVariant),
            Self::Union => lang_item!(Reflect: Union),
            Self::Literal => lang_item!(Reflect: Literal),
            Self::Array => lang_item!(Reflect: Array),
            Self::Map => lang_item!(Reflect: Map),
            Self::Interface => lang_item!(Reflect: Interface),
            Self::GenericInterface => lang_item!(Reflect: GenericInterface),
            Self::Primitive => lang_item!(Reflect: Primitive),
            Self::Function => lang_item!(Reflect: Function),
            Self::Tuple => lang_item!(Reflect: Tuple),
            Self::TypeAlias => lang_item!(Reflect: TypeAlias),
        }
    }

    /// [`Self::class`] by wire name.
    pub fn class_name(self) -> QualifiedTypeName {
        TypeName::of_lang_item(self.class())
    }

    /// [`Self::class`] in the installed `reflect` package.
    #[cfg(feature = "salsa")]
    pub fn class_decl(self, reflect: SourceRoot) -> DeclName {
        let class = self.class();
        DeclName::in_root(reflect, class.namespace().to_vec(), class.name().clone())
    }
}

/// Classify every realized runtime type into exactly one reflection kind,
/// consulting declaration arities to distinguish instantiated `Class` /
/// `Interface` views from uninstantiated `GenericClass` / `GenericInterface`
/// declarations.
pub fn classify_type_with<N: Clone>(
    ty: &RealizedTy<N>,
    class_type_params: impl FnOnce(&N) -> usize,
    interface_arities: impl FnOnce(&N) -> (usize, usize),
) -> TypeKind {
    match ty {
        RealizedTy::Class(head, args) => {
            if args.len() < class_type_params(head) {
                TypeKind::GenericClass
            } else {
                TypeKind::Class
            }
        }
        RealizedTy::Enum(..) => TypeKind::Enum,
        RealizedTy::EnumVariant(..) => TypeKind::EnumVariant,
        RealizedTy::Union(..) => TypeKind::Union,
        RealizedTy::Literal(..) => TypeKind::Literal,
        RealizedTy::List(..) => TypeKind::Array,
        RealizedTy::Map { .. } => TypeKind::Map,
        RealizedTy::Interface(head, args, assoc) => {
            let (param_count, assoc_count) = interface_arities(head);
            if args.len() < param_count || assoc.len() < assoc_count {
                TypeKind::GenericInterface
            } else {
                TypeKind::Interface
            }
        }
        RealizedTy::Function { .. } => TypeKind::Function,
        RealizedTy::Tuple(..) => TypeKind::Tuple,
        RealizedTy::TypeAlias(..) => TypeKind::TypeAlias,
        RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Float
        | RealizedTy::String
        | RealizedTy::Bool
        | RealizedTy::Null
        | RealizedTy::Uint8Array
        | RealizedTy::Future(..)
        | RealizedTy::Type
        | RealizedTy::Resource
        | RealizedTy::PromptAst
        | RealizedTy::Unknown
        | RealizedTy::Never => TypeKind::Primitive,
    }
}

/// Shape-only classification assuming zero unbound generic or associated
/// parameters. Runtimes that can hold uninstantiated generic declarations
/// should call [`classify_type_with`].
pub fn classify_type<N: Clone>(ty: &RealizedTy<N>) -> TypeKind {
    classify_type_with(ty, |_| 0, |_| (0, 0))
}

/// by wire name.
pub fn is_type_kind_class(name: &QualifiedTypeName) -> bool {
    name.package().as_str() == "reflect" && is_type_kind_class_path(name.namespace(), name.name())
}

/// [`is_type_kind_class`] for a compile-time head: the class must live in the
/// installed `reflect` package.
#[cfg(feature = "salsa")]
pub fn is_type_kind_class_decl(lang: LangRoots, name: &DeclName) -> bool {
    lang.is(LangPackage::Reflect, name.root())
        && is_type_kind_class_path(name.namespace(), name.name())
}

/// A root-level `<Kind>` class inside the `reflect` package.
fn is_type_kind_class_path(namespace: &[Name], name: &Name) -> bool {
    namespace.is_empty() && TypeKind::ALL.iter().any(|kind| kind.class().name() == name)
}

/// A builtin type and where its values actually come from, for the
/// companion carrier class that stands in for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinCompanion {
    /// The builtin type this class is the companion of.
    pub builtin: &'static str,
    /// How a value of that builtin is produced instead.
    pub origin: &'static str,
    /// Whether the class actually declares methods. `baml.Bool` and
    /// `baml.Null` have entirely empty bodies — they exist only to give
    /// their builtin a nominal companion — so a diagnostic must not tell
    /// the user they carry methods.
    pub carries_methods: bool,
    /// Whether source reaches this builtin's members WITHOUT naming the
    /// carrier class.
    ///
    /// `int.max_value()` does, so `baml.Int` is a spelling nobody writes and
    /// an enumeration of the surface offers `int` instead. The containers do
    /// not — neither `int[].filled` nor `map<string, int>.of` parses — so
    /// `baml.Array` and `baml.Map` are the only handles a reader has on
    /// those statics, and nor does `reflect.Type`, whose class name IS the
    /// builtin's canonical spelling (TYPE_SYSTEM.md) rather than a stand-in
    /// for one.
    ///
    /// Whether a carrier can be CONSTRUCTED and whether its path is worth
    /// offering are different questions — every carrier here answers `no` to
    /// the first — so a surface that hides names asks this, not merely
    /// whether [`builtin_companion_of`] (or its `_decl` twin) matched.
    ///
    /// Derived by
    /// [`CompilerAlias::members_reachable_without_carrier`](crate::compiler_aliases::CompilerAlias::members_reachable_without_carrier),
    /// which states the rule once for the whole registry rather than per
    /// carrier.
    pub members_reachable_without_carrier: bool,
}

/// The builtin a companion carrier class stands in for, or `None` when the
/// class is not a carrier.
///
/// These classes hold no fields; they exist so `5.abs()` and `"x".len()`
/// have somewhere to resolve. Constructing one yields a nonsense empty
/// instance (and, for the generic carriers, an error-recovery type that
/// reaches MIR lowering), so the two class-literal sites reject them.
///
/// The set is the compiler alias registry's, keyed by the installed language
/// package and the full definition path, so a user's own `Int` class and
/// `reflect.class.Field` stay nominal.
#[cfg(feature = "salsa")]
pub fn builtin_companion_of_decl(lang: LangRoots, name: &DeclName) -> Option<BuiltinCompanion> {
    companion(compiler_aliases::by_definition(lang, name)?)
}

/// `builtin_companion_of_decl` for a wire name (`baml.Int` spelled by the
/// artifact's dependency edges).
pub fn builtin_companion_of(name: &TypeName) -> Option<BuiltinCompanion> {
    companion(compiler_aliases::by_type_name(name)?)
}

fn companion(alias: &CompilerAlias) -> Option<BuiltinCompanion> {
    match alias.construction {
        Construction::Builtin {
            origin,
            carries_methods,
        } => Some(BuiltinCompanion {
            builtin: alias.display_name(),
            origin,
            carries_methods,
            members_reachable_without_carrier: alias.members_reachable_without_carrier(),
        }),
        Construction::Alias | Construction::Class | Construction::None => None,
    }
}

#[cfg(all(test, feature = "salsa"))]
mod tests {
    use super::*;
    use crate::test_roots;

    /// `path` as a compile-time head over the test roots.
    fn decl(path: &str) -> DeclName {
        let wire = TypeName::from_dotted_path(path);
        test_roots::new(
            wire.package().clone(),
            wire.namespace().clone(),
            wire.name().clone(),
        )
    }

    #[test]
    fn kind_names_are_closed_and_recognized() {
        for kind in TypeKind::ALL {
            assert!(is_type_kind_class(&kind.class_name()));
            // Every view is a root-level class of `reflect`.
            assert!(kind.class().namespace().is_empty());
        }
        for path in ["reflect.Type", "reflect.class.Field", "reflect.enum.Value"] {
            assert!(
                !is_type_kind_class(&QualifiedTypeName::from_dotted_path(path)),
                "{path} is not a kind view"
            );
        }
        assert_eq!(
            classify_type(&RealizedTy::TypeAlias(QualifiedTypeName::from_dotted_path(
                "user.JsonValue"
            ))),
            TypeKind::TypeAlias
        );
        assert_eq!(
            classify_type(&RealizedTy::EnumVariant(
                QualifiedTypeName::from_dotted_path("user.Color"),
                Name::new("Red"),
            )),
            TypeKind::EnumVariant
        );
        assert_eq!(
            classify_type_with(
                &RealizedTy::Class(
                    QualifiedTypeName::from_dotted_path("user.Box"),
                    Box::new([]),
                ),
                |_| 1,
                |_| (0, 0),
            ),
            TypeKind::GenericClass
        );
        assert_eq!(
            classify_type_with(
                &RealizedTy::Interface(
                    QualifiedTypeName::from_dotted_path("user.HasShape"),
                    Box::new([]),
                    Box::new([]),
                ),
                |_| 0,
                |_| (0, 1),
            ),
            TypeKind::GenericInterface
        );
    }

    #[test]
    fn companion_carriers_require_the_exact_builtin_definition() {
        for (path, builtin) in [
            ("baml.Int", "int"),
            ("baml.Bigint", "bigint"),
            ("baml.Float", "float"),
            ("baml.String", "string"),
            ("baml.Bool", "bool"),
            ("baml.Null", "null"),
            ("baml.Uint8Array", "uint8array"),
            ("baml.Array", "array"),
            ("baml.Map", "map"),
            ("reflect.Type", "reflect.Type"),
            ("baml.future.Future", "baml.future.Future"),
        ] {
            assert_eq!(
                builtin_companion_of(&TypeName::from_dotted_path(path))
                    .map(|companion| companion.builtin),
                Some(builtin),
                "{path} should be a companion carrier"
            );
            assert_eq!(
                builtin_companion_of_decl(test_roots::lang(), &decl(path))
                    .map(|companion| companion.builtin),
                Some(builtin),
                "{path} should be a companion carrier"
            );
        }
        for path in [
            // A user package may name a class whatever it likes.
            "user.Int",
            "user.Map",
            // Namespaced `baml` classes are out of scope, including the
            // field-carrying reflect classes the stdlib itself constructs.
            "reflect.class.Field",
            "reflect.Class",
            "baml.iter.Done",
            // A root-namespace `baml` class that really does hold fields.
            "baml.TaggedString",
            // The media classes are ordinary classes that `image` and the
            // rest name.
            "baml.media.Image",
        ] {
            assert_eq!(
                builtin_companion_of(&TypeName::from_dotted_path(path)),
                None,
                "{path} should not be a companion carrier"
            );
            assert_eq!(
                builtin_companion_of_decl(test_roots::lang(), &decl(path)),
                None,
                "{path} should not be a companion carrier"
            );
        }
    }
}
