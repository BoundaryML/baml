use baml_base::Name;
use bex_vm_types::{DeclPath, InterfaceBound, Object, ObjectIndex, TyTemplate, types::LocalName};
use borsh::{BorshDeserialize, BorshSerialize};

pub const IMPORT_BASE: usize = 1 << 31;

#[must_use]
pub fn import_ordinal(raw: usize) -> Option<usize> {
    raw.checked_sub(IMPORT_BASE)
}

#[must_use]
pub fn import_operand(ordinal: usize) -> usize {
    IMPORT_BASE + ordinal
}

pub type ItemPath = LocalName;

pub use baml_type::wire::{DepSlot, Dependencies, Digest, Locator};

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct DeclKey {
    pub dep: DepSlot,
    pub path: DeclPath,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImportEntry {
    pub key: DeclKey,
}

fn arrange_dependencies(dependencies: &mut Dependencies, imports: [&mut Vec<ImportEntry>; 2]) {
    let moved = dependencies.arrange();
    for entry in imports.into_iter().flatten() {
        if let Some(index) = entry.key.dep.dependency_index() {
            entry.key.dep = DepSlot::of_dependency_index(moved[index]);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum LocalRef {
    Class(u32),
    Enum(u32),
    Interface(u32),
    TypeAlias(u32),
    Code(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct MisplacedObject<'a> {
    pub bucket: &'static str,
    pub offset: usize,
    pub object: &'a Object,
}

#[must_use]
pub fn is_placed_as_is(object: &Object) -> bool {
    !matches!(
        object,
        Object::Class(_)
            | Object::Enum(_)
            | Object::Interface(_)
            | Object::TypeAlias(_)
            | Object::Package(_)
            | Object::ImplRule(_)
    )
}

impl CompilationUnit {
    #[must_use]
    pub fn misplaced_object(&self) -> Option<MisplacedObject<'_>> {
        misplaced_in("classes", &self.classes, |object| {
            matches!(object, Object::Class(_))
        })
        .or_else(|| {
            misplaced_in("enums", &self.enums, |object| {
                matches!(object, Object::Enum(_))
            })
        })
        .or_else(|| {
            misplaced_in("interfaces", &self.interfaces, |object| {
                matches!(object, Object::Interface(_))
            })
        })
        .or_else(|| {
            misplaced_in("type_alias_objects", &self.type_alias_objects, |object| {
                matches!(object, Object::TypeAlias(_))
            })
        })
        .or_else(|| misplaced_in("code", &self.code, is_placed_as_is))
    }
}

impl InitTail {
    #[must_use]
    pub fn misplaced_object(&self) -> Option<MisplacedObject<'_>> {
        misplaced_in("objects", &self.objects, is_placed_as_is)
    }
}

fn misplaced_in<'a>(
    bucket: &'static str,
    objects: &'a [Object],
    holds: fn(&Object) -> bool,
) -> Option<MisplacedObject<'a>> {
    objects
        .iter()
        .enumerate()
        .find(|(_, object)| !holds(object))
        .map(|(offset, object)| MisplacedObject {
            bucket,
            offset,
            object,
        })
}

impl LocalRef {
    #[must_use]
    pub fn holds(self, path: &DeclPath) -> bool {
        matches!(
            (path, self),
            (DeclPath::Class(_), Self::Class(_))
                | (DeclPath::Enum(_), Self::Enum(_))
                | (DeclPath::Interface(_), Self::Interface(_))
                | (DeclPath::TypeAlias(_), Self::TypeAlias(_))
                | (
                    DeclPath::Function(_) | DeclPath::InterfaceBody(_),
                    Self::Code(_)
                )
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ExportTable {
    pub objects: Vec<(DeclPath, LocalRef)>,
    pub globals: Vec<(DeclPath, u32)>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct ProgramImplRuleFrag {
    pub interface_head: ObjectIndex,
    pub for_ty_pattern: TyTemplate,
    pub generic_param_bounds: Vec<Vec<InterfaceBound>>,
    pub interface_args: Vec<TyTemplate>,
    pub interface_assoc: Vec<(Name, TyTemplate)>,
    pub methods: Vec<(Name, ProgramMethodImplFrag)>,
    pub field_links: Box<[u32]>,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct ProgramMethodImplFrag {
    pub code_offset: u32,
    pub frame: Vec<TyTemplate>,
}

#[derive(Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct CompilationUnit {
    pub dependencies: Dependencies,

    pub classes: Vec<Object>,
    pub enums: Vec<Object>,
    pub interfaces: Vec<Object>,
    pub type_alias_objects: Vec<Object>,
    pub code: Vec<Object>,

    pub object_imports: Vec<ImportEntry>,
    pub global_imports: Vec<ImportEntry>,
    pub exports: ExportTable,
    pub impl_rules: Vec<ProgramImplRuleFrag>,
}

impl CompilationUnit {
    #[must_use]
    pub fn in_deterministic_form(mut self) -> Self {
        arrange_dependencies(
            &mut self.dependencies,
            [&mut self.object_imports, &mut self.global_imports],
        );
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct PackageRecord {
    pub interface_blob: Vec<u8>,
    pub metadata: Option<bex_vm_types::identity::PackageMetadata>,
}

#[derive(Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct InitTail {
    pub dependencies: Dependencies,
    pub objects: Vec<Object>,
    pub object_imports: Vec<ImportEntry>,
    pub global_imports: Vec<ImportEntry>,
    pub slot_objects: Vec<u32>,
    pub init: Option<u32>,
}

impl InitTail {
    #[must_use]
    pub fn in_deterministic_form(mut self) -> Self {
        arrange_dependencies(
            &mut self.dependencies,
            [&mut self.object_imports, &mut self.global_imports],
        );
        self
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct EmittedPackage {
    pub unit: CompilationUnit,
    pub record: PackageRecord,
    pub tail: Option<InitTail>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_s_imports_follow_its_table_into_deterministic_form() {
        let mut dependencies = Dependencies::default();
        let zeta = dependencies.add_direct(Name::new("zeta"), [1; 32]);
        let alpha = dependencies.add_direct(Name::new("alpha"), [2; 32]);
        let import = |dep: DepSlot, name: &str| ImportEntry {
            key: DeclKey {
                dep,
                path: DeclPath::Class(ItemPath::new(Vec::new(), Name::new(name))),
            },
        };
        let unit = CompilationUnit {
            dependencies,
            object_imports: vec![import(zeta, "z"), import(DepSlot::SELF, "own")],
            global_imports: vec![import(alpha, "a")],
            ..CompilationUnit::default()
        }
        .in_deterministic_form();

        assert_eq!(unit.dependencies.arrangement_fault(), None);
        let digest_of = |entry: &ImportEntry| match unit.dependencies.get(entry.key.dep) {
            Some(Locator::Package { digest, .. }) => Some(digest[0]),
            Some(Locator::Prelude(_)) | None => None,
        };
        assert_eq!(digest_of(&unit.object_imports[0]), Some(1));
        assert_eq!(unit.object_imports[1].key.dep, DepSlot::SELF);
        assert_eq!(digest_of(&unit.global_imports[0]), Some(2));
        assert_eq!(unit.global_imports[0].key.dep, DepSlot(1));
        assert_eq!(unit.object_imports[0].key.dep, DepSlot(2));
    }
}
