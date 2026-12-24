//! What a compile records about a package (BEP-085): the hash of its
//! interface, the hash of its compiled output, and what its manifest claims:
//! which package it is, which both hashes cover, and which version, which only
//! the second does.
//!
//! None of this is visible from BAML: the hashes are metadata for tooling
//! and telemetry, so the scenarios drive the emitter directly.

use baml_base::{ClaimedIdentity, Dependency, Name, PackageClaim, SourceRoot};
use baml_compiler2_emit::emit_package;
use baml_compiler2_hir_ty::package_interface::{
    COMPILER_VERSION, export_interface, interface_digest,
};
use baml_compiler2_mir::lower_package;
use baml_db::{CheckedWorld, OptLevel, ProjectDatabase, SourceRootKind, SourceRootSpec};
use bex_vm_types::identity::{PackageInterfaceHash, PackageMetadata};

const LIB: &str = "function answer() -> int {\n    42\n}\n";
const APP: &str = "function main() -> int {\n    lib.answer()\n}\n";

fn claim(name: &str, version: &str) -> PackageClaim {
    PackageClaim {
        identity: ClaimedIdentity {
            name: Some(name.to_owned()),
            ..ClaimedIdentity::default()
        },
        version: Some(version.to_owned()),
    }
}

/// A database with the stdlib, a `lib` dependency root, and an `app`
/// workspace root that reaches it as `lib`.
fn world(lib: &str, lib_claim: PackageClaim) -> (ProjectDatabase, SourceRoot, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let lib_root = db
        .add_source_root(
            SourceRootSpec::new("/package-metadata/lib", SourceRootKind::Dependency)
                .claiming(lib_claim),
        )
        .expect("a dependency root");
    db.add_or_update_file_in(
        lib_root,
        std::path::Path::new("/package-metadata/lib/lib.baml"),
        lib,
    )
    .unwrap();
    let app_root = db
        .add_source_root(
            SourceRootSpec::new("/package-metadata/app", SourceRootKind::Workspace)
                .claiming(claim("app", "0.1.0"))
                .depending_on(vec![Dependency {
                    name: Name::new("lib"),
                    root: lib_root,
                }]),
        )
        .expect("a workspace root");
    db.add_or_update_file_in(
        app_root,
        std::path::Path::new("/package-metadata/app/main.baml"),
        APP,
    )
    .unwrap();
    (db, lib_root, app_root)
}

fn metadata(db: &ProjectDatabase, root: SourceRoot) -> PackageMetadata {
    emit_package(db, root, OptLevel::One)
        .expect("the package emits")
        .record
        .metadata
        .expect("the emitter records every package's metadata")
}

#[test]
fn metadata_states_the_hashes_the_claim_and_what_was_compiled_against() {
    let (db, lib, app) = world(LIB, claim("lib", "1.0.0"));
    let lib_meta = metadata(&db, lib);
    let app_meta = metadata(&db, app);

    assert_eq!(lib_meta.claimed, claim("lib", "1.0.0"));
    assert_eq!(app_meta.claimed, claim("app", "0.1.0"));
    assert_eq!(lib_meta.compiler_version, COMPILER_VERSION);
    assert_eq!(
        lib_meta.package_interface,
        PackageInterfaceHash(interface_digest(&db, lib)),
        "the recorded interface hash is the digest dependents bind"
    );
    assert!(
        app_meta.dependencies.contains(&lib_meta.package_interface),
        "a package names the interface of every package it reaches"
    );
    assert!(
        app_meta.dependencies.len() > 1,
        "the language packages are reached too"
    );
    assert_ne!(
        lib_meta.compilation_unit_hash,
        app_meta.compilation_unit_hash
    );
}

#[test]
fn equal_builds_record_equal_metadata() {
    let (first, first_lib, first_app) = world(LIB, claim("lib", "1.0.0"));
    let (second, second_lib, second_app) = world(LIB, claim("lib", "1.0.0"));
    assert_eq!(metadata(&first, first_lib), metadata(&second, second_lib));
    assert_eq!(metadata(&first, first_app), metadata(&second, second_app));
}

#[test]
fn a_body_change_moves_the_unit_hash_and_spares_dependents() {
    let (base, base_lib, base_app) = world(LIB, claim("lib", "1.0.0"));
    let (edited, edited_lib, edited_app) = world(
        "function answer() -> int {\n    43\n}\n",
        claim("lib", "1.0.0"),
    );
    let (before, after) = (metadata(&base, base_lib), metadata(&edited, edited_lib));
    assert_eq!(
        before.package_interface, after.package_interface,
        "a body is not part of the interface"
    );
    assert_ne!(before.compilation_unit_hash, after.compilation_unit_hash);
    assert_eq!(
        metadata(&base, base_app),
        metadata(&edited, edited_app),
        "a dependent compiles against the interface alone"
    );
}

#[test]
fn whitespace_and_comments_are_not_content() {
    let (base, base_lib, _) = world(LIB, claim("lib", "1.0.0"));
    for restyled in [
        "function answer() -> int { 42 }\n",
        "\n\n// The answer.\nfunction answer()\n    -> int\n{\n\n    42 // forty-two\n}\n",
    ] {
        let (edited, edited_lib, _) = world(restyled, claim("lib", "1.0.0"));
        assert_eq!(
            metadata(&base, base_lib),
            metadata(&edited, edited_lib),
            "{restyled:?}"
        );
    }
}

#[test]
fn a_signature_change_moves_both_hashes_and_the_dependents() {
    let (base, base_lib, base_app) = world(LIB, claim("lib", "1.0.0"));
    let (edited, edited_lib, edited_app) = world(
        "function answer() -> int {\n    42\n}\n\nfunction other() -> int {\n    1\n}\n",
        claim("lib", "1.0.0"),
    );
    let (before, after) = (metadata(&base, base_lib), metadata(&edited, edited_lib));
    assert_ne!(before.package_interface, after.package_interface);
    assert_ne!(before.compilation_unit_hash, after.compilation_unit_hash);
    let (app_before, app_after) = (metadata(&base, base_app), metadata(&edited, edited_app));
    assert_ne!(
        app_before.package_interface, app_after.package_interface,
        "an interface covers the interfaces it was exported against"
    );
    assert_ne!(
        app_before.compilation_unit_hash, app_after.compilation_unit_hash,
        "the unit binds the dependency's interface digest"
    );
}

#[test]
fn the_claimed_identity_is_part_of_both_hashes() {
    let (base, base_lib, base_app) = world(LIB, claim("lib", "1.0.0"));
    let lib = || claim("lib", "1.0.0").identity;
    for identity in [
        claim("renamed", "1.0.0").identity,
        ClaimedIdentity {
            organization: Some("acme".to_owned()),
            ..lib()
        },
        ClaimedIdentity {
            registry: Some("https://packages.example.com".to_owned()),
            ..lib()
        },
        ClaimedIdentity::default(),
    ] {
        let other = PackageClaim {
            identity,
            version: Some("1.0.0".to_owned()),
        };
        let (edited, edited_lib, edited_app) = world(LIB, other.clone());
        let (before, after) = (metadata(&base, base_lib), metadata(&edited, edited_lib));
        assert_ne!(
            before.package_interface, after.package_interface,
            "{other:?}"
        );
        assert_ne!(
            before.compilation_unit_hash, after.compilation_unit_hash,
            "{other:?}"
        );
        assert_ne!(
            metadata(&base, base_app).compilation_unit_hash,
            metadata(&edited, edited_app).compilation_unit_hash,
            "a dependent binds the interface it compiled against: {other:?}"
        );
    }
}

/// A release that leaves its package's interface alone is another compiled
/// package, and leaves everything its dependents are compiled to as it was, on
/// both compile paths.
#[test]
fn a_new_version_moves_the_unit_hash_and_spares_dependents() {
    let builds = [
        Some("1.0.0"),
        Some("1.0.1"),
        // A manifest with no version.
        None,
    ]
    .map(|version| {
        let claim = PackageClaim {
            version: version.map(str::to_owned),
            ..claim("lib", "")
        };
        let (db, lib, app) = world(LIB, claim.clone());
        let bmeta = |root| export_interface(&db, root).encode_artifact().unwrap();
        let bcu = |root, opt| {
            let module = lower_package(&db, root, opt).as_ref().expect("it lowers");
            assert_eq!(
                module.claimed_version.as_deref(),
                if root == lib { version } else { Some("0.1.0") },
            );
            module.encode_artifact().unwrap()
        };
        let linked = CheckedWorld::collect(&db, app)
            .expect("the world checks")
            .compile_bcu(OptLevel::One)
            .expect("the world links");
        let linked_lib = linked
            .packages
            .iter()
            .filter_map(|package| package.metadata.clone())
            .find(|metadata| metadata.claimed.identity == claim.identity)
            .expect("the program has the library");
        let linked_app = linked.packages[linked.root as usize].metadata.clone();
        assert_eq!(
            linked_lib.claimed, claim,
            "the linked path keeps the version"
        );
        assert_eq!(metadata(&db, lib).claimed, claim, "and so does the other");
        let spared = (
            bmeta(lib),
            bmeta(app),
            [OptLevel::Zero, OptLevel::Two].map(|opt| bcu(app, opt)),
            metadata(&db, app),
            linked_app.expect("the program's root has metadata"),
        );
        let moved = [
            bcu(lib, OptLevel::Zero),
            metadata(&db, lib).compilation_unit_hash.0.to_vec(),
            linked_lib.compilation_unit_hash.0.to_vec(),
        ];
        (spared, moved)
    });
    for (index, (spared, moved)) in builds.iter().enumerate() {
        for (other_spared, other_moved) in &builds[index + 1..] {
            assert!(spared == other_spared, "a dependent saw the version");
            for (this, other) in moved.iter().zip(other_moved) {
                assert_ne!(this, other);
            }
        }
    }
}

#[test]
fn restating_the_claim_invalidates_what_it_is_part_of() {
    let (mut db, lib, _) = world(LIB, claim("lib", "1.0.0"));
    let (interface, unit) = (interface_digest(&db, lib), metadata(&db, lib));
    db.set_package_claim(lib, claim("lib", "1.0.0"));
    assert_eq!(interface, interface_digest(&db, lib));
    assert_eq!(unit, metadata(&db, lib));
    db.set_package_claim(lib, claim("lib", "2.0.0"));
    assert_eq!(interface, interface_digest(&db, lib));
    assert_ne!(unit, metadata(&db, lib));
    db.set_package_claim(lib, claim("renamed", "2.0.0"));
    assert_ne!(interface, interface_digest(&db, lib));
}

#[test]
fn the_linked_program_carries_every_package_and_a_content_identity() {
    let (db, lib, app) = world(LIB, claim("lib", "1.0.0"));
    let program = CheckedWorld::collect(&db, app)
        .expect("the world checks")
        .compile_with(OptLevel::One, &baml_db::NoCache)
        .expect("the world links");
    let units: Vec<_> = program
        .packages
        .iter()
        .map(|package| {
            package
                .metadata
                .as_ref()
                .expect("every linked package carries its metadata")
                .compilation_unit_hash
        })
        .collect();
    assert!(units.contains(&metadata(&db, lib).compilation_unit_hash));
    assert!(units.contains(&metadata(&db, app).compilation_unit_hash));
    let id = program
        .linked_id()
        .expect("a compiled program has a content identity");

    // Binding an edge to another package is another program, even when no
    // unit changes.
    let mut rebound = program.clone();
    let edge = rebound
        .packages
        .iter_mut()
        .flat_map(|package| &mut package.edges)
        .next()
        .expect("the program has an edge");
    edge.target = (edge.target + 1) % u32::try_from(units.len()).unwrap();
    assert_ne!(rebound.linked_id(), Some(id));
}
