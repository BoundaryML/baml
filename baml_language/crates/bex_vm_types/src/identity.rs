use baml_base::PackageClaim;
use borsh::{BorshDeserialize, BorshSerialize};

macro_rules! content_hash {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
        pub struct $name(pub [u8; 32]);

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
            }
        }
    };
}

content_hash! {
    PackageInterfaceHash
}

content_hash! {
    CompilationUnitHash
}

content_hash! {
    SourceHash
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct PackageMetadata {
    pub compilation_unit_hash: CompilationUnitHash,
    pub package_interface: PackageInterfaceHash,
    pub dependencies: Vec<PackageInterfaceHash>,
    pub claimed: PackageClaim,
    pub compiler_version: String,
}

impl PackageMetadata {
    #[must_use]
    pub fn record(&self) -> btel_types::PackageRecord {
        btel_types::PackageRecord {
            compilation_unit_hash: self.compilation_unit_hash.0,
            package_interface: self.package_interface.0,
            dependencies: self.dependencies.iter().map(|hash| hash.0).collect(),
            name: self.claimed.identity.name.clone().unwrap_or_default(),
            version: self.claimed.version.clone(),
            compiler_version: self.compiler_version.clone(),
        }
    }
}

pub struct CompilationUnitHasher(sha2::Sha256);

impl CompilationUnitHasher {
    #[must_use]
    pub fn new(interface: PackageInterfaceHash, claimed_version: Option<&str>) -> Self {
        use sha2::Digest;
        let mut hasher = sha2::Sha256::new();
        hasher.update(b"baml-compilation-unit-v2");
        update_framed(&mut hasher, baml_version::CANONICAL_VERSION.as_bytes());
        hasher.update(interface.0);
        hasher.update([u8::from(claimed_version.is_some())]);
        if let Some(version) = claimed_version {
            update_framed(&mut hasher, version.as_bytes());
        }
        Self(hasher)
    }

    #[must_use]
    pub fn finish(self) -> CompilationUnitHash {
        use sha2::Digest;
        CompilationUnitHash(self.0.finalize().into())
    }
}

impl std::io::Write for CompilationUnitHasher {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn normalize_for_unit_hash(objects: &mut [crate::Object]) {
    let nowhere = baml_base::Span::default();
    for object in objects {
        let crate::Object::Function(function) = object else {
            continue;
        };
        if function.source_file.contains('\\') {
            function.source_file = function.source_file.replace('\\', "/");
        }
        function.span = nowhere;
        function.bytecode.line_table.clear();
        if let Some(compact) = &mut function.bytecode.compact {
            compact.line_table.clear();
        }
        for local in &mut function.debug_locals {
            local.scope_span = nowhere;
        }
    }
}

#[must_use]
pub fn package_source_hash<'a>(files: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> SourceHash {
    use sha2::Digest;
    let mut sorted: Vec<(&str, &[u8])> = files.into_iter().collect();
    sorted.sort_by(|left, right| left.0.as_bytes().cmp(right.0.as_bytes()));
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"baml-package-source-v1");
    for (path, bytes) in sorted {
        update_framed(&mut hasher, path.as_bytes());
        update_framed(&mut hasher, bytes);
    }
    SourceHash(hasher.finalize().into())
}

#[derive(Clone, Copy, Debug)]
pub struct LinkedPackage<'a> {
    pub unit: CompilationUnitHash,
    pub edges: &'a [crate::types::ProgramEdge],
}

#[must_use]
pub fn linked_program_id(root: u32, packages: &[LinkedPackage<'_>]) -> [u8; 16] {
    use sha2::Digest;
    let count = |len: usize| u64::try_from(len).unwrap_or(u64::MAX).to_be_bytes();
    let mut hasher = sha2::Sha256::new();
    hasher.update(b"baml-linked-program-v1");
    hasher.update(root.to_be_bytes());
    hasher.update(count(packages.len()));
    for package in packages {
        hasher.update(package.unit.0);
        hasher.update(count(package.edges.len()));
        for edge in package.edges {
            update_framed(&mut hasher, edge.name.as_str().as_bytes());
            hasher.update(edge.target.to_be_bytes());
            hasher.update([match edge.kind {
                crate::types::EdgeKind::Dependency => 0u8,
                crate::types::EdgeKind::ReExported => 1,
            }]);
        }
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut id = [0u8; 16];
    id.copy_from_slice(&digest[..16]);
    id[6] = (id[6] & 0x0f) | 0x80;
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}

fn update_framed(hasher: &mut sha2::Sha256, bytes: &[u8]) {
    use sha2::Digest;
    hasher.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_be_bytes());
    hasher.update(bytes);
}

#[must_use]
pub fn program_content_hash<'a, P: AsRef<[u8]>>(
    files: impl IntoIterator<Item = (P, &'a [u8])>,
) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut sorted: Vec<(P, &[u8])> = files.into_iter().collect();
    sorted.sort_by(|left, right| left.0.as_ref().cmp(right.0.as_ref()));
    let mut hasher = Sha256::new();
    hasher.update(b"baml-program-v1");
    let mut framed = |bytes: &[u8]| {
        hasher.update(u64::try_from(bytes.len()).unwrap_or(u64::MAX).to_be_bytes());
        hasher.update(bytes);
    };
    framed(baml_version::CANONICAL_VERSION.as_bytes());
    for (path, bytes) in sorted {
        framed(path.as_ref());
        framed(bytes);
    }
    hasher.finalize().into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn program_content_hash_is_order_independent_and_byte_sensitive() {
        let base = program_content_hash([
            ("b.baml", b"beta".as_slice()),
            ("a.baml", b"alpha".as_slice()),
        ]);
        let reordered = program_content_hash([
            ("a.baml", b"alpha".as_slice()),
            ("b.baml", b"beta".as_slice()),
        ]);
        assert_eq!(base, reordered, "input order must not matter");
        let comment_flip = program_content_hash([
            ("a.baml", b"alpha ".as_slice()),
            ("b.baml", b"beta".as_slice()),
        ]);
        assert_ne!(base, comment_flip, "any byte change splits the identity");
        let path_flip = program_content_hash([
            ("a2.baml", b"alpha".as_slice()),
            ("b.baml", b"beta".as_slice()),
        ]);
        assert_ne!(base, path_flip, "path bytes are part of the identity");
        if baml_version::CANONICAL_VERSION == "0.17.0" {
            assert_eq!(
                hex::encode(base),
                "e98260b82b3b024bcc7d3b56fee3632a840cc8b05abf9ebcbd28882b16ef3049"
            );
        }
    }

    #[test]
    fn version_and_first_path_cannot_be_confused() {
        use sha2::{Digest, Sha256};

        fn formula(version: &str, path: &str, bytes: &[u8]) -> [u8; 32] {
            let mut hasher = Sha256::new();
            hasher.update(b"baml-program-v1");
            for field in [version.as_bytes(), path.as_bytes(), bytes] {
                hasher.update((field.len() as u64).to_be_bytes());
                hasher.update(field);
            }
            hasher.finalize().into()
        }

        assert_eq!(
            program_content_hash([("a.baml", b"alpha".as_slice())]),
            formula(baml_version::CANONICAL_VERSION, "a.baml", b"alpha"),
            "the entry point must hash the documented framing"
        );

        assert_ne!(
            formula("0.17.1", "0a.baml", b"same"),
            formula("0.17.10", "a.baml", b"same"),
            "a version boundary must not be absorbed into the first path"
        );
    }

    #[test]
    fn package_source_hash_is_the_hash_bcs_verifies() {
        use std::fmt::Write as _;
        let hash = package_source_hash([("main.baml", b"hello".as_slice())]);
        let mut hex = String::new();
        for byte in hash.0 {
            write!(hex, "{byte:02x}").unwrap();
        }
        assert_eq!(
            hex,
            "72659bc07e31fabd0451aee9113c58816e63d541556e402bc8d6938ef354cd1d"
        );
    }

    #[test]
    fn package_source_hash_is_order_independent_and_version_free() {
        use sha2::{Digest, Sha256};

        let files = [
            ("b.baml", b"beta".as_slice()),
            ("a.baml", b"alpha".as_slice()),
        ];
        let base = package_source_hash(files);
        assert_eq!(
            base,
            package_source_hash([files[1], files[0]]),
            "input order must not matter"
        );
        assert_ne!(
            base,
            package_source_hash([files[0], ("a.baml", b"alpha ".as_slice())])
        );
        assert_ne!(
            package_source_hash([("a\0b.baml", b"c".as_slice())]),
            package_source_hash([("a.baml", b"\0bc".as_slice())]),
            "field boundaries must not depend on the content bytes"
        );

        let mut hasher = Sha256::new();
        hasher.update(b"baml-package-source-v1");
        for field in [b"a.baml".as_slice(), b"alpha", b"b.baml", b"beta"] {
            hasher.update((field.len() as u64).to_be_bytes());
            hasher.update(field);
        }
        assert_eq!(base.0, <[u8; 32]>::from(hasher.finalize()));
    }

    #[test]
    fn linked_program_id_is_a_uuid_v8_of_the_link_set() {
        use crate::types::{EdgeKind, ProgramEdge};

        let a = CompilationUnitHash([1; 32]);
        let b = CompilationUnitHash([2; 32]);
        let edge = |name: &str, target, kind| ProgramEdge {
            name: baml_base::Name::new(name),
            target,
            kind,
        };
        let to_first = [edge("lib", 0, EdgeKind::Dependency)];
        let id = |root, packages: &[(CompilationUnitHash, &[ProgramEdge])]| {
            let packages: Vec<_> = packages
                .iter()
                .map(|&(unit, edges)| LinkedPackage { unit, edges })
                .collect();
            linked_program_id(root, &packages)
        };
        let base = id(1, &[(a, &[]), (b, &to_first)]);
        assert_eq!(base, id(1, &[(a, &[]), (b, &to_first)]));
        assert_ne!(base, id(0, &[(a, &[]), (b, &to_first)]), "the root");
        assert_ne!(base, id(1, &[(b, &to_first), (a, &[])]), "the order");
        assert_ne!(base, id(1, &[(a, &[])]));
        for other in [
            edge("lib", 1, EdgeKind::Dependency),
            edge("other", 0, EdgeKind::Dependency),
            edge("lib", 0, EdgeKind::ReExported),
        ] {
            let rebound = std::slice::from_ref(&other);
            assert_ne!(base, id(1, &[(a, &[]), (b, rebound)]), "{other:?}");
        }
        assert_ne!(base, id(1, &[(a, &to_first), (b, &[])]), "the edge's owner");
        assert_eq!(base[6] >> 4, 8, "version 8");
        assert_eq!(base[8] >> 6, 0b10, "RFC 9562 variant");
    }

    #[test]
    fn unit_hash_form_drops_positions_and_spells_paths_with_slashes() {
        let function = |source_file: &str, file: u32| {
            let mut function = crate::relink::tests::test_function();
            function.source_file = source_file.to_owned();
            function.span.file_id = baml_base::FileId::new(file);
            let mut objects = [crate::Object::Function(Box::new(function))];
            normalize_for_unit_hash(&mut objects);
            borsh::to_vec(&objects).unwrap()
        };
        assert_eq!(function("a\\main.baml", 3), function("a/main.baml", 9));
        assert_ne!(function("a/main.baml", 3), function("b/main.baml", 3));
    }

    #[test]
    fn compilation_unit_hash_covers_interface_and_content() {
        use std::io::Write as _;

        let versioned = |interface: [u8; 32], version: Option<&str>, content: &[u8]| {
            let mut hasher = CompilationUnitHasher::new(PackageInterfaceHash(interface), version);
            hasher.write_all(content).unwrap();
            hasher.finish()
        };
        let hash = |interface, content: &[u8]| versioned(interface, None, content);
        let base = hash([1; 32], b"unit");
        assert_eq!(base, hash([1; 32], b"unit"));
        assert_ne!(base, hash([2; 32], b"unit"), "the interface is an input");
        assert_ne!(base, hash([1; 32], b"unit2"), "the content is an input");
        let version = versioned([1; 32], Some("1.0.0"), b"unit");
        assert_ne!(base, version, "the claimed version is an input");
        assert_ne!(version, versioned([1; 32], Some("1.0.1"), b"unit"));
        assert_ne!(base, versioned([1; 32], Some(""), b"unit"));
        assert_eq!(
            format!("{:?}", PackageInterfaceHash([0xab; 32])),
            format!("PackageInterfaceHash({})", "ab".repeat(32))
        );
    }

    #[test]
    fn path_and_content_boundaries_cannot_be_confused() {
        assert_ne!(
            program_content_hash([("a\0b.baml", b"c".as_slice())]),
            program_content_hash([("a.baml", b"\0bc".as_slice())]),
            "field boundaries must not depend on the content bytes"
        );
    }
}
