//! The IDE over a package served from its interface: every feature that
//! reads a member declaration answers for an exported row exactly as for a
//! source item — completion detail, semantic tokens, hover — except
//! navigation, since a row has no span in this database by construction.

use std::path::Path;

use baml_base::SourceFile;
use baml_compiler2_hir::loc::DeclRef;
use baml_compiler2_hir_ty::extern_loc::ExternDefinition;
use baml_db::ProjectDatabase;
use text_size::TextSize;

use crate::{
    completion::{Completion, CompletionKind, completions},
    definition::definition_at,
    info::{TypeInfo, type_at},
    rename::{RenameError, rename},
    resolve::{SymbolTarget, symbol_at},
    test_support::{TestDbExt, export_blob},
    tokens::{SemanticTokenType, semantic_tokens},
    usages::usages_at,
};

const LIBRARY: &str = r#"
function free_fn(x: int) -> int throws never {
    x
}

class Widget {
    size: int

    function describe(self) -> string throws never {
        "widget"
    }
}

interface Greeter {
    function greet(self) -> string throws never {
        "hi"
    }
}
"#;

const CONSUMER: &str = r#"
function use_widget(w: app.Widget, g: app.Greeter) -> int throws never {
    let n = app.free_fn(1);
    let s = w.describe();
    let t = g.greet();
    n + w.size
}
"#;

/// A library whose rows carry what the IDE must render from rows alone: a
/// field docstring, a generic class, an impl-provided method, a free
/// function.
const ROW_LIBRARY: &str = r#"
class Widget {
    /// How wide.
    size: int
}

class Box<T> {
    value: T

    function get(self) -> T throws never {
        self.value
    }
}

interface Greeter {
    function greet(self) -> string throws never {
        "hi"
    }
}

class Tagged {
    implements Greeter {
        function greet(self) -> string throws never {
            "tagged"
        }
    }
}

function free_fn(x: int) -> int throws never {
    x
}

enum Status {
    Active
    Retired
}

interface Labeled {
    label: string

    function tag(self) -> string throws never
}

class Card {
    label: string

    implements Labeled {
        function tag(self) -> string throws never {
            self.label
        }
    }
}
"#;

/// A consumer over the enum, the interface field, and the required method.
const MEMBER_CONSUMER: &str = r#"
function pick(l: app.Labeled) -> string throws never {
    let status = app.Status.Active;
    l.tag()
}
"#;

const ROW_CONSUMER: &str = r#"
function build(n: int) -> app.Widget throws never {
    app.Widget { size: n }
}

function use_all(w: app.Widget, b: app.Box<int>, t: app.Tagged) -> int throws never {
    let n = app.free_fn(w.size);
    let s = t.greet();
    b.get() + n
}
"#;

/// A workspace with the library MOUNTED as `app` from its exported
/// interface (no source), plus one consumer file with `source`.
fn mounted(source: &str) -> (ProjectDatabase, SourceFile) {
    mounted_with(LIBRARY, source)
}

fn mounted_with(library: &str, source: &str) -> (ProjectDatabase, SourceFile) {
    let blob = export_blob("app", library);
    let mut db = ProjectDatabase::new();
    db.workspace(Path::new("/ide-mounted"));
    db.mount("app", blob);
    let file = db.file(Path::new("/ide-mounted/main.baml"), source);
    (db, file)
}

/// An offset strictly inside the first occurrence of `needle` in `source`.
fn inside(source: &str, needle: &str) -> TextSize {
    let start = source
        .find(needle)
        .unwrap_or_else(|| unreachable!("`{needle}` is in the fixture"));
    TextSize::from(u32::try_from(start + 1).expect("fixture offsets fit u32"))
}

fn offered<'a>(items: &'a [Completion], label: &str) -> &'a Completion {
    items
        .iter()
        .find(|item| item.label == label)
        .unwrap_or_else(|| {
            let labels: Vec<_> = items.iter().map(|item| item.label.as_str()).collect();
            panic!("`{label}` is offered; got {labels:?}")
        })
}

#[test]
fn completion_on_a_mounted_class_value_renders_its_members() {
    let source = "function f(w: app.Widget) -> int throws never {\n    w.\n}\n";
    let (db, file) = mounted(source);
    let offset = TextSize::from(u32::try_from(source.find("w.").unwrap() + 2).unwrap());
    let items = completions(&db, file, offset);

    let describe = offered(&items, "describe");
    assert!(
        matches!(describe.kind, CompletionKind::Method),
        "a row method completes as a method"
    );
    let detail = describe.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains("-> string") && !detail.contains("self"),
        "an instance completion renders the row's signature with `self` hidden: {detail:?}"
    );

    let size = offered(&items, "size");
    assert!(matches!(size.kind, CompletionKind::Field));
    assert_eq!(
        size.detail.as_deref(),
        Some("int"),
        "a row field completes with its type"
    );
}

#[test]
fn completion_on_a_mounted_interface_value_renders_its_default_method() {
    let source = "function f(g: app.Greeter) -> int throws never {\n    g.\n}\n";
    let (db, file) = mounted(source);
    let offset = TextSize::from(u32::try_from(source.find("g.").unwrap() + 2).unwrap());
    let items = completions(&db, file, offset);

    let greet = offered(&items, "greet");
    assert!(matches!(greet.kind, CompletionKind::Method));
    let detail = greet.detail.as_deref().unwrap_or_default();
    assert!(
        detail.contains("-> string"),
        "an interface row's default method renders its signature: {detail:?}"
    );
}

#[test]
fn semantic_tokens_classify_mounted_members_by_dispatch_mode() {
    let (db, file) = mounted(CONSUMER);
    let tokens = semantic_tokens(&db, file);
    let token_type = |needle: &str| {
        let offset = inside(CONSUMER, needle);
        tokens
            .iter()
            .find(|token| token.range.contains(offset))
            .unwrap_or_else(|| unreachable!("`{needle}` is tokenized"))
            .token_type
    };
    assert_eq!(token_type("free_fn"), SemanticTokenType::Function);
    assert_eq!(token_type("describe"), SemanticTokenType::Method);
    assert_eq!(token_type("greet"), SemanticTokenType::Method);
    assert_eq!(token_type("size"), SemanticTokenType::Property);
}

#[test]
fn goto_definition_on_a_mounted_member_navigates_nowhere() {
    // Pins the deliberate rule: a row has no `SourceFile` and no span in
    // this database, so there is nothing to navigate to.
    let (db, file) = mounted(CONSUMER);
    for needle in ["describe", "greet", "size"] {
        assert!(
            definition_at(&db, file, inside(CONSUMER, needle)).is_none(),
            "`{needle}` has no definition site in this database"
        );
    }
    // Positive control: the rule is about rows, not about this database —
    // a source symbol in the same file still navigates.
    assert!(
        definition_at(&db, file, inside(CONSUMER, "use_widget")).is_some(),
        "the consumer's own function has a definition site"
    );
}

#[test]
fn hover_on_a_mounted_method_renders_its_signature() {
    let (db, file) = mounted(CONSUMER);
    let Some(TypeInfo::Symbol {
        declaration,
        owner,
        docstring,
    }) = type_at(&db, file, inside(CONSUMER, "describe"))
    else {
        panic!("a mounted method hovers as a symbol");
    };
    assert!(
        declaration.contains("describe") && declaration.contains("-> string"),
        "the row's signature: {declaration:?}"
    );
    assert!(
        owner
            .as_deref()
            .is_some_and(|owner| owner.contains("Widget")),
        "the owning class: {owner:?}"
    );
    assert_eq!(docstring, None, "callable rows carry no docstrings");
}

#[test]
fn completion_on_a_mounted_field_carries_its_docstring() {
    let source = "function f(w: app.Widget) -> int throws never {\n    w.\n}\n";
    let (db, file) = mounted_with(ROW_LIBRARY, source);
    let offset = TextSize::from(u32::try_from(source.find("w.").unwrap() + 2).unwrap());
    let items = completions(&db, file, offset);
    let size = offered(&items, "size");
    assert_eq!(
        size.documentation.as_deref(),
        Some("How wide."),
        "a field row carries its declaration's docstring"
    );
}

/// Hover owners render the same shape in both lanes: a class method under
/// the class's own type, an impl-provided method under the implementor.
#[test]
fn hover_owner_of_a_mounted_method_matches_the_source_lane() {
    let (db, file) = mounted_with(ROW_LIBRARY, ROW_CONSUMER);
    let owner_of = |needle: &str| match type_at(&db, file, inside(ROW_CONSUMER, needle)) {
        Some(TypeInfo::Symbol { owner, .. }) => owner,
        other => panic!("`{needle}` hovers as a symbol, got {other:?}"),
    };
    assert_eq!(owner_of("get()").as_deref(), Some("app.Box<T>"));
    assert_eq!(owner_of("greet()").as_deref(), Some("app.Tagged"));
}

/// A served package's free function and type names are symbols — each the
/// row's defining identity — with hover and references, no definition site,
/// and no rename: there is no source to rewrite.
#[test]
fn served_items_are_symbols_with_rows_and_no_location() {
    let (db, file) = mounted_with(ROW_LIBRARY, ROW_CONSUMER);
    let free_fn = inside(ROW_CONSUMER, "free_fn");
    // The return annotation `-> app.Widget throws never`: a type name in a
    // position no expression claims.
    let widget = inside(ROW_CONSUMER, "Widget throws");
    assert!(matches!(
        symbol_at(&db, file, free_fn),
        Some(SymbolTarget::Item(DeclRef::External(
            ExternDefinition::Function(_)
        )))
    ));
    assert!(matches!(
        symbol_at(&db, file, widget),
        Some(SymbolTarget::Item(DeclRef::External(
            ExternDefinition::Class(_)
        )))
    ));

    assert!(definition_at(&db, file, free_fn).is_none());
    assert!(definition_at(&db, file, widget).is_none());

    let Some(TypeInfo::Function {
        name,
        params,
        return_type,
        owner,
        ..
    }) = type_at(&db, file, free_fn)
    else {
        panic!("a served free function hovers as a function");
    };
    assert_eq!(name, "free_fn");
    assert_eq!(params.len(), 1);
    assert_eq!(params[0].ty, "int");
    assert_eq!(return_type.as_deref(), Some("int"));
    assert_eq!(owner.as_deref(), Some("app"));
    let Some(TypeInfo::Class {
        name,
        fields,
        canonical_fqn,
        ..
    }) = type_at(&db, file, widget)
    else {
        panic!("a served class hovers as a class");
    };
    assert_eq!(name, "Widget");
    assert_eq!(fields, vec![("size".to_string(), "int".to_string())]);
    assert_eq!(canonical_fqn, "app.Widget");

    // Every spelling of the row in the consumer is a reference: the call
    // `app.free_fn(..)`; the class in a return annotation, a constructor,
    // and a parameter annotation.
    assert_eq!(usages_at(&db, file, free_fn).len(), 1);
    assert_eq!(usages_at(&db, file, widget).len(), 3);

    assert!(matches!(
        rename(&db, file, free_fn, "renamed"),
        Err(RenameError::NotInWorkspace { .. })
    ));
}

/// A constructor key of a served class is the same field every member
/// access resolves to — the exported row's — so references on the field
/// find the key too.
#[test]
fn constructor_key_of_a_mounted_class_shares_the_field_identity() {
    let (db, file) = mounted_with(ROW_LIBRARY, ROW_CONSUMER);
    let key = inside(ROW_CONSUMER, "size: n");
    assert!(
        matches!(
            symbol_at(&db, file, key),
            Some(SymbolTarget::Field {
                class: DeclRef::External(_),
                field_index: 0,
            })
        ),
        "the key resolves to the exported row's field"
    );
    let usages = usages_at(&db, file, inside(ROW_CONSUMER, "size)"));
    assert!(
        usages.iter().any(|location| location.range.contains(key)),
        "references on the field include the constructor key: {usages:?}"
    );
}

#[test]
fn hover_on_a_mounted_field_renders_its_type() {
    let (db, file) = mounted(CONSUMER);
    let Some(TypeInfo::LocalVar {
        name, ty, owner, ..
    }) = type_at(&db, file, inside(CONSUMER, "size"))
    else {
        panic!("a mounted field hovers as a field");
    };
    assert_eq!(name, "size");
    assert_eq!(ty, "int");
    assert!(
        owner
            .as_deref()
            .is_some_and(|owner| owner.contains("Widget")),
        "the owning class: {owner:?}"
    );
}

/// A mounted member cannot be renamed: its declaration lives in a row, not
/// in a workspace file the server can rewrite.
#[test]
fn rename_on_a_mounted_member_is_refused_as_outside_the_workspace() {
    let (db, file) = mounted(CONSUMER);
    for needle in ["describe", "greet", "size"] {
        assert!(
            matches!(
                rename(&db, file, inside(CONSUMER, needle), "renamed"),
                Err(RenameError::NotInWorkspace { .. })
            ),
            "`{needle}` is a row member"
        );
    }
}

/// Renaming a workspace item checks the result in a copy of the project, which
/// has to hold the mounted package too.
#[test]
fn a_workspace_item_that_uses_a_mounted_package_can_be_renamed() {
    let (db, file) = mounted(CONSUMER);
    let rename_to = |name| rename(&db, file, inside(CONSUMER, "use_widget"), name);
    assert!(rename_to("renamed").is_ok());
    assert!(rename_to("app").is_err(), "it would hide the package");
}

/// Two packages can declare at the same place in files with the same path.
#[test]
fn a_rename_to_a_package_with_a_same_placed_declaration_is_refused() {
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let library = db.workspace(Path::new("lib"));
    db.file("lib/main.baml", "type A=int\nfunction f() -> int { 2 }");
    let app = db
        .add_source_root(baml_db::SourceRootSpec::new(
            Path::new("app"),
            baml_base::SourceRootKind::Workspace,
        ))
        .expect("a second root");
    let name = baml_base::Name::new("dep");
    db.add_dependency(
        app,
        baml_base::Dependency {
            name,
            root: library,
        },
    )
    .expect("two roots");
    let source = "class Foo { function f() -> int { 1 } }\nfunction g() -> int { dep.f() }";
    let file = db.file("app/main.baml", source);
    let got = rename(&db, file, inside(source, "Foo"), "dep");
    assert!(got.is_err(), "{got:?}");
}

/// Rows the earlier tests never touched: an enum variant, an interface
/// field, and a REQUIRED (bodyless) method.
#[test]
fn mounted_enum_variants_interface_fields_and_required_methods_render_from_rows() {
    let (db, file) = mounted_with(ROW_LIBRARY, MEMBER_CONSUMER);
    let Some(TypeInfo::Symbol {
        declaration, owner, ..
    }) = type_at(&db, file, inside(MEMBER_CONSUMER, "Active"))
    else {
        panic!("a mounted enum variant hovers as a symbol");
    };
    assert_eq!(declaration, "Active: Status");
    assert_eq!(owner.as_deref(), Some("app.Status"));

    let source = "function f(l: app.Labeled) -> int throws never {\n    l.\n}\n";
    let (db, file) = mounted_with(ROW_LIBRARY, source);
    let offset = TextSize::from(u32::try_from(source.find("l.").unwrap() + 2).unwrap());
    let items = completions(&db, file, offset);
    let label = offered(&items, "label");
    assert!(matches!(label.kind, CompletionKind::Field));
    let tag = offered(&items, "tag");
    assert!(matches!(tag.kind, CompletionKind::Method));
    assert!(
        tag.detail
            .as_deref()
            .is_some_and(|d| d.contains("-> string")),
        "a required method completes with its signature: {:?}",
        tag.detail
    );
}

/// The `with_types` shape mounted statically: a view that re-exports the
/// library's class under its own name. A consumer reaching the class only
/// as `view.Twin` resolves, hovers, and navigates it as the DEFINING row —
/// the library's — never as a declaration of the view.
#[test]
fn a_class_reached_through_a_re_exporting_view_reads_as_the_defining_row() {
    use baml_base::Name;
    use baml_compiler2_hir_ty::package_interface::{
        BcuMeta, FunctionThrowSets, PackageInterface, ReExport, interface_digest,
    };
    use baml_type::{
        WireName,
        wire::{DepSlot, Dependencies},
    };

    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(Path::new("/ide-view"));
    let lib = db.mount("app", export_blob("app", LIBRARY));
    // The view's one edge, `app`, is its one direct entry: `Twin` names
    // `app.Widget` by that slot.
    let twin = ReExport::Type(WireName::qualified(
        DepSlot::of_dependency_index(0),
        Vec::new(),
        Name::new("Widget"),
    ));
    let rows = PackageInterface::<WireName> {
        types: std::iter::empty().collect(),
        functions: std::iter::empty().collect(),
        values: std::iter::empty().collect(),
        throw_sets: FunctionThrowSets::default(),
        namespaces: [Vec::new()].into_iter().collect(),
        impls: Vec::new(),
        reexports: [(
            Vec::new(),
            [(Name::new("Twin"), twin)].into_iter().collect(),
        )]
        .into_iter()
        .collect(),
    };
    let blob = baml_artifact::encode(
        baml_artifact::ArtifactKind::PackageInterface,
        &BcuMeta {
            claimed: baml_base::ClaimedIdentity::default(),
            compiler_version: baml_compiler2_hir_ty::package_interface::COMPILER_VERSION.to_owned(),
            dependencies: {
                let mut table = Dependencies::default();
                table.add_direct(Name::new("app"), interface_digest(&db, lib));
                table
            },
            rows,
            inline_mir: baml_compiler2_hir_ty::package_interface::InlineMirSection::default(),
            quote_files: Vec::new(),
        },
    )
    .expect("the view's interface serializes");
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
        .expect("the view mounts");
    db.add_dependency(
        workspace,
        baml_base::Dependency {
            name: Name::new("view"),
            root: view,
        },
    )
    .expect("the workspace reaches the view");

    let source = "function f(w: view.Twin) -> int throws never {\n    w.size\n}\n";
    let file = db.file(Path::new("/ide-view/main.baml"), source);
    let twin = inside(source, "Twin");
    let size = inside(source, "size");

    assert!(matches!(
        symbol_at(&db, file, twin),
        Some(SymbolTarget::Item(DeclRef::External(
            ExternDefinition::Class(_)
        )))
    ));
    let Some(TypeInfo::Class { name, fields, .. }) = type_at(&db, file, twin) else {
        panic!("a re-exported class hovers as a class");
    };
    assert_eq!(name, "Widget", "the defining row, not the view's spelling");
    assert_eq!(fields, vec![("size".to_string(), "int".to_string())]);
    assert!(definition_at(&db, file, twin).is_none());
    assert!(
        type_at(&db, file, size).is_some(),
        "a field read through the view resolves to the row's field"
    );
}

/// A type qualifier offers what the type declares and what its impls
/// provide, whether the package is mounted or present as source.
#[test]
fn completion_on_a_mounted_type_offers_its_members() {
    let library = r#"
interface Named {
    label: string

    function title(self) -> string throws never

    function make() -> int throws never {
        1
    }
}

class Widget {
    size: int
    label: string

    function build(size: int) -> int throws never {
        size
    }

    function describe(self) -> string throws never {
        "widget"
    }

    implements Named {
        function title(self) -> string throws never {
            "t"
        }
    }
}

enum Status {
    Active
    Retired
}

type Alias = Widget
"#;
    let offered_after = |mounted: bool, qualifier: &str, value: bool| {
        let source = if value {
            format!("function f(w: app.Widget) -> int throws never {{\n    {qualifier}\n}}\n")
        } else {
            format!("function f() -> int throws never {{\n    {qualifier}\n}}\n")
        };
        let (db, file) = if mounted {
            mounted_with(library, &source)
        } else {
            let mut db = ProjectDatabase::new();
            db.workspace(Path::new("/ide-mounted"));
            db.dependency("app");
            db.file("<builtin>/app/lib.baml", library);
            let file = db.file(Path::new("/ide-mounted/main.baml"), &source);
            (db, file)
        };
        let end = source.find(qualifier).unwrap() + qualifier.len();
        let mut labels: Vec<String> = completions(
            &db,
            file,
            TextSize::from(u32::try_from(end).expect("fixture offsets fit u32")),
        )
        .into_iter()
        .map(|item| item.label)
        .collect();
        labels.sort();
        labels
    };
    for (qualifier, value, expected) in [
        (
            "app.Widget.",
            false,
            ["build", "describe", "title", "make"].as_slice(),
        ),
        ("app.Status.", false, &["Active", "Retired"]),
        ("app.Named.", false, &["title", "make"]),
        ("w.", true, &["describe", "size", "label", "title"]),
    ] {
        let source = offered_after(false, qualifier, value);
        let mounted = offered_after(true, qualifier, value);
        assert_eq!(source, mounted, "{qualifier}");
        for name in expected {
            assert!(
                mounted.iter().any(|label| label == name),
                "`{qualifier}` offers `{name}`: {mounted:?}"
            );
        }
    }
}

/// The same for the standard library, whose carriers a builtin's own name
/// qualifies.
#[test]
fn completion_on_a_precompiled_stdlib_type_offers_its_members() {
    let interfaces = {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        baml_db::stdlib_prefix::stdlib_interfaces(&db)
    };
    let offered_after = |precompiled: bool, qualifier: &str| {
        let source = format!("function f() -> int throws never {{\n    {qualifier}\n}}\n");
        let mut db = ProjectDatabase::new();
        if precompiled {
            db.ensure_precompiled_stdlib(&interfaces);
            db.add_source_root(baml_db::SourceRootSpec::new(
                "/ide-mounted",
                baml_base::SourceRootKind::Workspace,
            ))
            .expect("a workspace root");
        } else {
            db.workspace(Path::new("/ide-mounted"));
        }
        let file = db.file(Path::new("/ide-mounted/main.baml"), &source);
        let end = source.find(qualifier).unwrap() + qualifier.len();
        let mut labels: Vec<String> = completions(
            &db,
            file,
            TextSize::from(u32::try_from(end).expect("fixture offsets fit u32")),
        )
        .into_iter()
        .map(|item| item.label)
        .collect();
        labels.sort();
        labels
    };
    for (qualifier, expected) in [
        ("int.", "parse"),
        ("image.", "from_url"),
        ("baml.Set.", "new"),
        ("baml.ops.Compare.", "cmp"),
    ] {
        let source = offered_after(false, qualifier);
        let precompiled = offered_after(true, qualifier);
        assert_eq!(source, precompiled, "{qualifier}");
        assert!(
            precompiled.iter().any(|label| label == expected),
            "`{qualifier}` offers `{expected}`: {precompiled:?}"
        );
    }
}

/// An implementation's export lists the methods it inherits, whether the
/// interface's package is source or precompiled. Only the inherited method's
/// `source` differs: a precompiled package has none.
#[test]
fn an_implementation_export_lists_defaults_inherited_from_a_mounted_interface() {
    let library = r#"
interface Named {
    function name(self) -> string throws never
}
interface Greeter<T> {
    function id(self) -> T throws never
    /// Says hello.
    function greet<N extends Named>(self, to: N, loud: bool = false) -> T[] throws string {
        if (loud) { throw to.name() };
        [self.id()]
    }
    function own(self) -> int throws never { 1 }
}
"#;
    let consumer = r#"
class C {
    implements app.Greeter<int> {
        function id(self) -> int throws never { 1 }
        function own(self) -> int throws never { 2 }
    }
}
"#;
    let methods = |db: &ProjectDatabase, file: SourceFile| {
        let root = baml_compiler2_hir::file_package::file_package(db, file).root;
        let export = serde_json::to_value(crate::export_package(db, root, root))
            .expect("the export serializes");
        export["impls"][0]["methods"]
            .as_array()
            .expect("the implementation lists its methods")
            .clone()
    };

    let mut db = ProjectDatabase::new();
    let workspace = db.workspace(Path::new("/ide-mounted"));
    let app = db
        .add_source_root(baml_db::SourceRootSpec::new(
            "/app",
            baml_db::SourceRootKind::Dependency,
        ))
        .expect("a dependency root");
    db.add_dependency(
        workspace,
        baml_base::Dependency {
            name: baml_base::Name::new("app"),
            root: app,
        },
    )
    .expect("the workspace depends on it as `app`");
    db.file(Path::new("/app/lib.baml"), library);
    let file = db.file(Path::new("/ide-mounted/main.baml"), consumer);
    let mut from_source = methods(&db, file);

    let (db, file) = mounted_with(library, consumer);
    let from_mounted = methods(&db, file);

    let names: Vec<_> = from_mounted.iter().map(|m| m["name"].clone()).collect();
    assert_eq!(names, ["greet", "id", "own"]);
    let greet = &from_mounted[0];
    assert_eq!(greet["from_default"], true);
    assert_eq!(greet["declared_by"], "M:app.Greeter.greet");
    assert_eq!(greet["docstring"], "Says hello.");
    assert!(greet.get("source").is_none(), "{greet:#}");

    from_source[0]
        .as_object_mut()
        .expect("a method is an object")
        .remove("source")
        .expect("a source default has a location");
    assert_eq!(from_source, from_mounted);
}
