pub trait Head: Clone + Ord + Eq + std::hash::Hash + std::fmt::Debug {}

impl<T: Clone + Ord + Eq + std::hash::Hash + std::fmt::Debug> Head for T {}

#[derive(Clone, Debug)]
pub struct TaggedTypeName {
    tag: crate::typetag::TypeTag,
    name: crate::DeclarationName,
}

impl TaggedTypeName {
    #[must_use]
    pub fn new(tag: crate::typetag::TypeTag, name: crate::DeclarationName) -> Self {
        Self { tag, name }
    }

    #[must_use]
    pub fn spelled(name: crate::TypeName) -> Self {
        Self {
            tag: crate::typetag::TypeTag::from_i64(crate::typetag::UNKNOWN),
            name: crate::DeclarationName::Declared(name),
        }
    }

    #[must_use]
    pub fn tag(&self) -> crate::typetag::TypeTag {
        self.tag
    }

    #[must_use]
    pub fn name(&self) -> &crate::DeclarationName {
        &self.name
    }

    #[must_use]
    pub fn display_name(&self) -> crate::Name {
        self.name.display_name()
    }

    #[must_use]
    pub fn declared(&self) -> Option<&crate::TypeName> {
        self.name.declared()
    }
}

impl PartialEq for TaggedTypeName {
    fn eq(&self, other: &Self) -> bool {
        self.tag == other.tag
    }
}

impl Eq for TaggedTypeName {}

impl std::hash::Hash for TaggedTypeName {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.tag.hash(state);
    }
}

impl Ord for TaggedTypeName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.tag.cmp(&other.tag)
    }
}

impl PartialOrd for TaggedTypeName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for TaggedTypeName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.name.fmt(f)
    }
}
