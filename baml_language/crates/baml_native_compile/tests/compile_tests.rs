//! Runtime compilation against a host image: front end, link, and the id
//! stability the code generator and runtime rely on.

#![allow(clippy::cast_possible_truncation)]

use std::path::Path;

use baml_bcu::{FuncKey, GlobalId, LocalTypeDecl, TypeDefId, mir::OptLevel};
use baml_db::{
    CheckedWorld, Dependency, Name, ProjectDatabase, ProjectDiagnostics, SourceRoot,
    SourceRootKind, SourceRootSpec,
};
use baml_mir_linker::{LinkedMirProgram, PackageIdx, PackageKind};
use baml_native_compile::{
    CompileRequest, CompiledPackage, Diagnostic, HostImage, PackageOrigin, PackageRef,
    RuntimeBases, compile,
};

const CORE_BAML: &str = r#"
enum Priority {
    Low
    Medium
    High
}

interface Describable {
    function label(self) -> string throws never
}

class Tag {
    key string
    weight int
}

const CORE_BASE = 10
"#;

const LIB_BAML: &str = r#"
function weigh(t: core.Tag) -> int throws never {
    t.weight + core.CORE_BASE
}
"#;

const APP_BAML: &str = r#"
class Item {
    name string
    priority core.Priority

    implements core.Describable {
        function label(self) -> string throws never {
            self.name
        }
    }
}

interface Shape {
    function area(self) -> int throws never
}

const GREETING = "hello"
const ITEMS: string[] = ["a", "b"]

function Plan(item: Item) -> string throws never {
    GREETING + " " + item.name
}

function total(shapes: Shape[]) -> int throws never {
    let sum = 0;
    for (let s in shapes) {
        sum = sum + s.area();
    }
    sum
}

function main() -> int throws never {
    lib.weigh(core.Tag { key: "a", weight: 1 })
}
"#;

/// The host program: `core` <- `lib` <- `app` (the root), plus the stdlib.
fn host_db() -> (ProjectDatabase, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let core = db
        .add_source_root(
            SourceRootSpec::new("/host/core", SourceRootKind::Dependency).named(Name::new("core")),
        )
        .expect("core root");
    let lib = db
        .add_source_root(
            SourceRootSpec::new("/host/lib", SourceRootKind::Dependency)
                .named(Name::new("lib"))
                .depending_on(vec![Dependency {
                    name: Name::new("core"),
                    root: core,
                }]),
        )
        .expect("lib root");
    let app = db
        .add_source_root(
            SourceRootSpec::new("/host/app", SourceRootKind::Workspace).depending_on(vec![
                Dependency {
                    name: Name::new("core"),
                    root: core,
                },
                Dependency {
                    name: Name::new("lib"),
                    root: lib,
                },
            ]),
        )
        .expect("app root");
    db.add_or_update_file_in(core, Path::new("/host/core/core.baml"), CORE_BAML);
    db.add_or_update_file_in(lib, Path::new("/host/lib/lib.baml"), LIB_BAML);
    db.add_or_update_file_in(app, Path::new("/host/app/app.baml"), APP_BAML);
    (db, app)
}

/// The host image and the host program's own unoptimized link.
fn host() -> (HostImage, LinkedMirProgram) {
    let (db, app) = host_db();
    let diagnostics = ProjectDiagnostics::collect(&db);
    let world = CheckedWorld::check(&diagnostics, app).unwrap_or_else(|refused| {
        panic!("host fixture has errors: {:#?}", refused.errors());
    });
    let image = HostImage::build(&world, OptLevel::Two).expect("build host image");
    let linked = world
        .compile_linked_mir(OptLevel::Zero)
        .expect("host compile_linked_mir");
    (image, linked)
}

fn host_ref(image: &HostImage, name: &str) -> PackageRef {
    let index = image
        .package_named(name)
        .unwrap_or_else(|| panic!("no host package `{name}`"));
    PackageRef::Host(index.raw())
}

fn root_ref(image: &HostImage) -> PackageRef {
    PackageRef::Host(image.root().raw())
}

fn request(files: &[(&str, &str)], packages: Vec<(&str, PackageRef)>) -> CompileRequest {
    CompileRequest {
        files: files
            .iter()
            .map(|(path, text)| ((*path).to_owned(), (*text).to_owned()))
            .collect(),
        packages: packages
            .into_iter()
            .map(|(alias, target)| (alias.to_owned(), target))
            .collect(),
        ..CompileRequest::default()
    }
}

fn compile_ok(image: &HostImage, request: CompileRequest) -> CompiledPackage {
    compile(image, request).unwrap_or_else(|diagnostics| {
        panic!("compile failed: {diagnostics:#?}");
    })
}

fn compile_err(image: &HostImage, request: CompileRequest) -> Vec<Diagnostic> {
    match compile(image, request) {
        Ok(_) => panic!("compile unexpectedly succeeded"),
        Err(diagnostics) => {
            assert!(
                diagnostics.iter().any(Diagnostic::is_error),
                "a failed compile reports an error: {diagnostics:#?}"
            );
            diagnostics
        }
    }
}

/// A new package that imports the host root, a host dependency, and the
/// stdlib, and defines classes, an enum, functions, globals with
/// initializers, and an implementation of a host interface.
const SQUARES_BAML: &str = r#"
class Square {
    side int

    implements app.Shape {
        function area(self) -> int throws never {
            self.side * self.side
        }
    }
}

enum Color {
    Red
    Green
}

class Palette {
    colors Color[]
    priority core.Priority
}

const BASE = 40
const DERIVED = BASE + 2
const NAMES: string[] = ["x", "y", "z"]

function area_of(side: int) -> int throws never {
    let s = Square { side: side };
    s.area()
}

function describe(item: app.Item) -> string throws never {
    app.Plan(item) + " / " + NAMES.length().to_string()
}

function total_area(sides: int[]) -> int throws never {
    let shapes: app.Shape[] = [];
    for (let side in sides) {
        shapes.push(Square { side: side });
    }
    app.total(shapes) + DERIVED
}

function make_item(name: string) -> app.Item throws never {
    app.Item { name: name, priority: core.Priority.High }
}
"#;

const CIRCLES_BAML: &str = r#"
class Circle {
    radius int

    implements app.Shape {
        function area(self) -> int throws never {
            3 * self.radius * self.radius
        }
    }
}

const UNIT = Circle { radius: 1 }

function unit_area() -> int throws never {
    UNIT.area()
}
"#;

const CONSUMER_BAML: &str = r#"
class Board {
    squares squares.Square[]
}

const BOARD_BASE = squares.DERIVED + 1

function board_area(b: Board) -> int throws never {
    let shapes: app.Shape[] = [];
    for (let s in b.squares) {
        shapes.push(s);
    }
    app.total(shapes) + BOARD_BASE
}
"#;

fn squares_request(image: &HostImage) -> CompileRequest {
    request(
        &[("squares.baml", SQUARES_BAML)],
        vec![("app", root_ref(image)), ("core", host_ref(image, "core"))],
    )
}

/// Every host-owned row of `program` equals the host link's row.
fn assert_host_prefix(host: &LinkedMirProgram, program: &LinkedMirProgram, bodies_equal: bool) {
    let host_packages = host.packages.len();
    assert_eq!(&program.packages[..host_packages], &host.packages[..]);
    assert_eq!(&program.files[..host.files.len()], &host.files[..]);
    assert_eq!(
        &program.type_defs[..host.type_defs.len()],
        &host.type_defs[..]
    );
    assert_eq!(&program.globals[..host.globals.len()], &host.globals[..]);
    assert_eq!(
        &program.impl_rules[..host.impl_rules.len()],
        &host.impl_rules[..]
    );
    assert_eq!(
        &program.well_known_types[..host.well_known_types.len()],
        &host.well_known_types[..]
    );
    assert_eq!(program.well_known_types.len(), host.well_known_types.len());
    for (index, (host_func, new_func)) in host.funcs.iter().zip(&program.funcs).enumerate() {
        assert_eq!(host_func.0, new_func.0, "owner of func {index}");
        assert_eq!(host_func.1.key, new_func.1.key, "key of func {index}");
        if bodies_equal {
            assert_eq!(host_func.1, new_func.1, "func {index}");
        }
    }
    // Every host package keeps its place in the init order.
    let host_order: Vec<PackageIdx> = program
        .init_order
        .iter()
        .copied()
        .filter(|package| package.as_usize() < host_packages)
        .collect();
    assert_eq!(host_order, host.init_order);
}

fn type_named(program: &LinkedMirProgram, package: PackageIdx, name: &str) -> TypeDefId {
    let range = program.package(package).type_def_range.clone();
    range
        .map(TypeDefId::new)
        .find(|&id| program.type_def(id).1.name.as_str() == name)
        .unwrap_or_else(|| panic!("no type `{name}` in package {package:?}"))
}

fn global_named(program: &LinkedMirProgram, package: PackageIdx, name: &str) -> GlobalId {
    let range = program.package(package).global_range.clone();
    range
        .map(GlobalId::new)
        .find(|&id| program.global(id).1.name.as_str() == name)
        .unwrap_or_else(|| panic!("no global `{name}` in package {package:?}"))
}

#[test]
fn image_links_to_the_host_program() {
    let (image, host_linked) = host();
    assert_eq!(image.link().expect("image links"), host_linked);
    // Every stdlib package is part of the host's link, so no runtime compile
    // adds a package the running program lacks other than the new one.
    let languages = image
        .packages()
        .iter()
        .filter(|package| matches!(package.kind, PackageKind::Language(_)))
        .count();
    assert_eq!(languages, image.stdlib_interfaces().len());
    let extent = image.id_extent();
    assert_eq!(extent.packages as usize, host_linked.packages.len());
    assert_eq!(extent.type_defs as usize, host_linked.type_defs.len());
    assert_eq!(extent.globals as usize, host_linked.globals.len());
    assert_eq!(extent.funcs as usize, host_linked.funcs.len());
    assert_eq!(extent.files as usize, host_linked.files.len());
    assert_eq!(extent.impl_rules as usize, host_linked.impl_rules.len());
}

#[test]
#[allow(clippy::print_stderr)]
fn image_round_trips() {
    let (image, _) = host();
    let bytes = image.to_bytes().expect("encode");
    let decoded = HostImage::from_bytes(&bytes).expect("decode");
    assert_eq!(decoded, image);
    let compressed = image.to_compressed_bytes().expect("compress");
    assert_eq!(
        HostImage::from_bytes(&compressed).expect("decode lz4"),
        image
    );

    // Corruption is an error, not a panic.
    let mut corrupt = bytes.clone();
    let middle = corrupt.len() / 2;
    corrupt[middle] ^= 0xff;
    assert!(HostImage::from_bytes(&corrupt).is_err());
    assert!(HostImage::from_bytes(&bytes[..bytes.len() / 3]).is_err());

    let stdlib_bytes: usize = image.stdlib_interfaces().values().map(Vec::len).sum();
    let module_bytes: usize = image
        .packages()
        .iter()
        .map(|package| borsh::to_vec(&package.module).map_or(0, |v| v.len()))
        .sum();
    eprintln!(
        "host image: {} bytes ({} lz4); stdlib interfaces {} bytes; modules {} bytes",
        bytes.len(),
        compressed.len(),
        stdlib_bytes,
        module_bytes
    );
}

#[test]
fn new_package_links_with_stable_host_ids() {
    let (image, host_linked) = host();
    let extent = image.id_extent();
    for opt in [OptLevel::Zero, OptLevel::Two] {
        let mut req = squares_request(&image);
        req.opt = Some(opt);
        let compiled = compile_ok(&image, req);
        let program = &compiled.program;
        program.validate().expect("linked program is valid");
        assert_host_prefix(&host_linked, program, opt == OptLevel::Zero);

        // The new package is last, is the link's root, and owns exactly the
        // ids after the host's.
        assert_eq!(compiled.package.as_usize(), image.packages().len());
        assert_eq!(program.root_package, compiled.package);
        assert_eq!(compiled.origins.len(), program.packages.len());
        assert_eq!(compiled.origins.last(), Some(&PackageOrigin::New));
        let ids = compiled.new_ids();
        assert_eq!(
            ids.type_defs,
            extent.type_defs..program.type_defs.len() as u32
        );
        assert_eq!(ids.globals, extent.globals..program.globals.len() as u32);
        assert_eq!(ids.funcs, extent.funcs..program.funcs.len() as u32);
        assert_eq!(ids.files, extent.files..program.files.len() as u32);
        assert_eq!(
            ids.impl_rules,
            extent.impl_rules..program.impl_rules.len() as u32
        );

        let new_types: Vec<&str> = ids
            .type_defs
            .clone()
            .map(|id| program.type_def(TypeDefId::new(id)).1.name.as_str())
            .collect();
        for name in ["Square", "Color", "Palette"] {
            assert!(new_types.contains(&name), "{name} in {new_types:?}");
        }
        let new_globals: Vec<&str> = ids
            .globals
            .clone()
            .map(|id| program.global(GlobalId::new(id)).1.name.as_str())
            .collect();
        assert_eq!(new_globals.len(), 3, "{new_globals:?}");
        for name in ["BASE", "DERIVED", "NAMES"] {
            assert!(new_globals.contains(&name), "{name} in {new_globals:?}");
        }
        // The globals have initializers, run by the package's `$init`.
        let init = compiled.init_func().expect("the new package has an $init");
        assert!(ids.funcs.contains(&init.raw()));
        assert!(matches!(program.func(init).1.key, FuncKey::PackageInit));
        assert_eq!(program.package(compiled.package).global_init_order.len(), 3);
        assert!(program.init_order.contains(&compiled.package));

        // The implementation of the host interface is one of the new rules,
        // and it names the host's own interface id.
        let shape = type_named(program, image.root(), "Shape");
        assert_eq!(shape, type_named(&host_linked, image.root(), "Shape"));
        let square = type_named(program, compiled.package, "Square");
        let rules: Vec<_> = ids
            .impl_rules
            .clone()
            .map(|index| &program.impl_rules[index as usize].1)
            .collect();
        assert!(
            rules.iter().any(|rule| rule.interface == shape
                && matches!(&rule.for_ty_pattern,
                    baml_bcu::mir::TyTemplate::Class(class, _) if *class == square)),
            "Square implements app.Shape: {rules:#?}"
        );
        assert!(matches!(
            program.type_def(square).1.decl,
            LocalTypeDecl::Class(_)
        ));

        // The interface blob and the unit decode, and the unit's metadata
        // digest is the interface's.
        let meta = baml_bcu::BcuMeta::decode_artifact(&compiled.interface).expect("bmeta");
        let module = baml_bcu::BcuModule::decode_artifact(&compiled.bcu).expect("bcu");
        assert_eq!(module.meta_digest, meta.payload_digest());
    }
}

#[test]
fn errors_come_back_as_diagnostics() {
    let (image, _) = host();
    let packages = || vec![("app", root_ref(&image))];

    // Type error.
    let diagnostics = compile_err(
        &image,
        request(
            &[("bad.baml", "function Bad() -> int { \"wrong\" }")],
            packages(),
        ),
    );
    let error = diagnostics.iter().find(|d| d.is_error()).expect("error");
    let span = error.span.as_ref().expect("a type error has a span");
    assert_eq!(span.file, "bad.baml");
    assert!(error.details.is_some());

    // Unknown import: an alias the request does not mount, and a name the
    // mounted package does not export.
    let diagnostics = compile_err(
        &image,
        request(
            &[("bad.baml", "function F(x: missing.Thing) -> int { 1 }")],
            packages(),
        ),
    );
    assert!(diagnostics.iter().any(|d| d.span.is_some()));
    let diagnostics = compile_err(
        &image,
        request(
            &[("bad.baml", "function F(x: app.NoSuchClass) -> int { 1 }")],
            packages(),
        ),
    );
    assert!(diagnostics.iter().any(|d| d.span.is_some()));

    // Syntax error.
    let diagnostics = compile_err(&image, request(&[("bad.baml", "function {")], packages()));
    assert!(diagnostics.iter().any(|d| {
        d.is_error()
            && d.details
                .as_ref()
                .is_some_and(|details| details.phase == baml_native_compile::DiagnosticPhase::Parse)
    }));

    // Request errors.
    let diagnostics = compile_err(
        &image,
        request(
            &[("ok.baml", "function F() -> int { 1 }")],
            vec![("app", PackageRef::Host(9999))],
        ),
    );
    assert_eq!(diagnostics[0].code, "E_RUNTIME_REQUEST");
    let diagnostics = compile_err(
        &image,
        request(
            &[("ok.baml", "function F() -> int { 1 }")],
            vec![("app", PackageRef::Dynamic(7))],
        ),
    );
    assert_eq!(diagnostics[0].code, "E_RUNTIME_REQUEST");
    // A reserved alias.
    let diagnostics = compile_err(
        &image,
        request(
            &[("ok.baml", "function F() -> int { 1 }")],
            vec![("baml", root_ref(&image))],
        ),
    );
    assert_eq!(diagnostics[0].code, "E_RUNTIME_MOUNT");
}

#[test]
fn independent_and_dependent_dynamic_packages() {
    let (image, host_linked) = host();
    let extent = image.id_extent();

    let squares = compile_ok(&image, squares_request(&image));
    let circles = compile_ok(
        &image,
        request(
            &[("circles.baml", CIRCLES_BAML)],
            vec![("app", root_ref(&image))],
        ),
    );
    assert_host_prefix(&host_linked, &circles.program, false);

    // Two independent compiles number their new declarations from the same
    // point, so their link ids collide; their placements must not.
    let squares_ids = squares.new_ids();
    let circles_ids = circles.new_ids();
    assert_eq!(squares_ids.type_defs.start, extent.type_defs);
    assert_eq!(circles_ids.type_defs.start, extent.type_defs);
    assert_eq!(squares_ids.globals.start, extent.globals);
    assert_eq!(circles_ids.globals.start, extent.globals);

    // The runtime places them one after the other.
    let squares_at = RuntimeBases {
        package: extent.packages,
        type_def_base: extent.type_defs,
        global_base: extent.globals,
    };
    let circles_at = RuntimeBases {
        package: extent.packages + 1,
        type_def_base: extent.type_defs + squares_ids.type_defs.len() as u32,
        global_base: extent.globals + squares_ids.globals.len() as u32,
    };
    let squares_map = squares.id_map(&[], squares_at).expect("squares map");
    let circles_map = circles.id_map(&[], circles_at).expect("circles map");
    let squares_types: Vec<u32> = squares_ids
        .type_defs
        .clone()
        .map(|id| squares_map.type_def(TypeDefId::new(id)).raw())
        .collect();
    let circles_types: Vec<u32> = circles_ids
        .type_defs
        .clone()
        .map(|id| circles_map.type_def(TypeDefId::new(id)).raw())
        .collect();
    assert!(squares_types.iter().all(|id| !circles_types.contains(id)));
    let unit = global_named(&circles.program, circles.package, "UNIT");
    assert_eq!(
        circles_map.global(unit).raw(),
        circles_at.global_base + (unit.raw() - circles_ids.globals.start)
    );
    // Host ids map to themselves.
    let shape = type_named(&circles.program, image.root(), "Shape");
    assert_eq!(circles_map.type_def(shape), shape);
    assert_eq!(circles_map.package(image.root()), image.root().raw());
    let greeting = global_named(&circles.program, image.root(), "GREETING");
    assert_eq!(circles_map.global(greeting), greeting);
    // A placement inside the host's ids is refused.
    assert!(
        circles
            .id_map(
                &[],
                RuntimeBases {
                    package: extent.packages,
                    type_def_base: 0,
                    global_base: extent.globals,
                }
            )
            .is_err()
    );

    // A third package mounts `squares` (loaded as runtime package
    // `extent.packages`, with the placement above).
    let squares_id = extent.packages;
    let mut consumer_request = request(
        &[("consumer.baml", CONSUMER_BAML)],
        vec![
            ("squares", PackageRef::Dynamic(squares_id)),
            ("app", root_ref(&image)),
        ],
    );
    consumer_request.dynamic_packages = vec![
        squares.to_dynamic_package(squares_id),
        // Not reached by the request: ignored.
        circles.to_dynamic_package(squares_id + 1),
    ];
    let consumer = compile_ok(&image, consumer_request);
    assert_host_prefix(&host_linked, &consumer.program, false);
    let host_count = image.packages().len();
    assert_eq!(consumer.origins.len(), host_count + 2);
    assert_eq!(
        consumer.origins[host_count],
        PackageOrigin::Dynamic(squares_id)
    );
    assert_eq!(consumer.origins[host_count + 1], PackageOrigin::New);

    // `squares` has, in the consumer's link, the ids it had in its own.
    let squares_in_consumer = PackageIdx::new(host_count as u32);
    assert_eq!(consumer.ids_of(squares_in_consumer), squares_ids);
    let consumer_at = RuntimeBases {
        package: extent.packages + 2,
        type_def_base: circles_at.type_def_base + circles_ids.type_defs.len() as u32,
        global_base: circles_at.global_base + circles_ids.globals.len() as u32,
    };
    assert!(
        consumer.id_map(&[], consumer_at).is_err(),
        "squares needs a placement"
    );
    let consumer_map = consumer
        .id_map(&[(squares_id, squares_at)], consumer_at)
        .expect("consumer map");
    // A `squares` declaration maps to where the runtime put it when
    // `squares` was loaded.
    let square_here = type_named(&consumer.program, squares_in_consumer, "Square");
    let square_there = type_named(&squares.program, squares.package, "Square");
    assert_eq!(
        consumer_map.type_def(square_here),
        squares_map.type_def(square_there)
    );
    let derived_here = global_named(&consumer.program, squares_in_consumer, "DERIVED");
    let derived_there = global_named(&squares.program, squares.package, "DERIVED");
    assert_eq!(
        consumer_map.global(derived_here),
        squares_map.global(derived_there)
    );
    assert_eq!(consumer_map.package(squares_in_consumer), squares_id);
    // The consumer's own declarations land in its own placement.
    let board = type_named(&consumer.program, consumer.package, "Board");
    assert_eq!(
        consumer_map.type_def(board).raw(),
        consumer_at.type_def_base
    );
    assert_eq!(consumer_map.package(consumer.package), consumer_at.package);

    // Mounting a dynamic package without supplying it is a request error.
    let missing = compile_err(
        &image,
        request(
            &[("consumer.baml", CONSUMER_BAML)],
            vec![
                ("squares", PackageRef::Dynamic(squares_id)),
                ("app", root_ref(&image)),
            ],
        ),
    );
    assert_eq!(missing[0].code, "E_RUNTIME_REQUEST");
}

#[test]
fn stdlib_only_image_size() {
    let (image, _) = stdlib_only();
    let bytes = image.to_bytes().expect("encode");
    let compressed = image.to_compressed_bytes().expect("compress");
    report_size("stdlib-only host image", bytes.len(), compressed.len());
    // A compile against a program with no user packages but its root, at
    // each optimization level. The link and optimizer run over every package
    // of the image, so their cost is reported.
    for opt in [OptLevel::Zero, OptLevel::One, OptLevel::Two] {
        let started = std::time::Instant::now();
        let mut req = request(
            &[("a.baml", "function F() -> int { [1, 2].length() }")],
            vec![],
        );
        req.opt = Some(opt);
        let compiled = compile_ok(&image, req);
        report_time(&format!("compile at {opt:?}"), started.elapsed());
        compiled.program.validate().expect("valid");
    }
    let started = std::time::Instant::now();
    let decoded = HostImage::from_bytes(&compressed).expect("decode");
    report_time("decode lz4 host image", started.elapsed());
    assert_eq!(decoded, image);
}

#[allow(clippy::print_stderr)]
fn report_time(what: &str, elapsed: std::time::Duration) {
    eprintln!("{what}: {} ms", elapsed.as_millis());
}

#[allow(clippy::print_stderr)]
fn report_size(what: &str, raw: usize, lz4: usize) {
    eprintln!("{what}: {raw} bytes, {lz4} bytes lz4");
}

fn stdlib_only() -> (HostImage, SourceRoot) {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let app = db
        .add_source_root(SourceRootSpec::new(
            "/host/empty",
            SourceRootKind::Workspace,
        ))
        .expect("root");
    db.add_or_update_file_in(
        app,
        Path::new("/host/empty/main.baml"),
        "function main() -> int { 0 }",
    );
    let diagnostics = ProjectDiagnostics::collect(&db);
    let world = CheckedWorld::check(&diagnostics, app).expect("clean");
    (HostImage::build(&world, OptLevel::Two).expect("image"), app)
}
