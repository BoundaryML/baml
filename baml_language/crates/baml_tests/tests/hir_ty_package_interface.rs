//! BEP-066 package-interface schema and source-less resolution checkpoints.

use baml_base::{Name, SourceFile, SourceRoot};
use baml_compiler2_hir::{
    loc::{DeclRef, FunctionLoc},
    package::path_head,
};
use baml_compiler2_hir_ty::{
    callable::{
        ExternalCallTarget, ExternalLinkability, callable_signature, callable_takes_self,
        callable_throws_of, callable_user_generic_params, function_signature_ty,
    },
    extern_loc::{
        ExternFunctionLoc, ExternRowAddr, exported_impl_identity, extern_class_method,
        extern_function_named, extern_function_row, extern_impl_block, extern_impl_method,
        extern_interface_method, extern_signature_ty, impl_identity,
    },
    impls::{associated_types, impl_facts, source_impl_locs},
    lower::{lower_ctx_for_file, reject_holes},
    package_interface::{
        BcuMeta, ExportedClassBody, ExportedFunction, ExportedImpl, ExportedImplOrigin,
        ExportedType, ExportedValue, PackageInterface, ReExport, ResolvedValue, export_interface,
        exported_takes_self, import_interface, interface_digest, package_interface,
        reduce_ground_projections,
    },
    render::Viewpoint,
};
use baml_db::{
    ProjectDatabase, SourceRootError, collect_diagnostics, testing::assert_no_diagnostic_errors,
};
use baml_tests::engine::TestDbExt;
use baml_type::{
    DeclName, ParamTy, TypeName, WireName,
    wire::{DepSlot, Dependencies, Locator},
};

const LIBRARY: &str = r#"
interface Parent {
    type Root = string

    function root(self) -> Self.Root throws never {
        "root"
    }
}

interface View<T> requires Parent {
    type Item = T
    /// The view's label.
    label: string

    function get(self) -> Self.Item throws never
    function twice(self) -> Self.Item[] throws never {
        [self.get(), self.get()]
    }
}

class Box<T extends View<int>> {
    @sap.Description(text = "payload")
    @sap.Alias(name = "val")
    value: T

    function get_value(self) -> T throws never {
        self.value
    }
}

class Entry {
    label: string
    value: int

    implements Parent {}
    implements View<int> {
        function get(self) -> Self.Item throws never {
            self.value
        }
    }
}

enum Status {
    Active
    Retired
}

type Score = int

function choose<T extends View<int>>(value: T) -> T throws never {
    value
}
"#;

const WITNESS_CONSUMER: &str = r#"
function inspect(
    value: app.Entry,
    generic: app.Box<app.Entry>,
    view: app.View<int>,
) -> int[] throws never {
    let field: string = value.label
    let class_field: int = generic.get_value().value
    let bound: int = value.get()
    let defaulted: int[] = value.twice()
    let virtual: int[] = view.twice()
    let inherited_default: (app.View<int> as app.Parent<Root = string>).Root = "root"
    let inherited_call = view.root()
    let unbound: int = app.Entry.get(value)
    let chosen: app.Entry = app.choose(value)
    let status: app.Status = app.Status.Active
    let constructed = app.Entry { label: field, value: chosen.value }
    return [bound, class_field, defaulted[0], virtual[0], unbound, constructed.value]
}
"#;

fn library_db() -> ProjectDatabase {
    library_db_and_file().0
}

fn library_db_and_file() -> (ProjectDatabase, baml_base::SourceFile) {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-library"));
    db.dependency("app");
    let file = db.file("<builtin>/app/lib.baml", LIBRARY);
    (db, file)
}

fn library_blob() -> Vec<u8> {
    library_blob_with_format(baml_artifact::FORMAT_VERSION)
}

fn library_blob_with_format(artifact_format: u32) -> Vec<u8> {
    let db = library_db();
    assert_no_diagnostic_errors(&db);
    baml_artifact::encode_with_format_for_test(
        artifact_format,
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&db, db.dependency_named("app")),
    )
    .expect("package interface serializes")
}

fn mounted_assoc_blob() -> Vec<u8> {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-mounted-associated-library"));
    db.dependency("app");
    db.file(
        "<builtin>/app/lib.baml",
        r#"
interface Batch {
    type Item
    type Items
}

interface QualifiedBatch {
    type Item
    type Items
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&db, db.dependency_named("app")),
    )
    .expect("package interface serializes")
}

#[test]
fn mounted_interface_skew_is_rejected_before_installation() {
    let blob = library_blob_with_format(baml_artifact::FORMAT_VERSION + 1);

    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-skew"));
    let error = match db.try_mount("app", blob) {
        Err(baml_db::SourceRootError::InvalidInterface { message }) => message,
        other => panic!("a skewed interface must be refused as invalid, got {other:?}"),
    };
    assert_eq!(
        error,
        format!(
            "package interface: toolchain {} / format {}; this runtime: {} / format {} — recompile the package and runtime with the same BAML toolchain",
            baml_artifact::BUILD_FINGERPRINT,
            baml_artifact::FORMAT_VERSION + 1,
            baml_artifact::BUILD_FINGERPRINT,
            baml_artifact::FORMAT_VERSION,
        )
    );
}

/// The library's wire interface with `forge` applied, encoded. The forge
/// edits the rows spelled by edge name ([`named`]); they go back onto the
/// blob's own dependency table ([`slotted`]).
fn forged_library_blob(forge: impl FnOnce(&mut PackageInterface<TypeName>)) -> Vec<u8> {
    let db = library_db();
    assert_no_diagnostic_errors(&db);
    let wire = export_interface(&db, app_root(&db));
    let mut interface = named(&wire);
    forge(&mut interface);
    encode_wire(&slotted("app", wire.dependencies, interface))
}

fn encode_wire(wire: &BcuMeta) -> Vec<u8> {
    baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, wire)
        .expect("package interface serializes")
}

/// A blob's rows spelled by the edge name of each head's slot (`Local` for
/// the exporting package itself): the legible form the forges below edit.
fn named(wire: &BcuMeta) -> PackageInterface<TypeName> {
    wire.rows
        .try_map_heads::<_, std::convert::Infallible>(&mut |name: &WireName| {
            Ok(match name.slot().dependency_index() {
                None => TypeName::qualified(
                    baml_type::Package::Local,
                    name.namespace().clone(),
                    name.name().clone(),
                ),
                Some(index) => TypeName::new(
                    slot_spelling(&wire.dependencies, DepSlot::of_dependency_index(index)),
                    name.namespace().clone(),
                    name.name().clone(),
                ),
            })
        })
        .unwrap_or_else(|never| match never {})
}

/// The name a dependency-table entry is spelled by in these forges: its
/// direct edge, a language package's fixed name, or a digest-based spelling
/// for transitive dependencies.
fn slot_spelling(table: &Dependencies, slot: DepSlot) -> Name {
    match table.get(slot).expect("a slot of the table") {
        Locator::Prelude(language) => Name::new(language.manifest_name()),
        Locator::Package { digest, .. } => match table.direct_edge(slot) {
            Some(edge) => edge.clone(),
            None => Name::new(baml_bcu::mangle_package_id(None, digest, None)),
        },
    }
}

/// A table of direct dependencies: each edge of the owner's, with the
/// interface digest its package is checked against.
fn direct(edges: &[(&str, [u8; 32])]) -> Dependencies {
    let mut table = Dependencies::default();
    for (edge, digest) in edges {
        table.add_direct(Name::new(*edge), *digest);
    }
    table
}

/// Rows spelled by edge name, back onto a dependency table: `own` (and
/// `Local`) spells the exporting package itself; an edge the table lacks
/// joins it as a prelude entry — the forges name language packages only.
fn slotted(own: &str, mut table: Dependencies, rows: PackageInterface<TypeName>) -> BcuMeta {
    let rows = rows
        .try_map_heads::<_, std::convert::Infallible>(&mut |name: &TypeName| {
            if name.is_local() || name.package().as_str() == own {
                return Ok(WireName::own(name.namespace().clone(), name.name().clone()));
            }
            let slot = table
                .slots()
                .skip(1)
                .find(|slot| &slot_spelling(&table, *slot) == name.package())
                .unwrap_or_else(|| {
                    let language =
                        baml_base::LangPackage::from_manifest_name(name.package().as_str())
                            .unwrap_or_else(|| {
                                panic!(
                                    "the forges name language packages only, not `{}`",
                                    name.package()
                                )
                            });
                    table.add_language(language)
                });
            Ok(WireName::qualified(
                slot,
                name.namespace().clone(),
                name.name().clone(),
            ))
        })
        .unwrap_or_else(|never| match never {});
    BcuMeta {
        claimed: baml_base::ClaimedIdentity::default(),
        compiler_version: baml_compiler2_hir_ty::package_interface::COMPILER_VERSION.to_owned(),
        dependencies: table,
        rows,
        inline_mir: baml_bcu::InlineMirSection::default(),
        quote_files: Vec::new(),
    }
    // Only an interface in deterministic form decodes.
    .in_deterministic_form()
}

/// The message mounting `blob` as `app` is refused with.
fn mount_refusal(blob: Vec<u8>) -> String {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-forged"));
    match db.try_mount("app", blob) {
        Err(SourceRootError::InvalidInterface { message }) => message,
        other => {
            panic!("a row claiming an identity other than its key must be refused, got {other:?}")
        }
    }
}

fn wire_name(package: &str, namespace: &[&str], name: &str) -> TypeName {
    TypeName::new(
        Name::new(package),
        namespace
            .iter()
            .map(|segment| Name::new(*segment))
            .collect(),
        Name::new(name),
    )
}

fn type_row_mut<'a>(
    interface: &'a mut PackageInterface<TypeName>,
    name: &str,
) -> &'a mut ExportedType<TypeName> {
    interface
        .types
        .get_mut(&Vec::new())
        .and_then(|types| types.get_mut(&Name::new(name)))
        .expect("the library exports the row")
}

#[test]
fn a_type_row_claiming_another_identity_is_refused_before_installation() {
    let class = forged_library_blob(|interface| {
        let ExportedType::Class { qtn, .. } = type_row_mut(interface, "Box") else {
            unreachable!("Box is a class")
        };
        *qtn = wire_name("baml", &[], "String");
    });
    assert_eq!(
        mount_refusal(class),
        "the class row exported as `app.Box` claims to be `baml.String`"
    );

    let enum_row = forged_library_blob(|interface| {
        let ExportedType::Enum { qtn, .. } = type_row_mut(interface, "Status") else {
            unreachable!("Status is an enum")
        };
        *qtn = wire_name("app", &[], "Colour");
    });
    assert_eq!(
        mount_refusal(enum_row),
        "the enum row exported as `app.Status` claims to be `app.Colour`"
    );

    let interface_row = forged_library_blob(|interface| {
        let ExportedType::Interface { qtn, .. } = type_row_mut(interface, "View") else {
            unreachable!("View is an interface")
        };
        *qtn = wire_name("baml", &[], "ToString");
    });
    assert_eq!(
        mount_refusal(interface_row),
        "the interface row exported as `app.View` claims to be `baml.ToString`"
    );

    let alias = forged_library_blob(|interface| {
        let ExportedType::TypeAlias { qtn, .. } = type_row_mut(interface, "Score") else {
            unreachable!("Score is an alias")
        };
        *qtn = wire_name("app", &["deep"], "Score");
    });
    assert_eq!(
        mount_refusal(alias),
        "the type alias row exported as `app.Score` claims to be `app.deep.Score`"
    );
}

#[test]
fn a_callable_row_claiming_another_address_is_refused_before_installation() {
    let free = forged_library_blob(|interface| {
        let row = interface
            .functions
            .get_mut(&Vec::new())
            .and_then(|functions| functions.get_mut(&Name::new("choose")))
            .expect("choose is exported");
        row.target = ExternalCallTarget::Free {
            function: wire_name("app", &[], "elsewhere"),
        };
    });
    assert_eq!(
        mount_refusal(free),
        "the function row exported as `app.choose` claims to be `app.elsewhere`"
    );

    let method = forged_library_blob(|interface| {
        let ExportedType::Class { methods, .. } = type_row_mut(interface, "Box") else {
            unreachable!("Box is a class")
        };
        methods[0].target = ExternalCallTarget::Method {
            class: wire_name("app", &[], "Entry"),
            name: Name::new("get_value"),
        };
    });
    assert_eq!(
        mount_refusal(method),
        "the class method row exported as `app.Box.get_value` claims to be `app.Entry.get_value`"
    );

    let slot = forged_library_blob(|interface| {
        let ExportedType::Interface {
            required_methods, ..
        } = type_row_mut(interface, "View")
        else {
            unreachable!("View is an interface")
        };
        required_methods[0].target = ExternalCallTarget::Interface {
            interface: wire_name("baml", &[], "ToString"),
            method: Name::new("get"),
        };
    });
    assert_eq!(
        mount_refusal(slot),
        "the interface method row exported as `app.View.get` claims to be `baml.ToString.get`"
    );

    let duplicate = forged_library_blob(|interface| {
        let ExportedType::Class { methods, .. } = type_row_mut(interface, "Box") else {
            unreachable!("Box is a class")
        };
        let twin = methods[0].clone();
        methods.push(twin);
    });
    assert_eq!(
        mount_refusal(duplicate),
        "the interface exports two class method rows as `app.Box.get_value`"
    );
}

#[test]
fn an_impl_row_claiming_another_slot_or_class_is_refused_before_installation() {
    let provided = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter_mut()
            .find(|row| !row.methods.is_empty())
            .expect("Entry's View impl provides `get`");
        row.methods[0].target = ExternalCallTarget::Interface {
            interface: wire_name("app", &[], "Parent"),
            method: Name::new("get"),
        };
    });
    assert_eq!(
        mount_refusal(provided),
        "the impl method row exported as `app.View.get` claims to be `app.Parent.get`"
    );

    let origin = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter_mut()
            .find(|row| row.interface.name.name().as_str() == "View")
            .expect("Entry implements View in its body");
        assert!(matches!(row.origin, ExportedImplOrigin::InBodyClass { .. }));
        row.origin = ExportedImplOrigin::InBodyClass {
            class_qtn: wire_name("app", &[], "Nope"),
        };
    });
    assert_eq!(
        mount_refusal(origin),
        "an impl of `app.View` claims the body of `app.Nope`, which this package does not export as a class"
    );
}

/// A callable row's bound lists pair with its parameters wherever the row
/// lives — a free function's included: readers zip the two, so an unpaired
/// list would silently drop a generic's bounds.
#[test]
fn a_callable_row_with_unpaired_bounds_is_refused() {
    let free = forged_library_blob(|interface| {
        let row = interface
            .functions
            .get_mut(&Vec::new())
            .and_then(|functions| functions.get_mut(&Name::new("choose")))
            .expect("choose is exported");
        assert_eq!(row.generic_params.len(), 1, "choose<T extends View<int>>");
        row.generic_param_bounds.clear();
    });
    assert_eq!(
        mount_refusal(free),
        "the function row `app.choose` declares 1 generic parameter(s) but 0 bound list(s)"
    );

    let class = forged_library_blob(|interface| {
        let ExportedType::Class {
            generic_param_bounds,
            ..
        } = type_row_mut(interface, "Box")
        else {
            unreachable!("Box is a class")
        };
        generic_param_bounds.clear();
    });
    assert_eq!(
        mount_refusal(class),
        "the class row `app.Box` declares 1 generic parameter(s) but 0 bound list(s)"
    );
}

/// A row's members are named once: readers address a member by its position
/// in the row.
#[test]
fn a_row_repeating_a_member_name_is_refused() {
    let field = forged_library_blob(|interface| {
        let ExportedType::Class {
            body: ExportedClassBody::Fields(fields),
            ..
        } = type_row_mut(interface, "Entry")
        else {
            unreachable!("Entry is a class with fields")
        };
        let repeated = fields[0].clone();
        fields.push(repeated);
    });
    assert_eq!(
        mount_refusal(field),
        "the interface exports two class field rows as `app.Entry.label`"
    );

    let variant = forged_library_blob(|interface| {
        let ExportedType::Enum { variants, .. } = type_row_mut(interface, "Status") else {
            unreachable!("Status is an enum")
        };
        variants.push(Name::new("Active"));
    });
    assert_eq!(
        mount_refusal(variant),
        "the interface exports two enum variant rows as `app.Status.Active`"
    );

    let associated = forged_library_blob(|interface| {
        let ExportedType::Interface {
            associated_types, ..
        } = type_row_mut(interface, "View")
        else {
            unreachable!("View is an interface")
        };
        let repeated = associated_types[0].clone();
        associated_types.push(repeated);
    });
    assert_eq!(
        mount_refusal(associated),
        "the interface exports two associated type rows as `app.View.Item`"
    );
}

/// A row lives under a namespace the interface lists: a source-less resolver
/// walks `namespaces` and would never find one that does not.
#[test]
fn a_row_under_an_unlisted_namespace_is_refused() {
    let hidden = forged_library_blob(|interface| {
        let mut row = interface
            .functions
            .get(&Vec::new())
            .and_then(|functions| functions.get(&Name::new("choose")))
            .expect("choose is exported")
            .clone();
        row.target = ExternalCallTarget::Free {
            function: wire_name("app", &["hidden"], "choose"),
        };
        interface
            .functions
            .entry(vec![Name::new("hidden")])
            .or_default()
            .insert(Name::new("choose"), row);
    });
    assert_eq!(
        mount_refusal(hidden),
        "the function row `app.hidden.choose` is exported under a namespace the interface does not list"
    );
}

/// A value row is what its key says, and shares its name with no function.
#[test]
fn a_value_row_its_key_does_not_name_is_refused() {
    let refusal = |namespace: &[&str], key: &str, name: &str| {
        mount_refusal(forged_library_blob(|interface| {
            interface
                .values
                .entry(namespace.iter().copied().map(Name::new).collect())
                .or_default()
                .insert(
                    Name::new(key),
                    ExportedValue {
                        name: Name::new(name),
                        ty: baml_type::Ty::Int,
                    },
                );
        }))
    };
    assert_eq!(
        refusal(&["hidden"], "X", "X"),
        "the value row `app.hidden.X` is exported under a namespace the interface does not list"
    );
    assert_eq!(
        refusal(&[], "X", "Y"),
        "the value row exported as `app.X` claims to be `app.Y`"
    );
    assert_eq!(
        refusal(&[], "choose", "choose"),
        "the interface exports two value rows as `app.choose`"
    );
}

/// An impl row's header names the interface and its arguments only; its
/// bindings are the row's `associated_types`. The identity is built from the
/// header, so a pinned one is refused before an identity is asked of it.
#[test]
fn an_impl_header_pinning_associated_types_is_refused() {
    let pinned = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter_mut()
            .find(|row| row.interface.name.name().as_str() == "Parent")
            .expect("Entry implements Parent");
        row.interface = baml_type::Interface::new(
            row.interface.name.clone(),
            row.interface.generics.clone(),
            Box::new([(Name::new("Root"), baml_type::Ty::String)]),
        );
    });
    assert_eq!(
        mount_refusal(pinned),
        "an impl of `app.Parent` pins associated types in its header; a header names the interface \
         and its arguments only"
    );
}

/// An impl row's methods are judged against the interface's own row: what it
/// provides the interface declares, and what the interface requires it
/// provides. The source compile rejects both (E0115, E0113).
#[test]
fn an_impl_row_disagreeing_with_its_interface_is_refused() {
    let undeclared = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter_mut()
            .find(|row| !row.methods.is_empty())
            .expect("Entry's View impl provides `get`");
        let mut bogus = row.methods[0].clone();
        bogus.name = Name::new("bogus");
        bogus.target = ExternalCallTarget::Interface {
            interface: wire_name("app", &[], "View"),
            method: Name::new("bogus"),
        };
        row.methods.push(bogus);
    });
    assert_eq!(
        mount_refusal(undeclared),
        "an impl of `app.View` provides `bogus`, which the interface does not declare"
    );

    let missing = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter_mut()
            .find(|row| !row.methods.is_empty())
            .expect("Entry's View impl provides `get`");
        row.methods.clear();
    });
    assert_eq!(
        mount_refusal(missing),
        "an impl of `app.View` does not provide `get`, which the interface requires"
    );

    let not_an_interface = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter_mut()
            .find(|row| row.interface.name.name().as_str() == "Parent")
            .expect("Entry implements Parent, providing nothing");
        row.interface =
            baml_type::Interface::new(wire_name("app", &[], "Entry"), Box::new([]), Box::new([]));
    });
    assert_eq!(
        mount_refusal(not_an_interface),
        "an impl row implements `app.Entry`, which its package does not export as an interface"
    );
}

/// An impl row of a DEPENDENCY's interface is judged against that
/// dependency's declaration wherever this world can see it — here the
/// stdlib's `ToString` — exactly as a row of the package's own interface is.
/// (A package a mount names but this world did not mount has no visible
/// declaration; its rows are accepted, pinned in the runtime corpus.)
#[test]
fn an_impl_row_of_a_visible_dependency_interface_is_judged_against_it() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new(
        "/hir-ty-package-interface-dependency-impl",
    ));
    db.dependency("app");
    db.file(
        "<builtin>/app/lib.baml",
        r#"
class Widget {
    n: int

    implements baml.ToString {
        function to_string(self) -> string throws never {
            "widget"
        }
    }
}
"#,
    );
    assert_no_diagnostic_errors(&db);
    let faithful = export_interface(&db, app_root(&db));

    let mut consumer = ProjectDatabase::new();
    consumer.workspace(std::path::Path::new(
        "/hir-ty-package-interface-dependency-impl-consumer",
    ));
    consumer.mount("app", encode_wire(&faithful));

    let mut forged = named(&faithful);
    let row = forged
        .impls
        .iter_mut()
        .find(|row| row.interface.name.name().as_str() == "ToString")
        .expect("Widget implements baml.ToString");
    let mut bogus = row.methods[0].clone();
    bogus.name = Name::new("bogus");
    bogus.target = ExternalCallTarget::Interface {
        interface: row.interface.name.clone(),
        method: Name::new("bogus"),
    };
    row.methods.push(bogus);
    assert_eq!(
        mount_refusal(encode_wire(&slotted("app", faithful.dependencies, forged))),
        "an impl of `baml.ToString` provides `bogus`, which the interface does not declare"
    );
}

#[test]
fn duplicate_impl_rows_are_refused_before_installation() {
    let duplicated = forged_library_blob(|interface| {
        let row = interface
            .impls
            .iter()
            .find(|row| row.interface.name.name().as_str() == "Parent")
            .expect("Entry implements Parent")
            .clone();
        interface.impls.push(row);
    });
    assert_eq!(
        mount_refusal(duplicated),
        "the interface exports two impl rows for `implement app.Parent for app.Entry`"
    );
}

/// The exporter does not judge coherence: a package whose two impls share one
/// identity is rejected by ITS compile (E0132), and if its interface is
/// exported anyway the mount refuses it — the served impl index never sees a
/// duplicate, so it cannot wedge on one.
#[test]
fn an_incoherent_package_export_is_refused_rather_than_served() {
    const INCOHERENT: &str = r#"
interface Marker {
    function mark(self) -> int throws never
}

class Entry {
    value: int

    implements Marker {
        function mark(self) -> int throws never {
            self.value
        }
    }
}

implement Marker for Entry {
    function mark(self) -> int throws never {
        0
    }
}
"#;
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-incoherent"));
    db.dependency("app");
    db.file("<builtin>/app/lib.baml", INCOHERENT);
    let codes: Vec<String> = collect_diagnostics(&db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| diagnostic.code().to_string())
        .collect();
    assert_eq!(
        codes,
        ["E0132"],
        "the duplicate impl is condemned at its own compile"
    );

    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&db, app_root(&db)),
    )
    .expect("package interface serializes");
    assert_eq!(
        mount_refusal(blob),
        "the interface exports two impl rows for `implement app.Marker for app.Entry`"
    );
}

/// The identity is a spelling key: these two blocks have DISTINCT identities
/// (union member order is part of the spelling) while coherence rejects the
/// pair. The mount boundary compares identities, not coherence — deciding
/// that two distinct identities overlap needs the normalization oracle,
/// which reads the root being imported — so this blob mounts and both rows
/// are served.
///
/// A KNOWN GAP, pinned here so it cannot widen unnoticed and so the engine
/// that closes it has an oracle ready: a served root's rows are trusted to
/// be what its own compile checked (which, as the first assertion shows,
/// rejects this pair), and only one overlap engine over one fact
/// environment can judge them at the boundary.
#[test]
fn overlap_between_distinct_identities_is_not_judged_at_the_mount_boundary() {
    const REORDERED: &str = r#"
interface Marker {
    function mark(self) -> int throws never
}

class Bar<T> {
    value: T
}

implement Marker for Bar<int | string> {
    function mark(self) -> int throws never {
        1
    }
}

implement Marker for Bar<string | int> {
    function mark(self) -> int throws never {
        2
    }
}
"#;
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-reordered"));
    db.dependency("app");
    db.file("<builtin>/app/lib.baml", REORDERED);
    let codes: Vec<String> = collect_diagnostics(&db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| diagnostic.code().to_string())
        .collect();
    assert_eq!(
        codes,
        ["E0132"],
        "coherence condemns the pair at its own compile"
    );

    let app = app_root(&db);
    let identities: Vec<_> = source_impl_locs(&db, app)
        .iter()
        .map(|&block| {
            let facts = impl_facts(&db, block)
                .resolved()
                .expect("both headers resolve");
            impl_identity(facts)
        })
        .collect();
    assert_eq!(identities.len(), 2);
    assert_ne!(
        identities[0], identities[1],
        "the identity distinguishes what coherence unifies"
    );

    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&db, app),
    )
    .expect("package interface serializes");
    let mut consumer = ProjectDatabase::new();
    consumer.workspace(std::path::Path::new(
        "/hir-ty-package-interface-reordered-consumer",
    ));
    let served = consumer.mount("app", blob);
    let marker_rows = package_interface(&consumer, served)
        .impls
        .iter()
        .filter(|row| row.interface.name.name().as_str() == "Marker")
        .count();
    assert_eq!(marker_rows, 2, "both overlapping rows are served");
}

#[test]
fn an_interface_row_framing_self_elsewhere_is_refused_before_installation() {
    let renamed = forged_library_blob(|interface| {
        let ExportedType::Interface { self_param, .. } = type_row_mut(interface, "Parent") else {
            panic!("Parent is an interface row");
        };
        *self_param = ParamTy::new(0, Name::new("Me"));
    });
    assert_eq!(
        mount_refusal(renamed),
        "the interface row exported as `app.Parent` frames `Self` as ``Me` at slot 0`; `Self` is \
         frame slot 0 in every lane"
    );
}

/// A faithful export always re-imports: the validator that refuses forged
/// rows never refuses a compiler-built blob, for the fixture, the mounted
/// copy of it, and every stdlib package.
#[test]
fn every_compiler_built_interface_reimports_as_a_faithful_export() {
    let db = mounted_consumer();
    let mut checked = 0;
    for root in db.source_roots() {
        let wire = export_interface(&db, root);
        import_interface(&db, root, &wire).unwrap_or_else(|error| panic!("{error}"));
        checked += 1;
    }
    assert!(checked > 2, "the stdlib packages round-trip too: {checked}");
}

#[test]
fn enriched_interface_is_symbolic_loc_free_and_borsh_stable() {
    let db = library_db();
    assert_no_diagnostic_errors(&db);
    let interface = export_interface(&db, db.dependency_named("app"));
    let bytes = borsh::to_vec(&interface).expect("serialize");
    let decoded = borsh::from_slice(&bytes).expect("deserialize");
    assert_eq!(interface, decoded);

    let ExportedType::Interface {
        generic_params,
        requires,
        associated_types,
        fields,
        required_methods,
        default_methods,
        ..
    } = interface
        .rows
        .lookup_type(&[], &Name::new("View"))
        .expect("View export")
    else {
        panic!("View must export as an interface");
    };
    assert_eq!(generic_params.len(), 1);
    assert!(
        requires
            .iter()
            .any(|required| required.name.name().as_str() == "Parent")
    );
    assert_eq!(associated_types[0].name.as_str(), "Item");
    assert!(
        associated_types
            .iter()
            .all(|associated| associated.name.as_str() != "Root"),
        "{associated_types:#?}"
    );
    assert!(associated_types[0].default.is_some());
    // An interface field is a signature: only its docstring travels.
    assert_eq!(fields[0].2.docstring.as_deref(), Some("The view's label."));
    assert_eq!(fields[0].2.alias, None);
    assert_eq!(fields[0].2.description, None);
    assert_eq!(required_methods.len(), 1);
    assert_eq!(default_methods.len(), 1);
    assert!(matches!(
        required_methods[0].target,
        ExternalCallTarget::Interface { .. }
    ));

    // A class field's lowered attributes export as they were written.
    let ExportedType::Class {
        body: ExportedClassBody::Fields(box_fields),
        ..
    } = interface
        .rows
        .lookup_type(&[], &Name::new("Box"))
        .expect("Box export")
    else {
        panic!("Box must export as a class");
    };
    assert_eq!(box_fields.len(), 1);
    assert_eq!(box_fields[0].0.as_str(), "value");
    assert_eq!(box_fields[0].2.description.as_deref(), Some("payload"));
    assert_eq!(box_fields[0].2.alias.as_deref(), Some("val"));

    let choose = interface
        .rows
        .lookup_function(&[], &Name::new("choose"))
        .expect("choose export");
    assert_eq!(choose.generic_params.len(), 1);
    assert_eq!(choose.generic_param_bounds[0].len(), 1);
    assert_eq!(choose.linkability, ExternalLinkability::Linkable);
    assert!(matches!(choose.target, ExternalCallTarget::Free { .. }));
    assert_eq!(interface.rows.impls.len(), 2);
    assert!(interface.rows.impls.iter().any(|implementation| {
        implementation.interface.name.name().as_str() == "View"
            && implementation
                .methods
                .iter()
                .any(|method| method.name.as_str() == "get")
    }));
}

#[test]
fn mounted_lookup_returns_owned_exported_results_without_source_locs() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-consumer"));
    db.mount("app", library_blob());
    let file = db.file("main.baml", "function main() -> int throws never { 0 }");

    let baml_type::Ty::Interface(qtn, args, pins) = named_type(&db, file, "app.View") else {
        panic!("mounted interface type resolves");
    };
    assert_eq!(qtn.root(), db.dependency_named("app"));
    let root = baml_type::Interface::new(
        qtn,
        if args.is_empty() {
            Box::new([baml_type::Ty::Int])
        } else {
            args.clone()
        },
        pins.clone(),
    );
    let inherited =
        baml_compiler2_hir_ty::impls::direct_requires_closure_plain(&db, &root, &root.to_ty());
    assert!(
        inherited
            .iter()
            .any(|required| required.name.name().as_str() == "Parent"),
        "root={root:#?}; inherited={inherited:#?}"
    );
    let param = baml_type::ParamTy::new(0, Name::new("T"));
    let bounds = [(
        param.clone(),
        vec![baml_type::Interface {
            name: root.name.clone(),
            generics: root.generics.clone(),
            associated_types: Box::new([]),
        }],
    )]
    .into_iter()
    .collect();
    let viewer = db.workspace_root().expect("workspace root");
    let projection = baml_compiler2_hir_ty::interfaces::lower_projection(
        viewer,
        &baml_compiler2_hir_ty::facts::Facts::with_bounds(&db, viewer, bounds),
        baml_type::Ty::TypeVar(param),
        None,
        Name::new("Root"),
        baml_compiler2_hir_ty::lower::ConcreteProjections::Resolve,
    );
    assert!(
        projection.diagnostics.is_empty(),
        "{:?}",
        projection
            .diagnostics
            .iter()
            .map(|diagnostic| {
                diagnostic.render(&baml_compiler2_hir_ty::render::Viewpoint::canonical(&db))
            })
            .collect::<Vec<_>>()
    );

    let path = [Name::new("app"), Name::new("choose")];
    let ResolvedValue::External(function) = lower_ctx_for_file(&db, file)
        .resolve_value(
            path_head(&db, db.workspace_root().unwrap(), &[], &path),
            &path,
        )
        .expect("mounted function resolves")
    else {
        panic!("mounted result must not contain a FunctionLoc");
    };
    assert!(matches!(
        function.slot(&db),
        ExternalCallTarget::Free { .. }
    ));
    assert_eq!(
        callable_user_generic_params(&db, DeclRef::External(function)).len(),
        1
    );
}

fn assert_mounted_blanket_impl_resolves_self_associated_binding_symbolically() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new(
        "/hir-ty-mounted-blanket-associated-consumer",
    ));
    db.mount("app", mounted_assoc_blob());
    let file = db.file(
        "main.baml",
        r#"
implement<T> app.Batch for T {
    type Item = int
    type Items = Self.Item[]
}

class ConcreteBatch {
    implements app.QualifiedBatch {
        type Item = int
        type Items = (Self as app.QualifiedBatch).Item[]
    }
}
"#,
    );

    let diagnostic_codes = collect_diagnostics(&db)
        .into_iter()
        .filter(|diagnostic| {
            diagnostic
                .primary_span()
                .is_some_and(|span| span.file_id == file.file_id(&db))
        })
        .map(|diagnostic| diagnostic.code())
        .collect::<Vec<_>>();
    assert_eq!(
        diagnostic_codes,
        ["E0139"],
        "the bare foreign blanket is deliberately rejected by the orphan rule"
    );
    let impl_locs = baml_compiler2_hir::item_data::file_impls(&db, file);
    let blanket = *impl_locs.first().expect("blanket impl");
    assert!(
        impl_facts(&db, blanket).resolved().is_some(),
        "blanket mounted impl facts resolve"
    );
    let item = associated_types(&db, DeclRef::Source(blanket))
        .iter()
        .find(|(name, _)| name.as_str() == "Item")
        .map(|(_, ty)| ty.to_plain())
        .expect("Item witness");
    let items = associated_types(&db, DeclRef::Source(blanket))
        .iter()
        .find(|(name, _)| name.as_str() == "Items")
        .map(|(_, ty)| ty.to_plain())
        .expect("Items witness");

    assert!(matches!(item, baml_type::Ty::Int), "{item:#?}");
    assert!(
        matches!(&items, baml_type::Ty::List(inner)
            if matches!(inner.as_ref(), baml_type::Ty::Int)),
        "a blanket receiver must keep Self's progressively pinned witness: {items:#?}"
    );

    let qualified = *impl_locs.get(1).expect("qualified concrete impl");
    assert!(
        impl_facts(&db, qualified).resolved().is_some(),
        "qualified mounted impl facts resolve without a query cycle"
    );
    let qualified_items = associated_types(&db, DeclRef::Source(qualified))
        .iter()
        .find(|(name, _)| name.as_str() == "Items")
        .map(|(_, ty)| ty.to_plain())
        .expect("qualified Items witness");
    assert!(
        matches!(&qualified_items, baml_type::Ty::List(inner)
            if matches!(inner.as_ref(), baml_type::Ty::Int)),
        "a qualified mounted Self projection must resolve from the symbolic bound: \
         {qualified_items:#?}"
    );
}

fn error_messages(source: &str) -> Vec<String> {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-errors"));
    db.mount("app", library_blob());
    db.file("app/local.baml", "class Type<T> { value: T }");
    db.file("main.baml", source);
    rendered_errors(&db)
}

fn rendered_errors(db: &ProjectDatabase) -> Vec<String> {
    collect_diagnostics(db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| {
            format!(
                "[{}] {} @ {:?}",
                diagnostic.code(),
                diagnostic.message,
                diagnostic
                    .annotations
                    .first()
                    .map(|annotation| annotation.span.range)
            )
        })
        .collect()
}

#[test]
fn reflect_resolves_as_an_ordinary_builtin_package() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new(
        "/hir-ty-reflect-shorthand-package-access",
    ));
    // `assert` is a stdlib package whose manifest declares `reflect`: a file
    // joining its `Stdlib` root reaches `reflect` through that edge.
    let assert_file = db.file(
        "<builtin>/assert/reflect_probe.baml",
        "type DeclaredReflect = reflect.Signature\n",
    );
    // `log` declares no such edge, but stdlib packages reach their sibling
    // language packages through the implicit language-package edges.
    let log_file = db.file(
        "<builtin>/log/reflect_probe.baml",
        "type UndeclaredReflect = reflect.Signature\n",
    );
    let user_file = db.file(
        "allowed_reflect.baml",
        "type AllowedReflect = reflect.Signature\n",
    );

    let assert_alias = *baml_compiler2_hir::item_data::file_type_aliases(&db, assert_file)
        .first()
        .expect("assert alias");
    let assert_errors =
        baml_compiler2_hir_ty::lower::type_alias_lowering_diagnostics(&db, assert_alias);
    assert!(assert_errors.is_empty(), "{assert_errors:?}");

    let log_alias = *baml_compiler2_hir::item_data::file_type_aliases(&db, log_file)
        .first()
        .expect("log alias");
    let log_errors = baml_compiler2_hir_ty::lower::type_alias_lowering_diagnostics(&db, log_alias);
    assert!(log_errors.is_empty(), "{log_errors:?}");

    let user_alias = *baml_compiler2_hir::item_data::file_type_aliases(&db, user_file)
        .first()
        .expect("user alias");
    let user_errors =
        baml_compiler2_hir_ty::lower::type_alias_lowering_diagnostics(&db, user_alias);
    assert!(user_errors.is_empty(), "{user_errors:?}");
    assert_eq!(
        baml_compiler2_hir_ty::lower::type_alias_value(&db, user_alias)
            .render_with(&baml_compiler2_hir_ty::render::Viewpoint::canonical(&db)),
        "reflect.Signature"
    );
}

#[test]
fn reflect_package_resolution_uses_ordinary_builtin_items() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new(
        "/hir-ty-reflect-package-export-surface",
    ));
    // Joins the stdlib `reflect` root: reflect is its own root package.
    db.file(
        "<builtin>/reflect/raw_only.baml",
        "interface RawOnly {}\nconst raw_only = openai.ResponsesClient.new(model = \"gpt-4\");\n",
    );
    db.file(
        "main.baml",
        r#"
type ExportedShorthandType = reflect.RawOnly

function exported_shorthand_value() -> reflect.Type throws never {
    reflect.Literal.new(1).as_type()
}

function raw_only_value_is_available() -> string throws never {
    reflect.raw_only
}
"#,
    );

    let reflect_items =
        baml_compiler2_hir::package::package_items(&db, db.dependency_named("reflect"));
    assert!(
        reflect_items
            .lookup_type(&[], &Name::new("RawOnly"))
            .is_some()
    );
    assert!(
        reflect_items
            .lookup_value(&[], &Name::new("raw_only"))
            .is_some()
    );
    let exported_reflect = package_interface(&db, db.dependency_named("reflect"));
    assert!(
        exported_reflect
            .lookup_type(&[], &Name::new("RawOnly"))
            .is_some()
    );
    assert!(
        exported_reflect
            .lookup_function(&[], &Name::new("raw_only"))
            .is_none()
    );

    let errors: Vec<_> = collect_diagnostics(&db)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| diagnostic.message)
        .collect();
    let package_errors: Vec<_> = errors
        .iter()
        .filter(|message| message.contains("reflect.raw_only"))
        .collect();
    assert!(
        package_errors.is_empty(),
        "an in-tree builtin package resolves through its ordinary package items: {errors:#?}"
    );
}

#[test]
fn mounted_witnesses_members_defaults_and_symbolic_calls_type_check_source_less() {
    let errors = error_messages(WITNESS_CONSUMER);
    assert!(errors.is_empty(), "{errors:#?}");

    let mut mounted = ProjectDatabase::new();
    mounted.workspace(std::path::Path::new(
        "/hir-ty-package-interface-parity-mounted",
    ));
    mounted.mount("app", library_blob());
    mounted.file("main.baml", WITNESS_CONSUMER);
    let mut local = library_db();
    local.file("main.baml", WITNESS_CONSUMER);
    assert_no_diagnostic_errors(&mounted);
    assert_no_diagnostic_errors(&local);

    let inspect = |db: &ProjectDatabase| {
        let items = baml_compiler2_hir::package::package_items(db, (db).workspace_root().unwrap());
        let Some(baml_compiler2_hir::contributions::Definition::Function(function)) =
            items.lookup_value(&[], &Name::new("inspect"))
        else {
            panic!("inspect function resolves")
        };
        let inference = baml_compiler2_hir_ty::infer::infer_body(
            db,
            baml_compiler2_hir::body::BodyOwnerId::Function(function),
        );
        let body = baml_compiler2_hir::body::function_body(db, function);
        let baml_compiler2_hir::body::FunctionBody::Expr(body) = body.as_ref() else {
            panic!("inspect has an expression body")
        };
        let root = body.root_expr.expect("inspect root expression");
        let root_ty = inference.type_of_expr[&root].clone();
        let targets = inference
            .member_resolutions
            .values()
            .filter_map(|resolution| match resolution.callable(db)? {
                DeclRef::External(function) => Some(function.slot(db)),
                DeclRef::Source(_) => None,
            })
            .collect::<Vec<_>>();
        (root_ty, targets)
    };
    let (local_root, local_targets) = inspect(&local);
    let (mounted_root, mounted_targets) = inspect(&mounted);
    assert_eq!(local_root, mounted_root);
    assert!(local_targets.is_empty());
    assert!(mounted_targets.iter().any(|target| matches!(
        target,
        ExternalCallTarget::Free { function } if function.name().as_str() == "choose"
    )));
    assert!(mounted_targets.iter().any(|target| matches!(
        target,
        ExternalCallTarget::Method { class, name }
            if class.name().as_str() == "Box" && name.as_str() == "get_value"
    )));
    assert!(mounted_targets.iter().any(|target| matches!(
        target,
        ExternalCallTarget::Interface { interface, method }
            if interface.name().as_str() == "View" && method.as_str() == "twice"
    )));
    assert_mounted_blanket_impl_resolves_self_associated_binding_symbolically();
}

/// A goal that still carries an inference variable sees the implementations
/// of a mounted package, as it sees those of a source one.
#[test]
fn a_mounted_impl_applies_to_a_type_not_yet_inferred() {
    let library = r#"
interface First {
    type Item
    function first(self) -> Self.Item? throws never
}
class Cell<T> {
    values: T[]
    implements First {
        type Item = T
        function first(self) -> T? throws never { self.values.at(0) }
    }
}
function read<T extends First>(source: T) -> (T as First).Item? throws never {
    source.first()
}
"#;
    let consumer = r#"
function probed() -> int? throws never {
    let values = [];
    let found = app.Cell { values: values }.first();
    values.push(1);
    found
}
function selected() -> int? throws never {
    let values = [];
    let found = app.read(app.Cell { values: values });
    values.push(1);
    found
}
"#;
    let mut source = dependency_db(library);
    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&source, app_root(&source)),
    )
    .expect("package interface serializes");
    source.file("main.baml", consumer);
    assert_no_diagnostic_errors(&source);

    let mut mounted = ProjectDatabase::new();
    mounted.workspace(std::path::Path::new("/hir-ty-package-interface-open-goal"));
    mounted.mount("app", blob);
    mounted.file("main.baml", consumer);
    assert_no_diagnostic_errors(&mounted);
}

/// An `implements` block is held to the same rules whether its interface comes
/// from a mounted package or from a source one.
#[test]
fn an_impl_of_a_mounted_interface_is_checked_like_one_of_a_source_interface() {
    let library = r#"
interface Base { function base(self) -> int throws never }
interface Shape requires Base {
    type Unit
    type Label extends Base
    name: string
    function area(self) -> Self.Unit throws never
    function scale(self, by: int) -> int throws never
    function each(self, visit: (int) -> void) -> void throws never { }
}
interface Marker { function mark(self) -> int throws never }
"#;
    let consumer = r#"
class Good {
    name: string
    implements app.Base { function base(self) -> int throws never { 1 } }
    implements app.Shape {
        type Unit = int
        type Label = Good
        function area(self) -> int throws never { 1 }
        function scale(self, by: int) -> int throws never { by }
        function each(self, visit: (int) -> void) -> void { }
    }
}
class Incomplete {
    implements app.Shape { }
}
class Wrong {
    name: int
    implements app.Shape {
        type Unit = int
        type Unit = string
        type Other = int
        type Label = int
        function area(self) -> string throws never { "" }
        function area(self) -> int throws never { 1 }
        function scale<T>(self, by: int) -> int throws never { by }
        function unknown(self) -> int { 1 }
    }
}
class Linked {
    title: string
    implements app.Shape {
        type Unit = int
        type Label = Good
        name as missing
        name as title
        extra as title
        function area(self) -> int throws never { 1 }
        function scale(self, by: int) -> int throws never { by }
    }
}
implement app.Marker for int { function mark(self) -> int throws never { 1 } }
default implements<T> app.Marker for T { function mark(self) -> int throws never { 1 } }
"#;
    let mut source = dependency_db(library);
    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&source, app_root(&source)),
    )
    .expect("package interface serializes");
    source.file("main.baml", consumer);
    let mut mounted = ProjectDatabase::new();
    mounted.workspace(std::path::Path::new("/hir-ty-package-interface-impl-rules"));
    mounted.mount("app", blob);
    mounted.file("main.baml", consumer);

    let expected = rendered_errors(&source);
    for code in [
        "E0113", "E0115", "E0116", "E0120", "E0124", "E0125", "E0128", "E0129", "E0130", "E0139",
    ] {
        assert!(
            expected
                .iter()
                .any(|error| error.starts_with(&format!("[{code}]"))),
            "{code} is not covered: {expected:#?}"
        );
    }
    assert_eq!(rendered_errors(&mounted), expected);
}

/// An enum takes no type arguments and no associated-type pins, whether it is
/// declared in this package or comes from a mounted one: both report the same
/// errors.
#[test]
fn enum_type_arguments_report_the_same_from_source_and_from_a_mount() {
    let errors = |enum_path: &str| {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("/hir-ty-enum-type-arguments"));
        db.mount("app", library_blob());
        db.file(
            "main.baml",
            &format!(
                "enum Status {{ Active Retired }}
function plain(s: {enum_path}) -> int throws never {{ 0 }}
function args(s: {enum_path}<int>) -> int throws never {{ 0 }}
function pin(s: {enum_path}<Item = int>) -> int throws never {{ 0 }}
"
            ),
        );
        collect_diagnostics(&db)
            .iter()
            .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
            .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
            .collect::<Vec<_>>()
    };

    let expected = vec![
        "[E0001] type `Status` expects 0 type argument(s), got 1".to_string(),
        "[E0002] unresolved type: Item".to_string(),
    ];
    assert_eq!(errors("app.Status"), expected);
    assert_eq!(errors("Status"), expected);
}

/// A class declares no associated types, so a pin on one is an error, whether
/// the class is declared in this package or comes from a mounted one. Its type
/// arguments are still checked on their own.
#[test]
fn class_pins_report_the_same_from_source_and_from_a_mount() {
    let errors = |class_path: &str| {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("/hir-ty-class-pins"));
        db.mount("app", library_blob());
        db.file(
            "main.baml",
            &format!(
                "class Box<T> {{ value: T }}
function plain(s: {class_path}<app.Entry>) -> int throws never {{ 0 }}
function pin(s: {class_path}<app.Entry, Item = int>) -> int throws never {{ 0 }}
function pins(s: {class_path}<app.Entry, First = int, Second = int>) -> int throws never {{ 0 }}
"
            ),
        );
        collect_diagnostics(&db)
            .iter()
            .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
            .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
            .collect::<Vec<_>>()
    };

    let expected = vec![
        "[E0002] unresolved type: Item".to_string(),
        "[E0002] unresolved type: First".to_string(),
        "[E0002] unresolved type: Second".to_string(),
    ];
    assert_eq!(errors("app.Box"), expected);
    assert_eq!(errors("Box"), expected);
}

/// The type an impl gives an associated type is checked like any other type,
/// whether the interface is declared in this package or comes from a mounted
/// one. Each impl below makes one mistake and gets one error.
#[test]
fn associated_type_values_report_the_same_from_source_and_from_a_mount() {
    let errors = |interface: &str| {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("/hir-ty-associated-type-values"));
        db.mount("app", library_blob());
        db.file(
            "main.baml",
            &format!(
                r#"
interface Parent {{
    type Root = string
    function root(self) -> Self.Root throws never
}}

enum Status {{ Active Retired }}
class Plain {{ x: int }}
class Box<T> {{ value: T }}

class Valid {{
    implements {interface} {{
        type Root = Box<Status>
        function root(self) -> Self.Root throws never {{ Box<Status> {{ value: Status.Active }} }}
    }}
}}

class Generic<T> {{
    value: T
    implements {interface} {{
        type Root = T[]
        function root(self) -> Self.Root throws never {{ [self.value] }}
    }}
}}

class EnumArguments {{
    implements {interface} {{
        type Root = Status<int>
        function root(self) -> Self.Root throws never {{ Status.Active }}
    }}
}}

class ClassPin {{
    implements {interface} {{
        type Root = Plain<Item = int>
        function root(self) -> Self.Root throws never {{ Plain {{ x: 1 }} }}
    }}
}}

class Undeclared {{
    implements {interface} {{
        type Root = Missing
        function root(self) -> Self.Root throws never {{ 0 }}
    }}
}}

class Nested {{
    implements {interface} {{
        type Root = Box<int, string>[]
        function root(self) -> Self.Root throws never {{ [] }}
    }}
}}

class OutOfBody {{}}
implements {interface} for OutOfBody {{
    type Root = AlsoMissing
    function root(self) -> Self.Root throws never {{ 0 }}
}}
"#
            ),
        );
        collect_diagnostics(&db)
            .iter()
            .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
            .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
            .collect::<Vec<_>>()
    };

    let expected = vec![
        "[E0001] type `Status` expects 0 type argument(s), got 1".to_string(),
        "[E0002] unresolved type: Item".to_string(),
        "[E0002] unresolved type: Missing".to_string(),
        "[E0001] type `Box` expects 1 type argument(s), got 2".to_string(),
        "[E0002] unresolved type: AlsoMissing".to_string(),
    ];
    assert_eq!(errors("Parent"), expected);
    assert_eq!(errors("app.Parent"), expected);
}

/// Judging a pin's bound asks which impls the pinned type has. When that is
/// the impl whose associated type is being checked, the answer must not need
/// itself.
#[test]
fn an_associated_type_value_may_pin_the_implementing_class() {
    let errors = |interface: &str| {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("/hir-ty-associated-type-self-pin"));
        db.mount("app", library_blob());
        db.file(
            "main.baml",
            &format!(
                r#"
interface Parent {{
    type Root = string
    function root(self) -> Self.Root throws never
}}

interface Needs {{ type X extends {interface} }}
class NoParent {{}}

class PinsItself {{
    implements {interface} {{
        type Root = Needs<X = PinsItself>?
        function root(self) -> Self.Root throws never {{ null }}
    }}
}}

class PinsAnother {{
    implements {interface} {{
        type Root = Needs<X = PinsItself>?
        function root(self) -> Self.Root throws never {{ null }}
    }}
}}

class PinsWrongly {{
    implements {interface} {{
        type Root = Needs<X = NoParent>?
        function root(self) -> Self.Root throws never {{ null }}
    }}
}}
"#
            ),
        );
        collect_diagnostics(&db)
            .iter()
            .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
            .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
            .collect::<Vec<_>>()
    };

    let local = errors("Parent");
    assert_eq!(local.len(), 1, "{local:?}");
    let mounted: Vec<String> = errors("app.Parent")
        .iter()
        .map(|error| error.replace("app.Parent", "Parent"))
        .collect();
    assert_eq!(mounted, local);
}

#[test]
fn mounted_reserved_builtin_reports_normal_and_optional_calls() {
    let mut library = ProjectDatabase::new();
    library.workspace(std::path::Path::new("/hir-ty-package-interface-native"));
    library.dependency("native");
    library.file(
        "<builtin>/native/native.baml",
        r#"
rust function value() -> int throws never
"#,
    );
    assert_no_diagnostic_errors(&library);
    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&library, library.dependency_named("native")),
    )
    .expect("native package interface serializes");

    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new(
        "/hir-ty-package-interface-native-consumer",
    ));
    db.mount("native", blob);
    db.file(
        "main.baml",
        r#"
function direct() -> int throws never {
    native.value()
}

function optional() -> int? throws never {
    native.value?.()
}
"#,
    );
    let errors: Vec<String> = collect_diagnostics(&db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
        .collect();
    assert_eq!(
        errors
            .iter()
            .filter(|message| message.contains("E0158") && message.contains("native.value"))
            .count(),
        2,
        "{errors:#?}"
    );
}

/// A served dependency answers from its interface alone, and that interface
/// cannot tell a declaration it does not carry from a misspelling: a value
/// path into it that names nothing reports exactly as the source lane
/// reports it — the unresolved-name code, never a lane-dependent one — and a
/// missing member on an exported type keeps the ordinary
/// first-invalid-segment report.
#[test]
fn served_interface_value_path_that_names_nothing_reports_as_the_source_lane_does() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new(
        "/hir-ty-package-interface-served-exports",
    ));
    db.mount("app", library_blob());
    db.file(
        "main.baml",
        r#"
function calls_nothing() -> int throws never {
    app.not_exported(1)
}

function reads_nothing() -> int throws never {
    let value = app.nested.not_exported;
    0
}

function missing_member_on_exported_type() -> int throws never {
    app.Entry.not_a_static()
}
"#,
    );
    let errors: Vec<String> = collect_diagnostics(&db)
        .iter()
        .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
        .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
        .collect();
    let unresolved = |path: &str| {
        errors
            .iter()
            .filter(|message| message.starts_with(&format!("[E0003] unresolved name: `{path}`")))
            .count()
    };
    assert_eq!(unresolved("app.not_exported"), 1, "{errors:#?}");
    assert_eq!(unresolved("app.nested.not_exported"), 1, "{errors:#?}");
    assert!(
        errors.iter().all(|message| !message.starts_with("[E0178]")),
        "the served lane never invents a code of its own: {errors:#?}"
    );
    assert!(
        errors.iter().any(|message| {
            message.contains("not_a_static") && !message.contains("app.Entry.not_a_static")
        }),
        "the missing member keeps its first-invalid-segment report: {errors:#?}"
    );
}

// ── The External lane's substrate: locs minted from rows ─────────────────────

const GENERIC_IMPL_LIBRARY: &str = r#"
interface Marker<T> {
    function mark(self) -> T throws never
}

class Pair<A, B> {
    first: A
    second: B
}

implement<L, R extends Marker<int>> Marker<int> for Pair<L, R> {
    function mark(self) -> int throws never {
        self.second.mark()
    }
}
"#;

fn mounted_consumer() -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-extern"));
    db.mount("app", library_blob());
    db.file("main.baml", "function main() -> int throws never { 0 }");
    db
}

/// The type the dotted `path` names when it is written in `file`, at the root
/// of its package.
fn named_type(db: &ProjectDatabase, file: SourceFile, path: &str) -> baml_type::Ty {
    let path: Vec<Name> = path.split('.').map(Name::new).collect();
    let head = path_head(db, db.workspace_root().unwrap(), &[], &path);
    reject_holes(&lower_ctx_for_file(db, file).lower_type_path(head, &path))
}

fn dependency_db(source: &str) -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-package-interface-extern-dep"));
    db.dependency("app");
    db.file("<builtin>/app/lib.baml", source);
    assert_no_diagnostic_errors(&db);
    db
}

fn app_root(db: &ProjectDatabase) -> SourceRoot {
    db.dependency_named("app")
}

/// Every function row `root` exports, each with the loc minted from the key
/// it was found under.
fn minted_rows<'db>(
    db: &'db ProjectDatabase,
    root: SourceRoot,
) -> Vec<(ExternFunctionLoc<'db>, &'db ExportedFunction)> {
    let interface = package_interface(db, root);
    let mut rows = Vec::new();
    for (namespace, functions) in &interface.functions {
        for (name, row) in functions {
            let loc = extern_function_named(db, root, namespace, name)
                .expect("a declared free function mints");
            rows.push((loc, row));
        }
    }
    for (namespace, types) in &interface.types {
        for (name, ty) in types {
            let head = DeclName::in_root(root, namespace.clone(), name.clone());
            match ty {
                ExportedType::Class { methods, .. } => {
                    for row in methods {
                        let loc = extern_class_method(db, &head, &row.name)
                            .expect("a declared class method mints");
                        rows.push((loc, row));
                    }
                }
                ExportedType::Interface {
                    required_methods,
                    default_methods,
                    ..
                } => {
                    for row in required_methods.iter().chain(default_methods) {
                        let loc = extern_interface_method(db, &head, &row.name)
                            .expect("a declared interface method mints");
                        rows.push((loc, row));
                    }
                }
                ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
            }
        }
    }
    for exported in &interface.impls {
        let block = extern_impl_block(db, root, exported_impl_identity(exported))
            .expect("an exported impl row mints");
        for row in &exported.methods {
            let loc =
                extern_impl_method(db, block, &row.name).expect("a provided impl method mints");
            rows.push((loc, row));
        }
    }
    rows
}

/// Every function the library file declares, paired with the extern loc its
/// export mints — `None` for a function the interface does not carry.
fn source_and_extern_locs<'db>(
    db: &'db ProjectDatabase,
    file: baml_base::SourceFile,
    app: SourceRoot,
) -> Vec<(FunctionLoc<'db>, Option<ExternFunctionLoc<'db>>)> {
    use baml_compiler2_hir::item_data::{MethodOwner, file_functions, function_data, method_owner};
    file_functions(db, file)
        .iter()
        .map(|&function| {
            let name = function_data(db, function).name.clone();
            let loc = match method_owner(db, function) {
                None => extern_function_named(db, app, &[], &name),
                Some(MethodOwner::Class(class)) => extern_class_method(
                    db,
                    &baml_compiler2_hir_ty::lower::class_qualified_name(db, class),
                    &name,
                ),
                Some(MethodOwner::Interface(interface)) => extern_interface_method(
                    db,
                    &baml_compiler2_hir_ty::lower::interface_qualified_name(db, interface),
                    &name,
                ),
                Some(MethodOwner::Impl(block)) => {
                    let facts = impl_facts(db, block)
                        .resolved()
                        .expect("the fixture's impl headers resolve");
                    extern_impl_block(db, app, impl_identity(facts))
                        .and_then(|block| extern_impl_method(db, block, &name))
                }
            };
            (function, loc)
        })
        .collect()
}

#[test]
fn extern_locs_are_interned_per_row_and_never_reach_across_families() {
    let db = mounted_consumer();
    let app = app_root(&db);
    let choose =
        extern_function_named(&db, app, &[], &Name::new("choose")).expect("choose is exported");
    assert_eq!(
        choose,
        extern_function_named(&db, app, &[], &Name::new("choose")).unwrap()
    );
    let r#box = DeclName::in_root(app, Vec::new(), Name::new("Box"));
    let get_value = extern_class_method(&db, &r#box, &Name::new("get_value"))
        .expect("Box.get_value is exported");
    assert_ne!(choose, get_value);
    // A type is not a function row, and a class row holds no interface method.
    assert!(extern_function_named(&db, app, &[], &Name::new("Box")).is_none());
    assert!(extern_class_method(&db, &r#box, &Name::new("twice")).is_none());
    let view = DeclName::in_root(app, Vec::new(), Name::new("View"));
    assert!(extern_interface_method(&db, &view, &Name::new("get")).is_some());
    assert!(extern_interface_method(&db, &view, &Name::new("twice")).is_some());
    // `root` is Parent's row: a `requires` closure does not make it View's.
    assert!(extern_interface_method(&db, &view, &Name::new("root")).is_none());
    let parent = DeclName::in_root(app, Vec::new(), Name::new("Parent"));
    assert!(extern_interface_method(&db, &parent, &Name::new("root")).is_some());
}

#[test]
fn extern_function_row_is_total_over_every_minted_row() {
    let db = mounted_consumer();
    let app = app_root(&db);
    let mut total = 0;
    for root in db.source_roots() {
        for (loc, row) in minted_rows(&db, root) {
            assert!(std::ptr::eq(extern_function_row(&db, loc), row));
            assert!(std::ptr::eq(
                callable_signature(&db, DeclRef::External(loc)),
                extern_signature_ty(&db, loc)
            ));
            total += 1;
        }
    }
    // choose, Box.get_value, Parent.root, View.get, View.twice, and the `get`
    // Entry's View impl provides.
    assert_eq!(minted_rows(&db, app).len(), 6);
    assert!(
        total > 6,
        "the stdlib packages contribute rows too: {total}"
    );
}

#[test]
fn a_declared_mint_address_equals_the_row_target() {
    let db = mounted_consumer();
    let mut rows = 0usize;
    for root in db.source_roots() {
        for (loc, row) in minted_rows(&db, root) {
            rows += 1;
            match loc.addr(&db) {
                ExternRowAddr::Declared(target) => assert_eq!(&row.target, target, "{}", row.name),
                ExternRowAddr::ImplProvided { method, .. }
                | ExternRowAddr::DefaultImplProvided { method, .. } => {
                    assert_eq!(*method, row.name);
                    assert!(
                        matches!(row.target, ExternalCallTarget::Interface { .. }),
                        "an impl-provided row's target is its interface's dispatch slot: {}",
                        row.name
                    );
                }
            }
        }
    }
    assert!(rows > 0, "the mounted library mints at least one row");
}

#[test]
fn an_interface_method_mint_never_yields_an_impl_provided_row() {
    let db = mounted_consumer();
    let app = app_root(&db);
    let interface = package_interface(&db, app);
    let view = DeclName::in_root(app, Vec::new(), Name::new("View"));
    let Some(ExportedType::Interface {
        required_methods, ..
    }) = interface.lookup_type(&[], &Name::new("View"))
    else {
        panic!("View is exported as an interface")
    };
    let declared = extern_interface_method(&db, &view, &Name::new("get")).unwrap();
    assert!(std::ptr::eq(
        extern_function_row(&db, declared),
        &required_methods[0]
    ));
    let (exported, provided_row) = interface
        .impls
        .iter()
        .find_map(|row| {
            row.methods
                .iter()
                .find(|method| method.name.as_str() == "get")
                .map(|method| (row, method))
        })
        .expect("Entry's View impl provides get");
    let block = extern_impl_block(&db, app, exported_impl_identity(exported)).unwrap();
    let provided = extern_impl_method(&db, block, &Name::new("get")).unwrap();
    assert!(std::ptr::eq(
        extern_function_row(&db, provided),
        provided_row
    ));
    assert_ne!(declared, provided);
    // Same dispatch slot, distinct rows: the ADDRESS is the identity, not
    // the target.
    assert_eq!(
        extern_function_row(&db, declared).target,
        extern_function_row(&db, provided).target
    );
    assert_eq!(provided.impl_block(&db), Some(block));
    assert_eq!(declared.impl_block(&db), None);
}

#[test]
fn impl_identity_agrees_between_a_source_block_and_its_exported_row() {
    for source in [LIBRARY, GENERIC_IMPL_LIBRARY] {
        let db = dependency_db(source);
        let app = app_root(&db);
        let from_source: Vec<_> = source_impl_locs(&db, app)
            .iter()
            .map(|&block| {
                let facts = impl_facts(&db, block)
                    .resolved()
                    .expect("the fixture's impl headers resolve");
                impl_identity(facts)
            })
            .collect();
        let from_rows: Vec<_> = package_interface(&db, app)
            .impls
            .iter()
            .map(exported_impl_identity)
            .collect();
        assert!(!from_source.is_empty());
        assert_eq!(from_source.len(), from_rows.len());
        for identity in &from_source {
            assert!(from_rows.contains(identity), "{identity:?}");
            assert!(extern_impl_block(&db, app, identity.clone()).is_some());
        }
    }
}

/// A written reorder of a parameter's bound conjunction (`A & B` vs
/// `B & A`) does not fork the identity: each bound list is canonically
/// sorted.
#[test]
fn impl_identity_ignores_bound_order() {
    const TWO_BOUNDS: &str = r#"
interface Marker<T> {
    function mark(self) -> T throws never
}

interface Other {
    function other(self) -> int throws never
}

class Pair<A, B> {
    first: A
    second: B
}

implement<L, R extends Marker<int> & Other> Marker<int> for Pair<L, R> {
    function mark(self) -> int throws never {
        self.second.mark() + self.second.other()
    }
}
"#;
    let db = dependency_db(TWO_BOUNDS);
    let app = app_root(&db);
    let row = &package_interface(&db, app).impls[0];
    let bounded = row
        .param_bounds
        .iter()
        .position(|bounds| bounds.len() >= 2)
        .expect("`R` carries two bounds");
    let mut reordered = row.clone();
    reordered.param_bounds[bounded].reverse();
    assert_ne!(reordered.param_bounds, row.param_bounds);
    assert_eq!(
        exported_impl_identity(&reordered),
        exported_impl_identity(row)
    );
}

#[test]
fn impl_identity_ignores_written_parameter_names_but_not_bounds() {
    let db = dependency_db(GENERIC_IMPL_LIBRARY);
    let app = app_root(&db);
    let row = &package_interface(&db, app).impls[0];
    assert_eq!(row.generic_params.len(), 2, "the fixture impl is generic");
    let renamed = rename_impl_params(row);
    assert_ne!(renamed.generic_params, row.generic_params);
    assert_eq!(
        exported_impl_identity(&renamed),
        exported_impl_identity(row)
    );
    let mut unbounded = row.clone();
    unbounded.param_bounds = vec![Vec::new(); row.generic_params.len()];
    assert_ne!(
        exported_impl_identity(&unbounded),
        exported_impl_identity(row)
    );
}

#[test]
fn structural_defaults_export_no_generated_impl_rows() {
    let db = dependency_db("class Bare { value: int }");
    assert!(package_interface(&db, app_root(&db)).impls.is_empty());
    let root = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_base::LangPackage::Baml)
        .expect("stdlib installed");
    for row in &package_interface(&db, root).impls {
        if baml_compiler2_hir_ty::impls::interface_default_impl(&db, &row.interface.name).is_some()
            || baml_compiler2_hir_ty::impls::is_compare_interface(&db, &row.interface.name)
        {
            assert!(
                !matches!(row.for_ty_pattern, baml_type::Ty::TypeVar(_)),
                "default implements must live on ExportedType::Interface, not as blanket impl rows"
            );
        }
    }
}

// ── What an exported row spells ──────────────────────────────────────────────

/// `Self` and its associated types stay symbolic everywhere an interface
/// row can mention them, `requires` arguments and pins included, and the
/// closure carries the child's own parameters.
#[test]
fn exported_interface_rows_keep_self_symbolic() {
    let db = dependency_db(
        r#"
interface Anchor {}
interface Source {
    type Item extends Anchor
    type Items = Self.Item[]
    function next(self) -> Self.Item throws never
}
interface Feed requires Source<Item = Self.Item> { type Item extends Anchor }

interface Pair<A, B> {}
interface Swapped<A, B> requires Pair<B, A> {}
interface Deep<X> requires Swapped<X, int> {}

interface Parent<P> {}
interface Crtp requires Parent<Self> {}
interface Projected requires Parent<Self.Item> { type Item }
interface Recur<T extends Parent<Self>> {}
interface Method {
    function f<U extends Parent<Self>>(self, u: U) -> int throws never
}
"#,
    );
    let viewpoint = Viewpoint::canonical(&db);
    let row = |name: &str| {
        package_interface(&db, app_root(&db))
            .lookup_type(&[], &Name::new(name))
            .unwrap_or_else(|| panic!("{name} is exported"))
    };
    let requires = |name: &str| -> Vec<String> {
        let ExportedType::Interface { requires, .. } = row(name) else {
            panic!("{name} must export as an interface");
        };
        requires
            .iter()
            .map(|required| required.to_ty().render_with(&viewpoint))
            .collect()
    };

    let ExportedType::Interface {
        associated_types,
        required_methods,
        ..
    } = row("Source")
    else {
        panic!("Source must export as an interface");
    };
    let [item, items] = associated_types.as_slice() else {
        panic!("{associated_types:#?}");
    };
    assert_eq!(
        item.bound.as_ref().unwrap().to_ty().render_with(&viewpoint),
        "app.Anchor"
    );
    assert_eq!(item.default, None);
    assert_eq!(items.bound, None);
    assert_eq!(
        items.default.as_ref().unwrap().render_with(&viewpoint),
        "(Self as app.Source).Item[]"
    );
    assert_eq!(
        required_methods[0].params[0].ty.render_with(&viewpoint),
        "Self"
    );
    assert_eq!(
        required_methods[0].return_type.render_with(&viewpoint),
        "(Self as app.Source).Item"
    );

    assert_eq!(
        requires("Feed"),
        ["app.Source<Item = (Self as app.Feed).Item>"]
    );
    assert_eq!(requires("Swapped"), ["app.Pair<B, A>"]);
    assert_eq!(
        requires("Deep"),
        ["app.Swapped<X, int>", "app.Pair<int, X>"]
    );
    assert_eq!(requires("Crtp"), ["app.Parent<Self>"]);
    assert_eq!(
        requires("Projected"),
        ["app.Parent<(Self as app.Projected).Item>"]
    );

    let ExportedType::Interface { param_bounds, .. } = row("Recur") else {
        panic!("Recur must export as an interface");
    };
    assert_eq!(
        param_bounds[0][0].to_ty().render_with(&viewpoint),
        "app.Parent<Self>"
    );
    let ExportedType::Interface {
        required_methods, ..
    } = row("Method")
    else {
        panic!("Method must export as an interface");
    };
    assert_eq!(
        required_methods[0].generic_param_bounds[0][0]
            .to_ty()
            .render_with(&viewpoint),
        "app.Parent<Self>"
    );
}

/// `Self` is the for-type in every position of an impl row's methods, and the
/// row carries the associated bindings and field links as written. (An omitted
/// binding is the interface row's default, realized where it is read.)
#[test]
fn exported_impl_rows_realize_self_and_keep_written_bindings() {
    let db = dependency_db(
        r#"
interface Mergeable { function merge(self, other: Self) -> Self throws never }
enum Tone { Soft Loud }
implement Mergeable for Tone {
    function merge(self, other: Self) -> Self throws never { self }
}

class Box<T extends Mergeable> { item: T }
implement<T extends Mergeable> Mergeable for Box<T> {
    function merge(self, other: Self) -> Self throws never { self }
}

interface Labeled { tag: string }
class Sticker {
    kind: string
    implements Labeled { tag as kind }
}

interface Source {
    type Item
    type Items = Self.Item[]
}
class Deck {
    implements Source { type Item = Sticker }
}
"#,
    );
    let viewpoint = Viewpoint::canonical(&db);
    let row = |for_ty: &str| {
        package_interface(&db, app_root(&db))
            .impls
            .iter()
            .find(|row| row.for_ty_pattern.render_with(&viewpoint) == for_ty)
            .unwrap_or_else(|| panic!("an impl for {for_ty} is exported"))
    };

    for for_ty in ["app.Tone", "app.Box<T>"] {
        let implementation = row(for_ty);
        assert_eq!(implementation.origin, ExportedImplOrigin::OutOfBody);
        let merge = &implementation.methods[0];
        let spelled: Vec<String> = merge
            .params
            .iter()
            .map(|param| &param.ty)
            .chain([&merge.return_type])
            .map(|ty| ty.render_with(&viewpoint))
            .collect();
        assert_eq!(spelled, [for_ty; 3]);
        // The impl's parameters are the row's, not the method's.
        assert!(merge.generic_params.is_empty());
    }

    let sticker = row("app.Sticker");
    assert!(matches!(
        &sticker.origin,
        ExportedImplOrigin::InBodyClass { class_qtn } if class_qtn.name().as_str() == "Sticker"
    ));
    assert_eq!(sticker.field_links, [(Name::new("tag"), Name::new("kind"))]);

    let bindings: Vec<(&str, String)> = row("app.Deck")
        .associated_types
        .iter()
        .map(|(name, ty)| (name.as_str(), ty.render_with(&viewpoint)))
        .collect();
    // `Items` is not written in the block. The row is all a mounting package
    // reads of the block, so the default is there as if it were written.
    assert_eq!(
        bindings,
        [
            ("Item", "app.Sticker".to_owned()),
            ("Items", "app.Sticker[]".to_owned()),
        ]
    );
}

/// A namespace holding nothing but an interface is still listed, so a
/// source-less resolver can walk to it.
#[test]
fn an_interface_only_namespace_is_exported() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/hir-ty-interface-only-namespace"));
    db.file("shapes/marker.baml", "interface Marker {}");
    let interface = package_interface(&db, db.workspace_root().unwrap());
    let shapes = [Name::new("shapes")];
    assert!(interface.namespaces.contains(shapes.as_slice()));
    assert!(matches!(
        interface.lookup_type(&shapes, &Name::new("Marker")),
        Some(ExportedType::Interface { .. })
    ));
}

/// A dependency's item is reached by the full path from its edge name, in a
/// language package (`baml`) and a mounted one (`app`) alike.
#[test]
fn a_dependency_item_resolves_only_from_its_edge_name() {
    let mut db = mounted_consumer();
    let file = db.file("paths.baml", "");
    let resolves = |path: &str| !matches!(named_type(&db, file, path), baml_type::Ty::Error);
    for path in ["baml.iter.Iterator", "baml.iter.Range", "app.View"] {
        assert!(resolves(path), "{path}");
    }
    for path in ["iter.Iterator", "iter.Range", "View"] {
        assert!(!resolves(path), "{path}");
    }
}

fn rename_impl_params(row: &ExportedImpl) -> ExportedImpl {
    fn rename(param: &ParamTy) -> ParamTy {
        ParamTy::new(
            param.index(),
            Name::new(format!("Renamed{}", param.index())),
        )
    }
    fn rewrite(ty: &baml_type::Ty) -> baml_type::Ty {
        baml_type::unify::rewrite_ty(ty, &mut |ty| match ty {
            baml_type::Ty::TypeVar(param) => Some(baml_type::Ty::TypeVar(rename(param))),
            _ => None,
        })
    }
    ExportedImpl {
        interface: row.interface.map_tys(rewrite),
        for_ty_pattern: rewrite(&row.for_ty_pattern),
        generic_params: row.generic_params.iter().map(rename).collect(),
        param_bounds: row
            .param_bounds
            .iter()
            .map(|bounds| bounds.iter().map(|bound| bound.map_tys(rewrite)).collect())
            .collect(),
        associated_types: row.associated_types.clone(),
        field_links: row.field_links.clone(),
        origin: row.origin.clone(),
        methods: row.methods.clone(),
    }
}

#[test]
fn extern_signature_is_the_source_signature_after_export_reduction() {
    let (db, file) = library_db_and_file();
    let app = app_root(&db);
    let mut compared = 0;
    for (function, loc) in source_and_extern_locs(&db, file, app) {
        let Some(loc) = loc else { continue };
        let source = function_signature_ty(&db, function);
        let exported = extern_signature_ty(&db, loc);
        let reduce = |ty: &baml_type::Ty| reduce_ground_projections(&db, ty, 8);
        assert_eq!(source.params.len(), exported.params.len());
        for (from_source, from_row) in source.params.iter().zip(&exported.params) {
            assert_eq!(from_source.name, from_row.name);
            assert_eq!(from_source.mode, from_row.mode);
            assert_eq!(reduce(&from_source.ty), from_row.ty);
        }
        assert_eq!(reduce(&source.return_type), exported.return_type);
        assert_eq!(source.generic_params, exported.generic_params);
        assert_eq!(source.builtin_kind, exported.builtin_kind);
        assert_eq!(
            callable_throws_of(&db, DeclRef::Source(function)),
            callable_throws_of(&db, DeclRef::External(loc))
        );
        compared += 1;
    }
    assert!(compared >= 6, "{compared}");
}

#[test]
fn callable_takes_self_agrees_across_lanes_and_with_the_export_predicate() {
    let (db, file) = library_db_and_file();
    let app = app_root(&db);
    let (mut seen_instance, mut seen_static) = (false, false);
    for (function, loc) in source_and_extern_locs(&db, file, app) {
        let Some(loc) = loc else { continue };
        let declared = baml_compiler2_hir::item_data::function_data(&db, function)
            .params
            .first()
            .is_some_and(|param| param.name.as_str() == "self");
        let takes_self = callable_takes_self(&db, DeclRef::Source(function));
        assert_eq!(takes_self, declared);
        assert_eq!(takes_self, callable_takes_self(&db, DeclRef::External(loc)));
        assert_eq!(
            takes_self,
            exported_takes_self(extern_function_row(&db, loc))
        );
        if takes_self {
            seen_instance = true;
        } else {
            seen_static = true;
        }
    }
    assert!(seen_instance && seen_static);
}

// ── Re-exports ───────────────────────────────────────────────────────────────

/// The library served as `app`, reached only through `view` (the consumer
/// has no edge to `app`), which re-exports `app`'s declarations as
/// `reexports` says.
fn view_world(reexports: &[(&str, ReExport<TypeName>)]) -> Result<ProjectDatabase, String> {
    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(std::path::Path::new("/hir-ty-package-interface-view"));
    let lib = db
        .add_source_root(
            baml_db::SourceRootSpec::new("<builtin>/app", baml_base::SourceRootKind::Dynamic)
                .named(Name::new("app"))
                .served_from(library_blob()),
        )
        .expect("the library mounts");
    let mut interface = PackageInterface::<TypeName> {
        types: Default::default(),
        functions: Default::default(),
        values: Default::default(),
        throw_sets: Default::default(),
        namespaces: [Vec::new()].into_iter().collect(),
        impls: Vec::new(),
        reexports: Default::default(),
    };
    interface.reexports.insert(
        Vec::new(),
        reexports
            .iter()
            .map(|(name, reexport)| (Name::new(*name), reexport.clone()))
            .collect(),
    );
    // The view's one edge, `app`, is its one direct entry, bound to the
    // library's interface as mounted here.
    let blob = encode_wire(&slotted(
        "view",
        direct(&[("app", interface_digest(&db, lib))]),
        interface,
    ));
    let view = db
        .add_source_root(
            baml_db::SourceRootSpec::new("<builtin>/view", baml_base::SourceRootKind::Dynamic)
                .named(Name::new("view"))
                .depending_on(vec![baml_base::Dependency {
                    name: Name::new("app"),
                    root: lib,
                }])
                .served_from(blob),
        )
        .map_err(|error| match error {
            SourceRootError::InvalidInterface { message } => message,
            other => panic!("a view is refused only for its interface, got {other:?}"),
        })?;
    db.add_dependency(
        workspace,
        baml_base::Dependency {
            name: Name::new("view"),
            root: view,
        },
    )
    .expect("the workspace reaches the view");
    Ok(db)
}

/// An item of the viewing namespace spelled like the edge shadows the edge
/// (`TYPE_SYSTEM.md` § Declarations, Packages, and Names): `view.Entry` would
/// read a member of the item, so the re-export is no source spelling either,
/// and the declaration displays by its package's own name.
#[test]
fn a_re_export_through_a_shadowed_edge_is_not_a_source_spelling() {
    use baml_compiler2_hir_ty::render::{Unspellable, Viewpoint};
    let mut db = view_world(&[("Entry", ReExport::Type(wire_name("app", &[], "Entry")))])
        .expect("a faithful view mounts");
    db.file(
        "/hir-ty-package-interface-view/main.baml",
        "class view { x: int }\n",
    );
    let view = db.dependency_named("view");
    let lib = baml_compiler2_hir::package::dependency_named(&db, view, &Name::new("app"))
        .expect("the view reaches the library as `app`");
    let workspace = db.workspace_root().unwrap();
    let entry = DeclName::in_root(lib, Vec::new(), Name::new("Entry"));
    let viewpoint = Viewpoint::user_facing(&db, workspace);
    assert_eq!(
        viewpoint.source_path(&entry),
        Err(Unspellable(entry.clone()))
    );
    assert_eq!(viewpoint.path(&entry), "app.Entry");
}

#[test]
fn a_re_export_resolves_to_the_defining_declaration() {
    use baml_compiler2_hir_ty::{
        package_interface::{exported_function_head, exported_type_row},
        render::Viewpoint,
    };
    let mut db = view_world(&[
        ("Entry", ReExport::Type(wire_name("app", &[], "Entry"))),
        ("Twin", ReExport::Type(wire_name("app", &[], "Entry"))),
        (
            "choose",
            ReExport::Function(wire_name("app", &[], "choose")),
        ),
    ])
    .expect("a faithful view mounts");
    let view = db.dependency_named("view");
    // The workspace has no edge to the library: only the view reaches it.
    let lib = baml_compiler2_hir::package::dependency_named(&db, view, &Name::new("app"))
        .expect("the view reaches the library as `app`");
    let workspace = db.workspace_root().unwrap();
    let entry = DeclName::in_root(lib, Vec::new(), Name::new("Entry"));

    // Both names read the library's row, whose head is the identity.
    for name in ["Entry", "Twin"] {
        let row = exported_type_row(&db, view, &[], &Name::new(name))
            .unwrap_or_else(|| panic!("`view.{name}` resolves"));
        assert!(matches!(row, ExportedType::Class { qtn, .. } if *qtn == entry));
    }
    assert_eq!(
        exported_function_head(&db, view, &[], &Name::new("choose")),
        Some(DeclName::in_root(lib, Vec::new(), Name::new("choose")))
    );
    // The consumer has no edge to `lib`: it RENDERS the declaration by the
    // re-export that reaches it.
    let viewpoint = Viewpoint::user_facing(&db, workspace);
    assert_eq!(viewpoint.path(&entry), "view.Entry");
    assert_eq!(viewpoint.source_path(&entry).as_deref(), Ok("view.Entry"));

    // Source sees one type under both spellings.
    db.file(
        "main.baml",
        "function f(value: view.Twin) -> view.Entry throws never { value }\n\
         function g(value: view.Entry) -> view.Twin throws never { value }",
    );
    assert_no_diagnostic_errors(&db);

    // On the wire the consumer locates the transitive declaration's package by
    // the route it reached it through, the view's own edge to the library, and
    // checks it against the library's interface digest.
    let wire = export_interface(&db, workspace);
    let lib_digest = baml_artifact::payload_digest(
        baml_artifact::ArtifactKind::PackageInterface,
        &library_blob(),
    )
    .expect("library blob digest");
    assert!(
        wire.dependencies
            .own
            .iter()
            .any(|edge| edge.name.as_str() == "view"),
        "the view is a direct entry"
    );
    let lib_slot = wire
        .dependencies
        .slots()
        .find(|slot| {
            wire.dependencies.direct_edge(*slot).is_none()
                && wire.dependencies.get(*slot).and_then(Locator::digest) == Some(lib_digest)
        })
        .expect("the library is an entry reached through the view");
    let entry_head = WireName::qualified(lib_slot, Vec::new(), Name::new("Entry"));
    for function in ["f", "g"] {
        let row = wire
            .rows
            .lookup_function(&[], &Name::new(function))
            .unwrap_or_else(|| panic!("`{function}` is exported"));
        assert!(
            matches!(&row.return_type, baml_type::Ty::Class(head, _) if *head == entry_head),
            "`{function}` returns the library's `Entry` by slot, got {:?}",
            row.return_type
        );
    }
}

#[test]
fn a_self_re_export_is_refused() {
    let refused = view_world(&[("Entry", ReExport::Type(wire_name("view", &[], "Entry")))])
        .expect_err("a re-export of the package itself is refused");
    assert_eq!(
        refused,
        "the re-export `view.Entry` names a declaration of the package itself"
    );
}

/// A blob's direct entry carries the digest of the interface it was compiled
/// against; mounted beside a package serving another interface under that
/// edge, it is refused at the mount (OCaml's "inconsistent assumptions over
/// interface") before anything reads a row. An entry naming an edge the
/// mount does not have is refused the same way.
#[test]
fn a_blob_compiled_against_another_interface_is_refused_at_the_mount() {
    let refusal = |table: Dependencies| -> String {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("/hir-ty-package-interface-stale-view"));
        let lib = db
            .add_source_root(
                baml_db::SourceRootSpec::new("<builtin>/app", baml_base::SourceRootKind::Dynamic)
                    .named(Name::new("app"))
                    .served_from(library_blob()),
            )
            .expect("the library mounts");
        let mut rows = PackageInterface::<TypeName> {
            types: Default::default(),
            functions: Default::default(),
            values: Default::default(),
            throw_sets: Default::default(),
            namespaces: [Vec::new()].into_iter().collect(),
            impls: Vec::new(),
            reexports: Default::default(),
        };
        rows.reexports.insert(
            Vec::new(),
            [(
                Name::new("Entry"),
                ReExport::Type(wire_name("app", &[], "Entry")),
            )]
            .into_iter()
            .collect(),
        );
        let blob = encode_wire(&slotted("view", table, rows));
        match db.add_source_root(
            baml_db::SourceRootSpec::new("<builtin>/view", baml_base::SourceRootKind::Dynamic)
                .named(Name::new("view"))
                .depending_on(vec![baml_base::Dependency {
                    name: Name::new("app"),
                    root: lib,
                }])
                .served_from(blob),
        ) {
            Err(SourceRootError::InvalidInterface { message }) => message,
            other => panic!("a stale or misaddressed blob is refused at the mount, got {other:?}"),
        }
    };

    let stale = refusal(direct(&[("app", [7; 32])]));
    assert!(
        stale.starts_with("dependency slot 1: the package found has interface digest ")
            && stale.ends_with(&format!("and the compile read {}", "07".repeat(32))),
        "{stale}"
    );

    // Slot 2 names an edge the view does not have; the binder stops there
    // (slot 1 carries `app`, so the rows have a slot to spell it by).
    assert_eq!(
        refusal(direct(&[("nope", [7; 32]), ("app", [7; 32])])),
        "dependency slot 2: edge `nope` names no package"
    );
}

/// A mount whose dependency has changed since it was compiled is refused by
/// who binds it. A package that can merely reach the mount still exports: it
/// follows the mount's edges without reading a row.
#[test]
fn a_package_beside_a_stale_mount_still_exports() {
    use baml_base::{Dependency, SourceRootKind};
    use baml_db::SourceRootSpec;
    let at = |path: &str| std::path::PathBuf::from(format!("/stale-mount/{path}"));
    let edge = |name: &str, root| Dependency {
        name: Name::new(name),
        root,
    };
    let base = |db: &mut ProjectDatabase, text: &str| {
        let root = db
            .add_source_root(SourceRootSpec::new(at("base"), SourceRootKind::Dependency))
            .unwrap();
        db.add_or_update_file_in(root, &at("base/base.baml"), text)
            .unwrap();
        root
    };
    let compiled = "class Token { value: int }\n";
    let blob = {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let base = base(&mut db, compiled);
        let spec = SourceRootSpec::new(at("mount"), SourceRootKind::Dependency)
            .depending_on(vec![edge("base", base)]);
        let mount = db.add_source_root(spec).unwrap();
        let text = "function make() -> base.Token { base.Token { value: 1 } }\n";
        db.add_or_update_file_in(mount, &at("mount/mount.baml"), text)
            .unwrap();
        export_interface(&db, mount).encode_artifact().unwrap()
    };

    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let base = base(&mut db, compiled);
    let spec = SourceRootSpec::new(at("mount"), SourceRootKind::Dependency)
        .depending_on(vec![edge("base", base)])
        .served_from(blob);
    let mount = db.add_source_root(spec).expect("the mount is current");
    let spec = SourceRootSpec::new(at("app"), SourceRootKind::Workspace)
        .depending_on(vec![edge("mount", mount)]);
    let app = db.add_source_root(spec).unwrap();
    db.add_or_update_file_in(app, &at("app/main.baml"), "function f() -> int { 1 }\n")
        .unwrap();
    let before = export_interface(&db, app);

    let edited = "class Token { value: int, more: int }\n";
    db.add_or_update_file_in(base, &at("base/base.baml"), edited)
        .unwrap();
    assert_eq!(before, export_interface(&db, app));
}

#[test]
fn a_dangling_re_export_is_refused() {
    let refused = view_world(&[("Missing", ReExport::Type(wire_name("app", &[], "Missing")))])
        .expect_err("a re-export of nothing is refused");
    assert_eq!(
        refused,
        "the re-export `view.Missing` names `app.Missing`, which its package does not export as that kind"
    );
    let wrong_kind = view_world(&[("choose", ReExport::Type(wire_name("app", &[], "choose")))])
        .expect_err("a re-export of a function as a type is refused");
    assert_eq!(
        wrong_kind,
        "the re-export `view.choose` names `app.choose`, which its package does not export as that kind"
    );
}

#[test]
fn generic_throws_type_var_is_preserved_in_bmeta_and_runtime_signature() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/generic-throws-bmeta"));
    let source = r#"
function fail<T>(x: T) -> int throws T { throw x }
function fail_or_int<T>(x: T, flag: bool) -> int throws int | T {
    if (flag) { throw 1 }
    throw x
}
function apply(f: () -> int) -> int { f() }
"#;
    db.file("main.baml", source);
    assert_no_diagnostic_errors(&db);

    let root = db.workspace_root().expect("workspace root");
    let iface = package_interface(&db, root);
    let t_var = baml_type::Ty::TypeVar(ParamTy::new(0, Name::new("T")));

    let fail_facts = iface.throw_sets.transitive_for(&Name::new("fail")).unwrap();
    assert_eq!(
        fail_facts.iter().cloned().collect::<Vec<_>>(),
        vec![t_var.clone()]
    );

    let union_facts = iface
        .throw_sets
        .transitive_for(&Name::new("fail_or_int"))
        .unwrap();
    assert!(union_facts.contains(&baml_type::Ty::Int) && union_facts.contains(&t_var));

    // Synthetic callback effect params still drop from `runtime_throw_facts`.
    assert!(
        iface
            .throw_sets
            .transitive_for(&Name::new("apply"))
            .unwrap()
            .is_empty()
    );

    // Round-trip through `.bmeta` (`BcuMeta`).
    let bytes = export_interface(&db, root).encode_artifact().unwrap();
    let imported = import_interface(&db, root, &BcuMeta::decode_artifact(&bytes).unwrap()).unwrap();
    assert_eq!(
        imported.throw_sets.transitive_for(&Name::new("fail")),
        Some(fail_facts)
    );
}

#[test]
fn bmeta_carries_sdk_codegen_metadata() {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("/bmeta-sdk-metadata"));
    let source = r#"
/// A documented record.
@baml.json.OmitNulls
class Record {
    /// Primary identifier.
    @baml.json.Rename(key = "recordId")
    id: string,
    @baml.json.Flatten
    extra: map<string, json>,
    note: string?,
}

/// An explicit status.
enum Status {
    /// Currently running.
    @baml.json.Rename(key = "active")
    Active,
    Done,
}

/// A documented contract.
interface Named {
    function label(self) -> string throws never;
}

/// A documented helper.
function greet(name: string, excited: bool = false) -> string {
    if (excited) { name + "!" } else { name }
}
"#;
    db.file("main.baml", source);
    assert_no_diagnostic_errors(&db);

    let root = db.workspace_root().expect("workspace root");
    let bytes = export_interface(&db, root).encode_artifact().unwrap();
    let decoded = BcuMeta::decode_artifact(&bytes).unwrap();
    let imported = import_interface(&db, root, &decoded).unwrap();

    let ExportedType::Class {
        docstring,
        body,
        crossing,
        json_omit_nulls,
        ..
    } = imported.lookup_type(&[], &Name::new("Record")).unwrap()
    else {
        panic!("expected Record class");
    };
    assert_eq!(docstring.as_deref(), Some("A documented record."));
    assert_eq!(*crossing, baml_type::ClassCrossing::Fields);
    assert!(*json_omit_nulls);
    let fields = body.fields();
    assert_eq!(
        fields[0].2.docstring.as_deref(),
        Some("Primary identifier.")
    );
    assert_eq!(fields[0].2.json_rename.as_deref(), Some("recordId"));
    assert!(fields[1].2.json_flatten);

    let ExportedType::Enum {
        docstring,
        variants,
        variant_attrs,
        ..
    } = imported.lookup_type(&[], &Name::new("Status")).unwrap()
    else {
        panic!("expected Status enum");
    };
    assert_eq!(docstring.as_deref(), Some("An explicit status."));
    assert_eq!(variants.len(), 2);
    assert_eq!(variant_attrs.len(), 2);
    assert_eq!(
        variant_attrs[0].docstring.as_deref(),
        Some("Currently running.")
    );
    assert_eq!(variant_attrs[0].json_rename.as_deref(), Some("active"));
    assert_eq!(variant_attrs[1].docstring, None);
    assert_eq!(variant_attrs[1].json_rename, None);

    let ExportedType::Interface { docstring, .. } =
        imported.lookup_type(&[], &Name::new("Named")).unwrap()
    else {
        panic!("expected Named interface");
    };
    assert_eq!(docstring.as_deref(), Some("A documented contract."));

    let greet = imported
        .lookup_function(&[], &Name::new("greet"))
        .expect("greet function");
    assert_eq!(greet.docstring.as_deref(), Some("A documented helper."));
    assert!(!greet.is_language_internal);
    assert_eq!(greet.origin, baml_bcu::mir::FunctionOrigin::UserDefined);
    assert_eq!(greet.params[1].mode, baml_type::FunctionParamMode::Optional);
}

/// Error diagnostics of `consumer` against `library`, reached as `app`: first
/// from the library's source, then from its exported interface.
fn errors_from_source_and_mount(library: &str, consumer: &str) -> [Vec<String>; 2] {
    let errors = |mut db: ProjectDatabase| {
        db.file("main.baml", consumer);
        collect_diagnostics(&db)
            .iter()
            .filter(|diagnostic| diagnostic.severity == baml_compiler_diagnostics::Severity::Error)
            .map(|diagnostic| format!("[{}] {}", diagnostic.code(), diagnostic.message))
            .collect::<Vec<_>>()
    };
    let source = dependency_db(library);
    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &export_interface(&source, app_root(&source)),
    )
    .expect("package interface serializes");
    let mut mounted = ProjectDatabase::new();
    mounted.workspace(std::path::Path::new("/hir-ty-package-interface-inference"));
    mounted.mount("app", blob);
    [errors(source), errors(mounted)]
}

/// Impl selection for a goal with unsolved variables reads a mounted
/// package's impls, as it reads a source dependency's: the impl decides the
/// interface's type argument or associated type.
#[test]
fn a_mounted_impl_decides_an_inferred_interface_argument() {
    let argument = r#"
interface Source<T> { function next(self) -> T throws never }
class Counter {
    start: int
    implements Source<int> { function next(self) -> int throws never { self.start + 1 } }
}
function first<T, S extends Source<T>>(source: S) -> T throws never { source.next() }
"#;
    let associated = r#"
interface Source { type Item
    function next(self) -> Self.Item throws never }
class Counter {
    start: int
    implements Source { type Item = int
        function next(self) -> int throws never { self.start + 1 } }
}
function first<T, S extends Source<Item = T>>(source: S) -> T throws never { source.next() }
"#;
    // The interface's own default supplies the associated type.
    let associated_default = r#"
interface Source<U> { type Item = U
    function next(self) -> Self.Item throws never }
class Counter {
    start: int
    implements Source<int> { function next(self) -> int throws never { self.start + 1 } }
}
function first<T, U, S extends Source<U, Item = T>>(source: S) -> T throws never { source.next() }
"#;
    // `n + 1` needs `n: int`, and nothing but the impl says so.
    let consumer = r#"
function main() -> int throws never {
    let n = app.first(app.Counter { start: 41 });
    n + 1
}
"#;
    for library in [argument, associated, associated_default] {
        let [source, mounted] = errors_from_source_and_mount(library, consumer);
        assert!(source.is_empty(), "{library}\n{source:#?}");
        assert!(mounted.is_empty(), "{library}\n{mounted:#?}");
    }
}

/// Several mounted impls that could prove a goal are still ambiguous, and a
/// class with none still does not implement the interface.
#[test]
fn mounted_impls_that_do_not_decide_a_goal_are_reported_as_source_ones_are() {
    let library = r#"
interface Source<T> { function next(self) -> T throws never }
class Counter {
    implements Source<int> { function next(self) -> int throws never { 1 } }
    implements Source<string> { function next(self) -> string throws never { "s" } }
}
class Plain {}
function first<T, S extends Source<T>>(source: S) -> T throws never { source.next() }
"#;
    for (class, code, verdict) in [
        ("Counter", "E0155", "more than one implementation"),
        ("Plain", "E0001", "does not implement interface"),
    ] {
        let consumer = format!(
            "function main() -> int throws never {{ let n = app.first(app.{class} {{}}); 1 }}"
        );
        let [source, mounted] = errors_from_source_and_mount(library, &consumer);
        assert_eq!(source, mounted, "{class}");
        assert!(
            mounted.len() == 1 && mounted[0].contains(code) && mounted[0].contains(verdict),
            "{class}: {mounted:#?}"
        );
    }
}

/// A mounted out-of-body impl provides its methods on a receiver whose type
/// argument is not known yet; two that provide the same method are ambiguous.
#[test]
fn a_mounted_impl_method_is_found_on_a_partly_inferred_receiver() {
    let library = r#"
interface Size { function size(self) -> int throws never }
interface Weight { function size(self) -> int throws never }
class Bag<T> { items: T[] }
implement<T> Size for Bag<T> { function size(self) -> int throws never { self.items.length() } }
function empty<T>() -> Bag<T> throws never { Bag<T> { items: [] } }
"#;
    let consumer = r#"
function main() -> int throws never {
    let bag = app.empty();
    let n = bag.size();
    bag.items.push(1);
    n
}
"#;
    let [source, mounted] = errors_from_source_and_mount(library, consumer);
    assert!(source.is_empty(), "{source:#?}");
    assert!(mounted.is_empty(), "{mounted:#?}");

    let two = format!(
        "{library}\nimplement<T> Weight for Bag<T> {{ function size(self) -> int throws never {{ 9 }} }}"
    );
    let [source, mounted] = errors_from_source_and_mount(&two, consumer);
    assert!(
        source.len() == 1 && source[0].starts_with("[E0121]"),
        "{source:#?}"
    );
    assert_eq!(source, mounted);
}

/// The runtime compiler serves the standard library from its interfaces, so
/// an empty list's methods, which its impls provide, come from a mount.
#[test]
fn the_precompiled_stdlib_provides_methods_on_an_empty_list() {
    let sources = {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        db
    };
    let mut db = ProjectDatabase::new();
    db.ensure_precompiled_stdlib(&baml_db::stdlib_prefix::stdlib_interfaces(&sources));
    db.add_source_root(baml_db::SourceRootSpec::new(
        "/hir-ty-package-interface-stdlib",
        baml_base::SourceRootKind::Workspace,
    ))
    .expect("a workspace root");
    db.file(
        "main.baml",
        r#"
function main() -> int throws never {
    let xs = [];
    let n = xs.iter().filter((x) -> bool { true }).count();
    xs.push(1);
    n
}
"#,
    );
    assert_no_diagnostic_errors(&db);
}
