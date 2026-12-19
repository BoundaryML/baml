use std::sync::OnceLock;

use crate::HeapPtr;

#[derive(Clone, Debug)]
pub enum Owner {
    Package(HeapPtr),
    Anonymous { witnesses: OnceLock<Box<[HeapPtr]>> },
}

impl Owner {
    #[must_use]
    pub const fn anonymous() -> Self {
        Self::Anonymous {
            witnesses: OnceLock::new(),
        }
    }

    pub fn set_witnesses(&self, rules: Box<[HeapPtr]>) {
        match self {
            Self::Anonymous { witnesses } => witnesses
                .set(rules)
                .unwrap_or_else(|_| unreachable!("a class's witnesses are registered once")),
            Self::Package(_) => unreachable!("a package-owned declaration holds no witnesses"),
        }
    }

    #[must_use]
    pub fn package(&self) -> Option<HeapPtr> {
        match self {
            Self::Package(package) => Some(*package),
            Self::Anonymous { .. } => None,
        }
    }

    #[must_use]
    pub fn witnesses(&self) -> &[HeapPtr] {
        match self {
            Self::Package(_) => &[],
            Self::Anonymous { witnesses } => witnesses.get().map_or(&[], |rules| &rules[..]),
        }
    }

    pub fn edges_mut(&mut self) -> &mut [HeapPtr] {
        match self {
            Self::Package(package) => std::slice::from_mut(package),
            Self::Anonymous { witnesses } => {
                witnesses.get_mut().map_or(&mut [], |rules| &mut rules[..])
            }
        }
    }
}

impl Owner {
    #[must_use]
    pub fn name_of(&self, path: &super::LocalName) -> crate::DeclarationName {
        declaration_name(self.package(), path)
    }
}

#[must_use]
pub fn declaration_name(
    package: Option<HeapPtr>,
    path: &super::LocalName,
) -> crate::DeclarationName {
    match package.and_then(package_label) {
        Some(label) => crate::DeclarationName::Declared(path.under(&label)),
        None => crate::DeclarationName::Anonymous(baml_base::Name::new(path.to_string())),
    }
}

#[must_use]
pub fn package_label(package: HeapPtr) -> Option<baml_base::Name> {
    if package.is_null() {
        return None;
    }
    #[expect(
        unsafe_code,
        reason = "a declaration's name reads its package's display name"
    )]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a declaration's owner edge points at a package")
    };
    Some(package.name.clone())
}

#[must_use]
pub fn package_compilation_unit_hash(
    package: HeapPtr,
) -> Option<crate::identity::CompilationUnitHash> {
    if package.is_null() {
        return None;
    }
    #[expect(
        unsafe_code,
        reason = "a function's telemetry metadata reads its package's hash"
    )]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a function's owner edge points at a package")
    };
    package
        .metadata
        .as_ref()
        .map(|metadata| metadata.compilation_unit_hash)
}

#[must_use]
pub fn package_build_id(package: HeapPtr) -> Option<[u8; 16]> {
    if package.is_null() {
        return None;
    }
    #[expect(
        unsafe_code,
        reason = "a function's telemetry metadata reads its package's build"
    )]
    let crate::Object::Package(package) = (unsafe { package.get() }) else {
        unreachable!("a function's owner edge points at a package")
    };
    package.build_id
}

impl Default for Owner {
    fn default() -> Self {
        Self::anonymous()
    }
}
