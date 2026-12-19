use std::fmt;

use baml_base::{LangItem, Name};
#[cfg(feature = "salsa")]
use baml_base::{LangPackage, LangRoots, SourceRoot};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{BuiltinTypeName, PrimitiveType};

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Package {
    Local,
    Dep(Name),
}

static USER_PACKAGE_NAME: Name = Name::new_inline(RESERVED_USER_PACKAGE);

impl Package {
    pub fn from_name(name: Name) -> Self {
        if name.as_str() == RESERVED_USER_PACKAGE {
            Package::Local
        } else {
            Package::Dep(name)
        }
    }

    pub fn as_name(&self) -> &Name {
        match self {
            Package::Local => &USER_PACKAGE_NAME,
            Package::Dep(name) => name,
        }
    }
}

impl Ord for Package {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_name()
            .as_str()
            .cmp(other.as_name().as_str())
            .then_with(|| self.variant_rank().cmp(&other.variant_rank()))
    }
}

impl Package {
    fn variant_rank(&self) -> u8 {
        match self {
            Package::Local => 0,
            Package::Dep(_) => 1,
        }
    }
}

impl PartialOrd for Package {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct QualifiedTypeName<P = Package> {
    pkg: P,
    namespace: Vec<Name>,
    name: Name,
}

#[cfg(feature = "salsa")]
pub type DeclName = QualifiedTypeName<SourceRoot>;

#[cfg(feature = "salsa")]
pub type DefaultCompilerHead = DeclName;

#[cfg(not(feature = "salsa"))]
pub type DefaultCompilerHead = crate::TypeName;

pub type WireName = QualifiedTypeName<crate::wire::DepSlot>;

pub type PathName = QualifiedTypeName<crate::wire::EdgePath>;

impl WireName {
    pub fn own(namespace: Vec<Name>, name: Name) -> Self {
        Self::qualified(crate::wire::DepSlot::SELF, namespace, name)
    }

    pub fn slot(&self) -> crate::wire::DepSlot {
        self.pkg
    }
}

impl<P> QualifiedTypeName<P> {
    pub fn qualified(pkg: P, namespace: Vec<Name>, name: Name) -> Self {
        Self {
            pkg,
            namespace,
            name,
        }
    }

    pub fn key(&self) -> &P {
        &self.pkg
    }

    pub fn namespace(&self) -> &Vec<Name> {
        &self.namespace
    }

    pub fn name(&self) -> &Name {
        &self.name
    }

    pub fn map_key<Q>(&self, f: impl FnOnce(&P) -> Q) -> QualifiedTypeName<Q>
    where
        Name: Clone,
    {
        QualifiedTypeName {
            pkg: f(&self.pkg),
            namespace: self.namespace.clone(),
            name: self.name.clone(),
        }
    }

    pub fn try_map_key<Q, E>(
        &self,
        f: impl FnOnce(&P) -> Result<Q, E>,
    ) -> Result<QualifiedTypeName<Q>, E> {
        Ok(QualifiedTypeName {
            pkg: f(&self.pkg)?,
            namespace: self.namespace.clone(),
            name: self.name.clone(),
        })
    }

    fn path_in_package(&self) -> Vec<&str> {
        self.namespace
            .iter()
            .map(Name::as_str)
            .chain(std::iter::once(self.name.as_str()))
            .collect()
    }

    #[cfg(feature = "salsa")]
    fn is_root_item(&self, name: &str) -> bool {
        self.namespace.is_empty() && self.name.as_str() == name
    }
}

#[cfg(feature = "salsa")]
impl DeclName {
    pub fn in_root(root: SourceRoot, namespace: Vec<Name>, name: Name) -> Self {
        Self::qualified(root, namespace, name)
    }

    pub fn of_lang_item(lang: LangRoots, item: LangItem) -> Option<Self> {
        Some(Self::in_root(
            lang.get(item.package())?,
            item.namespace().to_vec(),
            item.name().clone(),
        ))
    }

    pub fn root(&self) -> SourceRoot {
        self.pkg
    }

    pub fn is_lang_root_type(&self, lang: LangRoots, package: LangPackage, name: &str) -> bool {
        lang.is(package, self.pkg) && self.is_root_item(name)
    }

    pub fn is_panic_interface(&self, lang: LangRoots) -> bool {
        Self::of_lang_item(lang, baml_base::PANIC_INTERFACE).as_ref() == Some(self)
    }

    pub fn builtin_primitive(&self, lang: LangRoots) -> Option<PrimitiveType> {
        lang.is(LangPackage::Baml, self.pkg)
            .then(|| PrimitiveType::from_builtin_class_path(&self.path_in_package()))
            .flatten()
    }

    pub fn builtin_alias(&self, lang: LangRoots) -> Option<&'static str> {
        lang.is(LangPackage::Baml, self.pkg)
            .then(|| {
                BuiltinTypeName::from_builtin_definition_path(&self.path_in_package())
                    .map(BuiltinTypeName::alias)
            })
            .flatten()
    }
}

impl QualifiedTypeName<Package> {
    pub fn new(pkg: Name, namespace: Vec<Name>, name: Name) -> Self {
        Self {
            pkg: Package::from_name(pkg),
            namespace,
            name,
        }
    }

    pub fn of_lang_item(item: LangItem) -> Self {
        Self::new(
            Name::new(item.package().manifest_name()),
            item.namespace().to_vec(),
            item.name().clone(),
        )
    }

    pub fn local(name: Name) -> Self {
        Self::qualified(Package::Local, Vec::new(), name)
    }

    pub fn package(&self) -> &Name {
        self.pkg.as_name()
    }

    pub fn is_local(&self) -> bool {
        matches!(self.pkg, Package::Local)
    }

    pub fn display_name(&self) -> Name {
        if let Some(alias) = crate::compiler_aliases::by_type_name(self)
            && matches!(alias.target, crate::compiler_aliases::AliasTarget::Media(_))
        {
            return Name::new(alias.display_name());
        }
        if self.is_local() {
            let parts: Vec<String> = self
                .namespace
                .iter()
                .map(std::string::ToString::to_string)
                .chain(std::iter::once(self.name.to_string()))
                .collect();
            Name::new(parts.join("."))
        } else {
            Name::new(self.to_string())
        }
    }

    pub fn from_dotted_path(path: &str) -> Self {
        let segments: Vec<&str> = path.split('.').collect();
        let name = Name::new(*segments.last().expect("path must be non-empty"));
        match segments.len() {
            0 | 1 => Self::local(name),
            _ => Self::new(
                Name::new(segments[0]),
                segments[1..segments.len() - 1]
                    .iter()
                    .map(|s| Name::new(*s))
                    .collect(),
                name,
            ),
        }
    }

    pub fn render_dotted(&self, user_facing: bool) -> String {
        let namespace = self
            .namespace
            .iter()
            .map(std::string::ToString::to_string)
            .collect::<Vec<_>>()
            .join(".");
        let elide = user_facing && self.is_local();
        let pkg = self.package();
        match (elide, namespace.is_empty()) {
            (true, true) => self.name.to_string(),
            (true, false) => format!("{namespace}.{}", self.name),
            (false, true) => format!("{}.{}", pkg, self.name),
            (false, false) => format!("{}.{namespace}.{}", pkg, self.name),
        }
    }

    pub fn builtin_primitive(&self) -> Option<PrimitiveType> {
        if self.package().as_str() != "baml" {
            return None;
        }
        PrimitiveType::from_builtin_class_path(&self.path_in_package())
    }

    pub fn builtin_alias(&self) -> Option<&'static str> {
        if self.package().as_str() != "baml" {
            return None;
        }
        BuiltinTypeName::from_builtin_definition_path(&self.path_in_package())
            .map(BuiltinTypeName::alias)
    }
}

pub const ADDRESSABLE_USER_PACKAGE: &str = "root";

pub const RESERVED_USER_PACKAGE: &str = "user";

pub const SYNTHETIC_EFFECT_PARAM_PREFIX: &str = "__effect_param_";

pub fn is_synthetic_effect_param(name: &Name) -> bool {
    name.as_str()
        .strip_prefix(SYNTHETIC_EFFECT_PARAM_PREFIX)
        .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
}

impl fmt::Display for QualifiedTypeName<Package> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.render_dotted(false))
    }
}

#[cfg(test)]
mod alias_tests {
    use baml_base::Name;

    use crate::{PrimitiveType, QualifiedTypeName};

    #[test]
    fn primitive_alias_class_path_roundtrips() {
        for p in PrimitiveType::ALL {
            let path: Vec<&str> = p.builtin_class_path().iter().map(Name::as_str).collect();
            assert_eq!(
                PrimitiveType::from_builtin_class_path(&path),
                Some(p),
                "round-trip failed for {p:?} via {path:?}"
            );
            assert_eq!(p.alias(), p.to_string());
        }
    }

    #[test]
    fn from_builtin_class_path_rejects_unknown() {
        assert_eq!(PrimitiveType::from_builtin_class_path(&["Nope"]), None);
        assert_eq!(
            PrimitiveType::from_builtin_class_path(&["media", "Nope"]),
            None
        );
    }

    fn baml_qtn(namespace: &[&str], name: &str) -> QualifiedTypeName {
        QualifiedTypeName::new(
            Name::new("baml"),
            namespace.iter().copied().map(Name::new).collect(),
            Name::new(name),
        )
    }

    #[test]
    fn builtin_alias_collapses_primitive_classes() {
        assert_eq!(baml_qtn(&[], "String").builtin_alias(), Some("string"));
        assert_eq!(baml_qtn(&[], "Int").builtin_alias(), Some("int"));
        assert_eq!(baml_qtn(&["media"], "Image").builtin_alias(), Some("image"));
        assert_eq!(baml_qtn(&["media"], "Pdf").builtin_alias(), Some("pdf"));
    }

    #[test]
    fn builtin_primitive_recognizes_companion_classes() {
        assert_eq!(
            baml_qtn(&[], "String").builtin_primitive(),
            Some(PrimitiveType::String)
        );
        assert_eq!(baml_qtn(&["media"], "Image").builtin_primitive(), None);
        assert_eq!(baml_qtn(&["json"], "json").builtin_primitive(), None);
    }

    #[test]
    fn builtin_alias_handles_json_special_case() {
        assert_eq!(baml_qtn(&["json"], "json").builtin_alias(), Some("json"));
        assert_eq!(baml_qtn(&["json"], "JsonObject").builtin_alias(), None);
    }

    #[test]
    fn builtin_alias_ignores_user_and_unaliased_types() {
        let user = QualifiedTypeName::new(Name::new("user"), vec![], Name::new("String"));
        assert_eq!(user.builtin_alias(), None);
        assert_eq!(baml_qtn(&[], "SomethingElse").builtin_alias(), None);
    }
}
