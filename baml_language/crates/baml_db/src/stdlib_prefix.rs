use std::collections::BTreeMap;

use baml_base::{SourceRoot, SourceRootKind};
pub use baml_compiler2_mir::OptLevel;

use crate::ProjectDatabase;

pub struct StdlibPrefix {
    /// Stdlib package name -> `borsh(BcuMeta)`, raw (no artifact envelope).
    pub interfaces: BTreeMap<String, Vec<u8>>,
}

pub fn stdlib_interfaces(db: &ProjectDatabase) -> BTreeMap<String, Vec<u8>> {
    use baml_compiler2_hir_ty::package_interface::export_interface;

    stdlib_roots(db)
        .map(|(name, root)| {
            let bytes = borsh::to_vec(&export_interface(db, root))
                .expect("a stdlib PackageInterface always serializes");
            (name, bytes)
        })
        .collect()
}

fn stdlib_roots(db: &ProjectDatabase) -> impl Iterator<Item = (String, SourceRoot)> + '_ {
    db.source_roots()
        .into_iter()
        .filter(|root| root.kind(db) == SourceRootKind::Stdlib)
        .map(|root| {
            let name = root
                .self_name(db)
                .unwrap_or_else(|| unreachable!("stdlib roots are named"));
            (name.to_string(), root)
        })
}

pub fn build_stdlib_prefix() -> StdlibPrefix {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let interfaces = stdlib_interfaces(&db);
    StdlibPrefix { interfaces }
}

type Artifact = (String, BTreeMap<String, Vec<u8>>);

pub fn encode_artifact(key: &str, prefix: &StdlibPrefix) -> Vec<u8> {
    let artifact: Artifact = (key.to_string(), prefix.interfaces.clone());
    borsh::to_vec(&artifact).expect("serialize the stdlib prefix artifact")
}

pub fn decode_artifact(key: &str, bytes: &[u8]) -> StdlibPrefix {
    let (found, interfaces): Artifact =
        borsh::from_slice(bytes).expect("decode the embedded stdlib prefix artifact");
    assert_eq!(
        found, key,
        "the embedded stdlib prefix was produced by a different build than the one consuming it"
    );
    StdlibPrefix { interfaces }
}
