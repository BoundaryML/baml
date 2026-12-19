use std::{
    collections::HashSet,
    ops::{Index, IndexMut},
};

use baml_base::Name;
use baml_linker_types::{CompilationUnit, InitTail, PackageRecord};
use bex_vm_types::Program;

mod assemble;
mod bind;
mod error;
mod layout;
mod order;
mod resolve;
mod space;
#[cfg(test)]
mod tests;

use assemble::Assembler;
pub use error::LinkError;
use order::{LayoutOrder, Objects, Slots};
use resolve::{Space, export_globals, export_objects};
use space::Resolved;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct LinkPackageId(pub u32);

impl LinkPackageId {
    fn of(index: usize) -> Self {
        Self(u32::try_from(index).expect("link sets fit u32"))
    }
}

#[derive(Clone, Debug)]
pub struct LinkPackage<'a> {
    pub name: Name,
    pub kind: bex_vm_types::types::PackageKind,
    pub edges: Vec<LinkEdge>,
    pub unit: &'a CompilationUnit,
    pub record: &'a PackageRecord,
    pub tail: Option<&'a InitTail>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkEdge {
    pub name: Name,
    pub target: LinkPackageId,
    pub kind: bex_vm_types::types::EdgeKind,
}

#[derive(Clone, Debug)]
pub struct LinkSet<'a> {
    pub packages: Vec<LinkPackage<'a>>,
    pub root: LinkPackageId,
}

impl<'a> LinkSet<'a> {
    fn ids(&self) -> impl Iterator<Item = LinkPackageId> + '_ {
        (0..self.packages.len()).map(LinkPackageId::of)
    }

    fn language_package(&self, language: baml_base::LangPackage) -> Option<LinkPackageId> {
        self.ids().find(|&id| {
            self.package(id).kind == bex_vm_types::types::PackageKind::Language(language)
        })
    }

    fn package(&self, id: LinkPackageId) -> &LinkPackage<'a> {
        &self.packages[id.0 as usize]
    }

    fn name(&self, id: LinkPackageId) -> &Name {
        &self.package(id).name
    }
}

pub fn link(set: &LinkSet<'_>) -> Result<Program, LinkError> {
    Linker { set }.link()
}

struct PerPackage<T>(Vec<T>);

impl<T> PerPackage<T> {
    fn try_from_set<'a>(
        set: &LinkSet<'a>,
        mut build: impl FnMut(LinkPackageId, &LinkPackage<'a>) -> Result<T, LinkError>,
    ) -> Result<Self, LinkError> {
        set.ids()
            .map(|id| build(id, set.package(id)))
            .collect::<Result<Vec<_>, _>>()
            .map(Self)
    }
}

impl<T> Index<LinkPackageId> for PerPackage<T> {
    type Output = T;

    fn index(&self, id: LinkPackageId) -> &T {
        &self.0[id.0 as usize]
    }
}

impl<T> IndexMut<LinkPackageId> for PerPackage<T> {
    fn index_mut(&mut self, id: LinkPackageId) -> &mut T {
        &mut self.0[id.0 as usize]
    }
}

struct Linker<'s, 'a> {
    set: &'s LinkSet<'a>,
}

impl Linker<'_, '_> {
    fn link(self) -> Result<Program, LinkError> {
        self.validate()?;
        let set = self.set;
        let order = LayoutOrder::new(set)?;
        let tables = self.bind_all()?;

        let slots = Slots::new(set, &order)?;
        let global_exports = export_globals(set, &slots)?;
        let globals = self.resolve(&tables, &global_exports, Space::Global)?;

        let objects = Objects::new(set, &order, &slots, &globals, &tables)?;
        let object_exports = export_objects(set, &objects)?;
        let resolved_objects = self.resolve(&tables, &object_exports, Space::Object)?;
        let (units, tails) = Resolved::zip(resolved_objects, globals);

        let assembler = Assembler {
            set,
            order: &order,
            slots: &slots,
            objects: &objects,
            exports: object_exports,
            units,
            tails,
        };
        assembler.assemble()
    }

    fn validate(&self) -> Result<(), LinkError> {
        if self.set.root.0 as usize >= self.set.packages.len() {
            return Err(LinkError::invalid(format!(
                "the root package {} is not in the set of {}",
                self.set.root.0,
                self.set.packages.len()
            )));
        }
        let mut language_packages = HashSet::new();
        for package in &self.set.packages {
            if let bex_vm_types::types::PackageKind::Language(language) = package.kind
                && !language_packages.insert(language)
            {
                return Err(LinkError::DuplicateLanguagePackage {
                    package: package.name.clone(),
                    language,
                });
            }
            layout::validate_objects(&package.name, package.unit, package.tail)?;
            let mut edges = HashSet::new();
            for edge in &package.edges {
                if !edges.insert(&edge.name) {
                    return Err(LinkError::DuplicateEdge {
                        package: package.name.clone(),
                        edge: edge.name.clone(),
                    });
                }
                if edge.target.0 as usize >= self.set.packages.len() {
                    return Err(LinkError::invalid(format!(
                        "package `{}` edge `{}` names package {} of {}",
                        package.name,
                        edge.name,
                        edge.target.0,
                        self.set.packages.len()
                    )));
                }
            }
        }
        Ok(())
    }
}
