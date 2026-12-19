use std::collections::BTreeMap;

use baml_base::{SourceRoot, SourceRootKind};
pub use baml_compiler2_emit::OptLevel;
use baml_linker_types::EmittedPackage;

use crate::{
    ProjectDatabase,
    check::ProjectDiagnostics,
    program::{CheckedWorld, PackageCache},
};

pub struct StdlibPrefix {
    pub interfaces: BTreeMap<String, Vec<u8>>,
    pub packages: BTreeMap<String, EmittedPackage>,
    pub opt: OptLevel,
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

pub fn build_stdlib_prefix(opt: OptLevel) -> StdlibPrefix {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let interfaces = stdlib_interfaces(&db);
    let diagnostics = ProjectDiagnostics::collect(&db);
    let packages = stdlib_roots(&db)
        .map(|(name, root)| {
            let emitted = CheckedWorld::check(&diagnostics, root)
                .unwrap_or_else(|refused| panic!("the embedded stdlib checks clean: {refused}"))
                .emit_package(opt)
                .expect("the embedded stdlib always compiles cleanly");
            (name, emitted)
        })
        .collect();
    StdlibPrefix {
        interfaces,
        packages,
        opt,
    }
}

impl PackageCache for StdlibPrefix {
    fn load(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        root: SourceRoot,
        opt: OptLevel,
    ) -> Option<EmittedPackage> {
        if opt != self.opt || root.kind(db) != SourceRootKind::Stdlib {
            return None;
        }
        let name = root.self_name(db)?;
        self.packages.get(name.as_str()).cloned()
    }

    fn store(
        &self,
        _db: &dyn baml_compiler2_hir::Db,
        _root: SourceRoot,
        _opt: OptLevel,
        _emitted: &EmittedPackage,
    ) {
    }
}

type Artifact = (
    String,
    BTreeMap<String, Vec<u8>>,
    Vec<(u8, BTreeMap<String, EmittedPackage>)>,
);

fn raw_level(opt: OptLevel) -> u8 {
    match opt {
        OptLevel::Zero => 0,
        OptLevel::One => 1,
        OptLevel::Two => 2,
    }
}

fn opt_level(raw: u8) -> OptLevel {
    match raw {
        0 => OptLevel::Zero,
        1 => OptLevel::One,
        2 => OptLevel::Two,
        other => panic!("{other} is not an OptLevel"),
    }
}

pub fn encode_artifact(key: &str, prefixes: Vec<StdlibPrefix>) -> Vec<u8> {
    let mut interfaces: Option<BTreeMap<String, Vec<u8>>> = None;
    let mut levels: Vec<(u8, BTreeMap<String, EmittedPackage>)> =
        Vec::with_capacity(prefixes.len());
    for prefix in prefixes {
        let raw = raw_level(prefix.opt);
        assert!(
            !levels.iter().any(|(seen, _)| *seen == raw),
            "two stdlib prefixes were built at {:?}",
            prefix.opt
        );
        match &interfaces {
            None => interfaces = Some(prefix.interfaces),
            Some(first) => assert_eq!(
                first, &prefix.interfaces,
                "stdlib package interfaces differ between optimization levels, but they are \
                 derived before lowering and must not"
            ),
        }
        levels.push((raw, prefix.packages));
    }
    let artifact: Artifact = (
        key.to_string(),
        interfaces.expect("encode_artifact needs at least one prefix"),
        levels,
    );
    borsh::to_vec(&artifact).expect("serialize the stdlib prefix artifact")
}

pub fn decode_artifact(key: &str, bytes: &[u8]) -> BTreeMap<OptLevel, StdlibPrefix> {
    let (found, interfaces, levels): Artifact =
        borsh::from_slice(bytes).expect("decode the embedded stdlib prefix artifact");
    assert_eq!(
        found, key,
        "the embedded stdlib prefix was produced by a different build than the one consuming it"
    );
    levels
        .into_iter()
        .map(|(raw, packages)| {
            let opt = opt_level(raw);
            (
                opt,
                StdlibPrefix {
                    interfaces: interfaces.clone(),
                    packages,
                    opt,
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use baml_base::Name;
    use baml_compiler2_emit::{function_path, impl_body_path};
    use baml_compiler2_hir::{
        item_data::{file_impls, impl_block_data},
        package::owns_no_slot,
    };
    use baml_compiler2_hir_ty::{
        extern_loc::{
            ExternRowAddr, exported_impl_identity, extern_impl_block, extern_impl_method,
        },
        package_interface::{export_interface, package_interface},
    };
    use bex_vm_types::{BodyKey, DeclPath};

    use super::*;
    use crate::SourceRootSpec;

    const FIXTURE: &str = r#"
interface Show {
    function show(self) -> string throws never
}
interface Conv<A> {
    function to(self) -> A throws never
}
interface Tag {
    function tag(self) -> int throws never
}
class Box<T> {
    v: T,
}
class Wrapper<T> {
    w: T,
}
class Cell {
    n: int,
}
type IntBox = Box<int>;
type Nested = Wrapper<IntBox>;
type Json = int | string | Json[];
implements Show for IntBox {
    function show(self) -> string throws never { "intbox" }
}
implements Show for Nested {
    function show(self) -> string throws never { "nested" }
}
implements Show for Box<Json> {
    function show(self) -> string throws never { "json box" }
}
implements Conv<IntBox> for Cell {
    function to(self) -> IntBox throws never { Box { v: self.n } }
}
implements<T extends Tag & Show & baml.ops.Compare> Show for Wrapper<T> {
    function show(self) -> string throws never { "w" }
}
implements<T extends Show & Tag> Tag for Box<T[]> {
    function tag(self) -> int throws never { 1 }
}
implements<T extends baml.iter.Iterable<Item = int>> Tag for Wrapper<Box<T>> {
    function tag(self) -> int throws never { 2 }
}
implements Tag for Cell {
    function tag(self) -> int throws never { 3 }
}
implements Show for Cell {
    function show(self) -> string throws never { "cell" }
}
implements baml.ops.Compare for Cell {
    function cmp(self, other: Self) -> baml.ops.Ordering throws never { self.n.cmp(other.n) }
}
implements<E> Show for Box<(int) -> int throws E> {
    function show(self) -> string throws never { "fn box" }
}
"#;

    const ARRAY_ITER: &str = "InterfaceBody(ImplMethod(ImplBodyKey { interface: InterfaceKey { \
        package: EdgePath([]), path: LocalName { namespace: [\"iter\"], name: \"Iterable\" } }, \
        coherence: ImplBodyCoherence { for_ty_pattern: List(TypeArgRef(0)), interface_args: [], \
        generic_param_bounds: [[]] }, method: \"iter\" }))";

    fn exported(
        db: &ProjectDatabase,
        roots: &[(String, SourceRoot)],
    ) -> HashSet<(String, DeclPath)> {
        let mut paths = HashSet::new();
        for (name, root) in roots {
            for &file in root.files(db) {
                for &block in file_impls(db, file) {
                    for &method in &impl_block_data(db, block).methods {
                        if !owns_no_slot(db, method) {
                            paths.insert((name.clone(), function_path(db, method)));
                        }
                    }
                }
            }
        }
        paths
    }

    fn imported(
        db: &ProjectDatabase,
        roots: &[(String, SourceRoot)],
    ) -> HashSet<(String, DeclPath)> {
        let mut paths = HashSet::new();
        for (name, root) in roots {
            for row in &package_interface(db, *root).impls {
                let block = extern_impl_block(db, *root, exported_impl_identity(row))
                    .expect("an exported impl row is a block");
                for method in &row.methods {
                    if method
                        .builtin_kind
                        .is_some_and(baml_compiler2_ast::BuiltinKind::lowers_at_call_site)
                    {
                        continue;
                    }
                    let function = extern_impl_method(db, block, &method.name)
                        .expect("a provided method is a row");
                    let ExternRowAddr::ImplProvided {
                        package,
                        identity,
                        method,
                    } = function.addr(db)
                    else {
                        unreachable!("a provided method's row is impl-provided")
                    };
                    paths.insert((
                        name.clone(),
                        impl_body_path(db, *package, identity, method.clone()),
                    ));
                }
            }
        }
        paths
    }

    #[test]
    fn every_stdlib_impl_body_path_is_the_same_for_its_exporter_and_an_importer() {
        let mut source = ProjectDatabase::new();
        source.ensure_stdlib_sources();
        let user = source
            .add_source_root(SourceRootSpec::new("/fixture", SourceRootKind::Workspace))
            .expect("a fresh path");
        source
            .add_or_update_file_in(user, std::path::Path::new("fixture.baml"), FIXTURE)
            .unwrap();
        crate::testing::assert_no_diagnostic_errors(&source);
        let mut source_roots: Vec<_> = stdlib_roots(&source).collect();
        source_roots.push(("fixture".to_string(), user));
        let exported = exported(&source, &source_roots);

        let mut served = ProjectDatabase::new();
        served.ensure_precompiled_stdlib(&stdlib_interfaces(&source));
        let blob = baml_artifact::encode(
            baml_artifact::ArtifactKind::PackageInterface,
            &export_interface(&source, user),
        )
        .expect("an interface encodes");
        let served_user = served
            .add_source_root(
                SourceRootSpec::new("/served", SourceRootKind::Dependency)
                    .named(Name::new("fixture"))
                    .served_from(blob),
            )
            .expect("the fixture's interface mounts");
        let mut served_roots: Vec<_> = stdlib_roots(&served).collect();
        served_roots.push(("fixture".to_string(), served_user));
        let imported = imported(&served, &served_roots);

        let only_exported: Vec<_> = exported.difference(&imported).collect();
        let only_imported: Vec<_> = imported.difference(&exported).collect();
        assert!(
            only_exported.is_empty() && only_imported.is_empty(),
            "exported but not derived by an importer: {only_exported:#?}\n\
             derived by an importer but not exported: {only_imported:#?}"
        );
        let fixture_bodies = exported
            .iter()
            .filter(|(package, _)| package == "fixture")
            .count();
        assert_eq!(fixture_bodies, 11, "every fixture body is compared");
        let iter = exported
            .iter()
            .find(|(package, path)| {
                package == "baml"
                    && matches!(path, DeclPath::InterfaceBody(BodyKey::ImplMethod(key))
                        if key.method.as_str() == "iter"
                            && matches!(key.coherence.for_ty_pattern, baml_type::TyTemplate::List(_)))
            })
            .map(|(_, path)| format!("{path:?}"))
            .expect("the array's `iter` is among the bodies compared");
        assert_eq!(iter, ARRAY_ITER);
    }
}
