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
    Enum,
    Union,
    Literal,
    Array,
    Map,
    Interface,
    Primitive,
    Function,
    Tuple,
}

impl TypeKind {
    pub const ALL: [Self; 10] = [
        Self::Class,
        Self::Enum,
        Self::Union,
        Self::Literal,
        Self::Array,
        Self::Map,
        Self::Interface,
        Self::Primitive,
        Self::Function,
        Self::Tuple,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Enum => "enum",
            Self::Union => "union",
            Self::Literal => "literal",
            Self::Array => "array",
            Self::Map => "map",
            Self::Interface => "interface",
            Self::Primitive => "primitive",
            Self::Function => "function",
            Self::Tuple => "tuple",
        }
    }

    pub const fn class(self) -> LangItem {
        match self {
            Self::Class => lang_item!(Reflect: Class),
            Self::Enum => lang_item!(Reflect: Enum),
            Self::Union => lang_item!(Reflect: Union),
            Self::Literal => lang_item!(Reflect: Literal),
            Self::Array => lang_item!(Reflect: Array),
            Self::Map => lang_item!(Reflect: Map),
            Self::Interface => lang_item!(Reflect: Interface),
            Self::Primitive => lang_item!(Reflect: Primitive),
            Self::Function => lang_item!(Reflect: Function),
            Self::Tuple => lang_item!(Reflect: Tuple),
        }
    }

    pub fn class_name(self) -> QualifiedTypeName {
        TypeName::of_lang_item(self.class())
    }

    #[cfg(feature = "salsa")]
    pub fn class_decl(self, reflect: SourceRoot) -> DeclName {
        let class = self.class();
        DeclName::in_root(reflect, class.namespace().to_vec(), class.name().clone())
    }
}

pub fn classify_type<N: Clone>(ty: &RealizedTy<N>) -> TypeKind {
    match ty {
        RealizedTy::Class(..) => TypeKind::Class,
        RealizedTy::Enum(..) => TypeKind::Enum,
        RealizedTy::Union(..) => TypeKind::Union,
        RealizedTy::Literal(..) | RealizedTy::EnumVariant(..) => TypeKind::Literal,
        RealizedTy::List(..) => TypeKind::Array,
        RealizedTy::Map { .. } => TypeKind::Map,
        RealizedTy::Interface(..) => TypeKind::Interface,
        RealizedTy::Function { .. } => TypeKind::Function,
        RealizedTy::Tuple(..) => TypeKind::Tuple,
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
        | RealizedTy::TypeAlias(..)
        | RealizedTy::Unknown
        | RealizedTy::Never => TypeKind::Primitive,
    }
}

pub fn is_type_kind_class(name: &QualifiedTypeName) -> bool {
    name.package().as_str() == "reflect" && is_type_kind_class_path(name.namespace(), name.name())
}

#[cfg(feature = "salsa")]
pub fn is_type_kind_class_decl(lang: LangRoots, name: &DeclName) -> bool {
    lang.is(LangPackage::Reflect, name.root())
        && is_type_kind_class_path(name.namespace(), name.name())
}

fn is_type_kind_class_path(namespace: &[Name], name: &Name) -> bool {
    namespace.is_empty() && TypeKind::ALL.iter().any(|kind| kind.class().name() == name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinCompanion {
    pub builtin: &'static str,
    pub origin: &'static str,
    pub carries_methods: bool,
    pub members_reachable_without_carrier: bool,
}

#[cfg(feature = "salsa")]
pub fn builtin_companion_of_decl(lang: LangRoots, name: &DeclName) -> Option<BuiltinCompanion> {
    companion(compiler_aliases::by_definition(lang, name)?)
}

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
            assert!(kind.class().namespace().is_empty());
        }
        for path in ["reflect.Type", "reflect.class.Field", "reflect.enum.Value"] {
            assert!(
                !is_type_kind_class(&QualifiedTypeName::from_dotted_path(path)),
                "{path} is not a kind view"
            );
        }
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
            "user.Int",
            "user.Map",
            "reflect.class.Field",
            "reflect.Class",
            "baml.iter.Done",
            "baml.TaggedString",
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
