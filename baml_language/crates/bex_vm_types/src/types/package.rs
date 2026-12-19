use std::hash::{Hash, Hasher};

use baml_base::{LangPackage, Name};
use borsh::{BorshDeserialize, BorshSerialize};
use indexmap::IndexMap;

use crate::{
    AtomicValueSlot, GlobalIndex, HeapPtr, ObjectIndex, RuntimeCompileDiagnostic, TyTemplate,
    types::{DeclPath, interface::InterfaceBound},
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize)]
pub struct LocalName {
    pub namespace: Vec<Name>,
    pub name: Name,
}

impl LocalName {
    pub fn new(namespace: Vec<Name>, name: Name) -> Self {
        Self { namespace, name }
    }

    #[must_use]
    pub fn under(&self, package: &Name) -> baml_type::TypeName {
        baml_type::TypeName::new(package.clone(), self.namespace.clone(), self.name.clone())
    }

    #[must_use]
    pub fn render_under(&self, label: Option<&Name>) -> String {
        match label {
            Some(label) => format!("{label}.{self}"),
            None => self.to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LocalNameRef<'a> {
    pub namespace: &'a [Name],
    pub name: &'a Name,
}

impl Hash for LocalNameRef<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.namespace.hash(state);
        self.name.hash(state);
    }
}

impl indexmap::Equivalent<LocalName> for LocalNameRef<'_> {
    fn equivalent(&self, key: &LocalName) -> bool {
        key.namespace == self.namespace && key.name == *self.name
    }
}

impl std::fmt::Display for LocalName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for segment in &self.namespace {
            write!(f, "{}.", segment.as_str())?;
        }
        f.write_str(self.name.as_str())
    }
}

#[derive(Debug, Clone)]
pub struct Package {
    pub name: Name,
    pub kind: PackageKind,
    pub edges: IndexMap<Name, Edge>,
    pub metadata: Option<crate::identity::PackageMetadata>,
    pub build_id: Option<[u8; 16]>,
    pub classes: IndexMap<LocalName, HeapPtr>,
    pub enums: IndexMap<LocalName, HeapPtr>,
    pub interfaces: IndexMap<LocalName, HeapPtr>,
    pub impl_rules: IndexMap<HeapPtr, Vec<HeapPtr>>,
    pub type_aliases: IndexMap<LocalName, HeapPtr>,
    pub globals: IndexMap<DeclPath, u32>,
    pub slots: Slots,
    pub objects: Objects,
    pub surface: ExportSurface,
    pub init: Option<HeapPtr>,
    pub diagnostics: Vec<RuntimeCompileDiagnostic>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum PackageKind {
    Language(LangPackage),
    #[default]
    Ordinary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum EdgeKind {
    Dependency,
    ReExported,
}

#[derive(Debug, Clone)]
pub enum ExportSurface {
    Compiled(Vec<u8>),
    Projected {
        identity: baml_type::typetag::TypeTag,
    },
}

impl ExportSurface {
    #[must_use]
    pub fn projected() -> Self {
        Self::Projected {
            identity: baml_type::typetag::TypeTag::fresh_dynamic(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edge {
    pub target: HeapPtr,
    pub kind: EdgeKind,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ProgramEdge {
    pub name: Name,
    pub target: u32,
    pub kind: EdgeKind,
}

#[derive(Debug, Clone)]
pub enum Objects {
    Program,
    Own(Box<[HeapPtr]>),
}

impl Objects {
    pub fn own(&self) -> Option<&[HeapPtr]> {
        match self {
            Self::Own(objects) => Some(objects),
            Self::Program => None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Slots {
    Program { base: GlobalIndex },
    Own {
        cells: Box<[AtomicValueSlot]>,
        initialized: bool,
    },
}

impl Slots {
    pub fn own(&self) -> Option<&[AtomicValueSlot]> {
        match self {
            Self::Own { cells, .. } => Some(cells),
            Self::Program { .. } => None,
        }
    }
}

impl Package {
    #[must_use]
    pub fn empty(name: Name) -> Self {
        Self {
            name,
            kind: PackageKind::Ordinary,
            edges: IndexMap::new(),
            metadata: None,
            build_id: None,
            classes: IndexMap::new(),
            enums: IndexMap::new(),
            interfaces: IndexMap::new(),
            impl_rules: IndexMap::new(),
            type_aliases: IndexMap::new(),
            globals: IndexMap::new(),
            slots: Slots::Own {
                cells: Box::new([]),
                initialized: true,
            },
            objects: Objects::Own(Box::new([])),
            surface: ExportSurface::projected(),
            init: None,
            diagnostics: Vec::new(),
        }
    }

    pub fn accessible(&self, own: HeapPtr, name: &Name) -> Option<HeapPtr> {
        if self.name == *name {
            return Some(own);
        }
        self.edges.get(name).map(|edge| edge.target)
    }

    pub fn declaration(&self, namespace: &[Name], name: &Name) -> Option<HeapPtr> {
        let key = LocalNameRef { namespace, name };
        self.classes
            .get(&key)
            .or_else(|| self.enums.get(&key))
            .or_else(|| self.interfaces.get(&key))
            .or_else(|| self.type_aliases.get(&key))
            .copied()
    }

    pub fn dependencies(&self) -> impl Iterator<Item = HeapPtr> + '_ {
        self.edges.values().map(|edge| edge.target)
    }

    pub fn reexported(&self) -> impl Iterator<Item = HeapPtr> + '_ {
        self.edges
            .values()
            .filter(|edge| edge.kind == EdgeKind::ReExported)
            .map(|edge| edge.target)
    }
}

#[derive(Debug, Clone, Default, BorshSerialize, BorshDeserialize)]
pub struct ProgramPackage {
    pub name: Name,
    pub kind: PackageKind,
    pub edges: Vec<ProgramEdge>,
    pub classes: IndexMap<LocalName, ObjectIndex>,
    pub enums: IndexMap<LocalName, ObjectIndex>,
    pub interfaces: IndexMap<LocalName, ObjectIndex>,
    pub impl_rules: IndexMap<ObjectIndex, Vec<ProgramImplRule>>,
    pub type_aliases: IndexMap<LocalName, ObjectIndex>,
    pub interface_blob: Vec<u8>,
    pub metadata: Option<crate::identity::PackageMetadata>,
    pub build: Option<btel_types::BuildRecord>,
    pub init: Option<ObjectIndex>,
    pub globals: IndexMap<DeclPath, u32>,
    pub slot_base: GlobalIndex,
    pub objects: std::ops::Range<u32>,
}

impl ProgramPackage {
    #[must_use]
    pub fn global_slot(&self, path: &DeclPath) -> Option<GlobalIndex> {
        self.globals
            .get(path)
            .map(|&ordinal| GlobalIndex::from_raw(self.slot_base.raw() + ordinal as usize))
    }

    pub fn canonicalize_impl_rules(&mut self) {
        self.impl_rules.sort_keys();
        for rules in self.impl_rules.values_mut() {
            rules.sort_by_cached_key(|rule| {
                (
                    rule.for_ty_pattern.to_string(),
                    format!("{:?}", rule.for_ty_pattern),
                    format!("{:?}", rule.interface_args),
                    format!("{:?}", rule.generic_param_bounds),
                    format!("{:?}", rule.interface_assoc),
                )
            });
        }
    }
}

#[derive(Debug, Clone, BorshSerialize, BorshDeserialize)]
pub struct ProgramImplRule {
    pub interface_head: ObjectIndex,
    pub for_ty_pattern: TyTemplate,
    pub generic_param_bounds: Vec<Vec<InterfaceBound>>,
    pub interface_args: Vec<TyTemplate>,
    pub interface_assoc: Vec<(Name, TyTemplate)>,
    pub methods: IndexMap<Name, ProgramMethodImpl>,
    pub field_links: Box<[u32]>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImplCoherenceKey {
    pub for_ty_pattern: TyTemplate,
    pub interface_args: Vec<TyTemplate>,
    pub generic_param_bounds: Vec<Vec<InterfaceBound>>,
}

#[derive(Debug, Clone, BorshSerialize, BorshDeserialize)]
pub struct ProgramMethodImpl {
    pub fqn: ObjectIndex,
    pub frame: Vec<TyTemplate>,
}

#[cfg(test)]
mod tests {
    use baml_base::Name;
    use indexmap::IndexMap;

    use super::{LocalName, LocalNameRef};
    use crate::HeapPtr;

    #[test]
    fn a_borrowed_local_name_finds_the_owned_entry() {
        let mut table: IndexMap<LocalName, HeapPtr> = IndexMap::new();
        let table_entry = LocalName::new(vec![Name::new("toml")], Name::new("Table"));
        let root_entry = LocalName::new(Vec::new(), Name::new("Arg"));
        table.insert(table_entry, HeapPtr::null());
        table.insert(root_entry, HeapPtr::null());

        let toml = [Name::new("toml")];
        assert!(
            table
                .get(&LocalNameRef {
                    namespace: &toml,
                    name: &Name::new("Table"),
                })
                .is_some()
        );
        assert!(
            table
                .get(&LocalNameRef {
                    namespace: &[],
                    name: &Name::new("Arg"),
                })
                .is_some()
        );
        assert!(
            table
                .get(&LocalNameRef {
                    namespace: &[],
                    name: &Name::new("Table"),
                })
                .is_none()
        );
        assert!(
            table
                .get(&LocalNameRef {
                    namespace: &toml,
                    name: &Name::new("Arg"),
                })
                .is_none()
        );
    }
}
