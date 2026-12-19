use baml_base::{Name, SourceFile};
use baml_compiler2_hir::{
    item_data::{self, MethodOwner},
    loc::{ClassLoc, DeclRef, ImplLoc, InterfaceLoc},
};
use baml_compiler2_hir_ty::extern_loc::{
    extern_class_row, extern_function_row, extern_interface_row,
};
use text_size::TextSize;

use crate::{
    resolve::{Location, SymbolTarget, symbol_at, target_definition},
    syntax::find_token_at_offset,
    usages::usages_of,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameError {
    NotASymbol,
    NotInWorkspace { name: String },
    IncompleteReferences { kind: &'static str },
    ImplicitInterfaceField {
        interface: String,
        field: String,
    },
    InvalidName { name: String },
    SpanMismatch,
}

impl std::fmt::Display for RenameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotASymbol => f.write_str("there is no renameable symbol here"),
            Self::NotInWorkspace { name } => write!(
                f,
                "`{name}` is declared outside this project; \
                 standard-library and dependency sources are read-only"
            ),
            Self::IncompleteReferences { kind } => write!(
                f,
                "renaming {kind} is not supported yet: this server cannot yet \
                 find every reference to one, and a partial rename would \
                 leave your code broken"
            ),
            Self::ImplicitInterfaceField { interface, field } => write!(
                f,
                "`{field}` satisfies field `{field}` of interface `{interface}` by \
                 spelling alone; write `{field} as {field}` in the `implements \
                 {interface}` block first, then rename"
            ),
            Self::InvalidName { name } => {
                write!(f, "`{name}` is not a valid BAML identifier")
            }
            Self::SpanMismatch => f.write_str(
                "internal error: the reference search returned a span that does \
                 not spell the name being renamed; no edit was made",
            ),
        }
    }
}

pub fn prepare_rename(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Result<Location, RenameError> {
    renameable(db, file, offset).map(|target| target.cursor)
}

pub fn rename(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    new_name: &str,
) -> Result<Vec<Location>, RenameError> {
    let target = renameable(db, file, offset)?;
    if !baml_compiler_diagnostics::runtime_type::is_baml_identifier(new_name) {
        return Err(RenameError::InvalidName {
            name: new_name.to_string(),
        });
    }

    let mut spans: Vec<Location> = target.declarations;
    for symbol in target.symbols {
        for reference in usages_of(db, file, symbol) {
            if !spans.contains(&reference) {
                spans.push(reference);
            }
        }
    }

    if !spans
        .iter()
        .all(|span| span_text(db, span) == Some(target.name.as_str()))
    {
        return Err(RenameError::SpanMismatch);
    }
    Ok(spans)
}

struct Renameable<'db> {
    cursor: Location,
    name: String,
    declarations: Vec<Location>,
    symbols: Vec<SymbolTarget<'db>>,
}

fn renameable(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Result<Renameable<'_>, RenameError> {
    let target = symbol_at(db, file, offset).ok_or(RenameError::NotASymbol)?;

    let token = find_token_at_offset(db, file, offset).ok_or(RenameError::NotASymbol)?;
    if !token.is_ident() {
        return Err(RenameError::NotASymbol);
    }
    let cursor = Location {
        file,
        range: token.range(),
    };
    let name = token.text().to_string();

    if let SymbolTarget::Item(DeclRef::External(_)) = target {
        return Err(RenameError::NotInWorkspace { name });
    }

    let group = rename_group(db, file, target)?;
    let cursor_declaration = target_definition(db, target).ok_or(RenameError::NotASymbol)?;
    debug_assert!(
        group.symbols.contains(&target),
        "a rename group always contains the symbol it was built for; \
         without it the edit renames everything EXCEPT what the cursor points at"
    );

    let mut declarations: Vec<Location> = Vec::new();
    for declaration in group
        .symbols
        .iter()
        .filter_map(|&symbol| target_definition(db, symbol))
        .chain(group.extra_declarations)
    {
        if declaration.file.source_root(db).kind(db) != baml_base::SourceRootKind::Workspace {
            return Err(RenameError::NotInWorkspace { name });
        }
        if !declarations.contains(&declaration) {
            declarations.push(declaration);
        }
    }
    debug_assert!(
        declarations.contains(&cursor_declaration),
        "the cursor's own declaration is always in the edit"
    );

    Ok(Renameable {
        cursor,
        name,
        declarations,
        symbols: group.symbols,
    })
}

struct RenameGroup<'db> {
    symbols: Vec<SymbolTarget<'db>>,
    extra_declarations: Vec<Location>,
}

impl<'db> RenameGroup<'db> {
    fn solo(target: SymbolTarget<'db>) -> Self {
        RenameGroup {
            symbols: vec![target],
            extra_declarations: Vec::new(),
        }
    }
}

fn rename_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    target: SymbolTarget<'db>,
) -> Result<RenameGroup<'db>, RenameError> {
    match target {
        SymbolTarget::Item(_) | SymbolTarget::Local { .. } => Ok(RenameGroup::solo(target)),
        SymbolTarget::Variant { .. } => Err(RenameError::IncompleteReferences {
            kind: "an enum variant",
        }),
        SymbolTarget::AssociatedType { .. } => Err(RenameError::IncompleteReferences {
            kind: "an associated type",
        }),
        SymbolTarget::Method {
            func: DeclRef::Source(func),
        } => match item_data::method_owner(db, func) {
            None | Some(MethodOwner::Class(_)) => Ok(RenameGroup::solo(target)),
            Some(MethodOwner::Interface(iface)) => {
                let name = &item_data::function_data(db, func).name;
                Ok(interface_method_group(db, anchor, iface, name))
            }
            Some(MethodOwner::Impl(block)) => {
                let iface =
                    block_interface(db, block).ok_or(RenameError::IncompleteReferences {
                        kind: "a method of an `implements` block whose interface does not resolve",
                    })?;
                let name = &item_data::function_data(db, func).name;
                Ok(interface_method_group(db, anchor, iface, name))
            }
        },
        SymbolTarget::Field {
            class: DeclRef::Source(class),
            field_index,
        } => class_field_group(db, class, field_index),
        SymbolTarget::InterfaceField {
            iface: DeclRef::Source(iface),
            field_index,
        } => interface_field_group(db, anchor, iface, field_index),
        SymbolTarget::Method {
            func: DeclRef::External(func),
        } => Err(RenameError::NotInWorkspace {
            name: extern_function_row(db, func).name.to_string(),
        }),
        SymbolTarget::Field {
            class: DeclRef::External(class),
            field_index,
        } => Err(RenameError::NotInWorkspace {
            name: extern_class_row(db, class)
                .body
                .fields()
                .get(field_index)
                .map(|(name, ..)| name.to_string())
                .ok_or(RenameError::NotASymbol)?,
        }),
        SymbolTarget::InterfaceField {
            iface: DeclRef::External(iface),
            field_index,
        } => Err(RenameError::NotInWorkspace {
            name: extern_interface_row(db, iface)
                .fields
                .get(field_index)
                .map(|(name, ..)| name.to_string())
                .ok_or(RenameError::NotASymbol)?,
        }),
    }
}

fn interface_method_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    iface: InterfaceLoc<'db>,
    name: &Name,
) -> RenameGroup<'db> {
    let mut symbols: Vec<SymbolTarget<'db>> = item_data::interface_data(db, iface)
        .methods
        .iter()
        .filter(|&&func| item_data::function_data(db, func).name == *name)
        .map(|&func| SymbolTarget::Method {
            func: DeclRef::Source(func),
        })
        .collect();
    for block in impls_of(db, anchor, iface) {
        symbols.extend(
            item_data::impl_block_data(db, block)
                .methods
                .iter()
                .filter(|&&func| item_data::function_data(db, func).name == *name)
                .map(|&func| SymbolTarget::Method {
                    func: DeclRef::Source(func),
                }),
        );
    }
    RenameGroup {
        symbols,
        extra_declarations: Vec::new(),
    }
}

fn interface_field_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    iface: InterfaceLoc<'db>,
    field_index: usize,
) -> Result<RenameGroup<'db>, RenameError> {
    let iface_data = item_data::interface_data(db, iface);
    let name = iface_data
        .fields
        .get(field_index)
        .map(|field| field.name.clone())
        .ok_or(RenameError::NotASymbol)?;

    let mut extra_declarations = Vec::new();
    for block in impls_of(db, anchor, iface) {
        let data = item_data::impl_block_data(db, block);
        let source_map = item_data::impl_block_source_map(db, block);
        let mut linked = false;
        for (index, link) in data.field_links.iter().enumerate() {
            if link.interface_field != name {
                continue;
            }
            linked = true;
            if let Some(spans) = source_map.field_links.get(index) {
                extra_declarations.push(Location {
                    file: block.file(db),
                    range: spans.interface_field_span,
                });
            }
        }
        if linked {
            continue;
        }
        let satisfied_by_spelling =
            item_data::impl_enclosing_class(db, block).is_some_and(|class| {
                item_data::class_data(db, class)
                    .fields
                    .iter()
                    .any(|field| field.name == name)
            });
        if satisfied_by_spelling {
            return Err(RenameError::ImplicitInterfaceField {
                interface: iface_data.name.to_string(),
                field: name.to_string(),
            });
        }
    }
    Ok(RenameGroup {
        symbols: vec![SymbolTarget::InterfaceField {
            iface: DeclRef::Source(iface),
            field_index,
        }],
        extra_declarations,
    })
}

fn class_field_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
    field_index: usize,
) -> Result<RenameGroup<'db>, RenameError> {
    let name = item_data::class_data(db, class)
        .fields
        .get(field_index)
        .map(|field| field.name.clone())
        .ok_or(RenameError::NotASymbol)?;

    let mut extra_declarations = Vec::new();
    for block in class_impls(db, class) {
        let data = item_data::impl_block_data(db, block);
        let source_map = item_data::impl_block_source_map(db, block);
        let mut linked = false;
        for (index, link) in data.field_links.iter().enumerate() {
            if link.class_field != name {
                continue;
            }
            linked = true;
            if let Some(spans) = source_map.field_links.get(index) {
                extra_declarations.push(Location {
                    file: block.file(db),
                    range: spans.class_field_span,
                });
            }
        }
        if linked {
            continue;
        }
        let Some(iface) = block_interface(db, block) else {
            continue;
        };
        let iface_data = item_data::interface_data(db, iface);
        if iface_data.fields.iter().any(|field| field.name == name) {
            return Err(RenameError::ImplicitInterfaceField {
                interface: iface_data.name.to_string(),
                field: name.to_string(),
            });
        }
    }
    Ok(RenameGroup {
        symbols: vec![SymbolTarget::Field {
            class: DeclRef::Source(class),
            field_index,
        }],
        extra_declarations,
    })
}

fn class_impls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<ImplLoc<'db>> {
    item_data::file_impls(db, class.file(db))
        .iter()
        .copied()
        .filter(|&block| item_data::impl_enclosing_class(db, block) == Some(class))
        .collect()
}

fn block_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> Option<InterfaceLoc<'db>> {
    baml_compiler2_hir_ty::interfaces::impl_data(db, block)
        .as_ref()
        .ok()
        .map(|data| data.interface)
}

fn impls_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    iface: InterfaceLoc<'db>,
) -> Vec<ImplLoc<'db>> {
    let mut viewers: Vec<baml_base::SourceRoot> =
        baml_compiler2_hir::package::workspace_roots(db).clone();
    let anchor_root = anchor.source_root(db);
    if !viewers.contains(&anchor_root) {
        viewers.push(anchor_root);
    }

    let mut blocks = Vec::new();
    for viewer in viewers {
        for &block in baml_compiler2_hir_ty::impls::impls_naming_interface(db, viewer, iface) {
            if !blocks.contains(&block) {
                blocks.push(block);
            }
        }
    }
    blocks
}

fn span_text<'db>(db: &'db dyn baml_compiler2_hir::Db, span: &Location) -> Option<&'db str> {
    span.file
        .text(db)
        .get(std::ops::Range::<usize>::from(span.range))
}

#[cfg(test)]
mod tests {
    use super::{RenameError, prepare_rename, rename};
    use crate::test_support::{CursorTest, TestDbExt};

    const FIXTURE: &str = r#"enum Status {
    Active
    Done
}

class Box<T> {
    item: T
    tag: Status

    function get(self) -> T throws never { self.item }
}

interface Shows {
    function show(self) -> string throws never
}

implement Shows for Box<int> {
    function show(self) -> string throws never { "b" }
}

function make(tag: Status) -> Box<int> throws never {
    Box { item: 1, tag: tag }
}

function use_it(b: Box<int>, s: Status) -> string throws never {
    let inner: Box<int> = b;
    let g = inner.get();
    let t = inner.tag;
    let a = Status.Active;
    inner.show()
}
"#;

    fn at(marker: &str, name: &str) -> CursorTest {
        let start = FIXTURE
            .find(marker)
            .unwrap_or_else(|| unreachable!("fixture contains {marker:?}"));
        let name_at = FIXTURE[start..]
            .find(name)
            .unwrap_or_else(|| unreachable!("{marker:?} is followed by {name:?}"))
            + start;
        CursorTest::new(&format!(
            "{}<[CURSOR]{}",
            &FIXTURE[..name_at],
            &FIXTURE[name_at..]
        ))
    }

    fn spans(test: &CursorTest, new_name: &str) -> Result<Vec<String>, RenameError> {
        rename(&test.db, test.cursor.file, test.cursor.offset, new_name).map(|spans| {
            spans
                .iter()
                .map(|span| test.format_file_range(span.file, span.range))
                .collect()
        })
    }

    #[test]
    fn every_edited_span_spells_the_name_being_replaced() {
        for (marker, name) in [
            ("enum Status", "Status"),
            ("class Box<T>", "Box"),
            ("\n    item: T", "item"),
            ("function get(self)", "get"),
            ("interface Shows", "Shows"),
            ("function make(tag", "make"),
            ("let inner: Box<int>", "inner"),
            ("function use_it(b:", "b"),
            ("let g = inner.get", "g"),
        ] {
            let test = at(marker, name);
            let edits = rename(&test.db, test.cursor.file, test.cursor.offset, "renamed")
                .unwrap_or_else(|error| unreachable!("`{name}` is renameable: {error}"));
            assert!(!edits.is_empty(), "`{name}` has at least its declaration");
            let text = test.cursor.file.text(&test.db);
            for edit in &edits {
                assert_eq!(
                    &text[edit.range], name,
                    "a rename of `{name}` would have rewritten other source"
                );
            }
        }
    }

    #[test]
    fn an_item_rename_covers_its_declaration_and_every_use() {
        let test = at("enum Status", "Status");
        let edits = spans(&test, "State").expect("an enum is renameable");
        assert_eq!(
            edits,
            vec![
                "test.baml:1:6",
                "test.baml:8:10",
                "test.baml:21:20",
                "test.baml:25:33",
                "test.baml:29:13",
            ],
            "got {edits:?}"
        );
    }

    #[test]
    fn a_member_rename_adds_the_declaration_the_search_leaves_out() {
        let test = at("\n    item: T", "item");
        let edits = spans(&test, "value").expect("a class field is renameable");
        assert!(
            edits.contains(&"test.baml:7:5".to_string()),
            "the field's own declaration is edited: {edits:?}"
        );
        assert!(
            edits.contains(&"test.baml:10:49".to_string())
                && edits.contains(&"test.baml:22:11".to_string()),
            "`self.item` and the constructor key are edited: {edits:?}"
        );
    }

    #[test]
    fn a_local_rename_stays_inside_its_function() {
        let test = at("let inner: Box<int>", "inner");
        let edits = spans(&test, "boxed").expect("a local is renameable");
        assert_eq!(edits.len(), 4, "declaration plus three uses: {edits:?}");
    }

    #[test]
    fn kinds_whose_references_are_incomplete_are_refused() {
        let test = at("\n    Active", "Active");
        assert_eq!(
            rename(&test.db, test.cursor.file, test.cursor.offset, "other"),
            Err(RenameError::IncompleteReferences {
                kind: "an enum variant"
            })
        );
        assert!(prepare_rename(&test.db, test.cursor.file, test.cursor.offset).is_err());

        let assoc = CursorTest::new(
            r#"interface Holds {
    type <[CURSOR]Item
    function get(self) -> Self.Item throws never
}
"#,
        );
        assert_eq!(
            rename(&assoc.db, assoc.cursor.file, assoc.cursor.offset, "Elem"),
            Err(RenameError::IncompleteReferences {
                kind: "an associated type"
            })
        );
    }

    #[test]
    fn an_interface_method_renames_with_every_implementation() {
        const SRC: &str = r#"interface Shows {
    function show(self) -> string throws never
}

class B { v: int }

implement Shows for B {
    function show(self) -> string throws never { "b" }
}

class C { v: int }

implement Shows for C {
    function show(self) -> string throws never { "c" }
}

function call(b: B, s: Shows) -> string throws never { b.show() + s.show() }
"#;
        let edits = |marked: String| -> Vec<String> {
            let test = CursorTest::new(&marked);
            let mut spans: Vec<String> =
                rename(&test.db, test.cursor.file, test.cursor.offset, "render")
                    .unwrap_or_else(|error| unreachable!("an interface method renames: {error}"))
                    .iter()
                    .map(|span| test.format_file_range(span.file, span.range))
                    .collect();
            spans.sort();
            spans
        };

        let from_interface =
            edits(SRC.replacen("    function show", "    function <[CURSOR]show", 1));
        assert_eq!(
            from_interface,
            vec![
                "test.baml:14:14",
                "test.baml:17:58",
                "test.baml:17:69",
                "test.baml:2:14",
                "test.baml:8:14",
            ],
            "got {from_interface:?}"
        );

        let from_impl = edits(SRC.replace(
            "for B {\n    function show",
            "for B {\n    function <[CURSOR]show",
        ));
        assert_eq!(from_impl, from_interface, "an impl names the same slot");

        let from_call = edits(SRC.replace("b.show()", "b.<[CURSOR]show()"));
        assert_eq!(from_call, from_interface, "a call names the same slot");
    }

    #[test]
    fn a_class_field_rename_covers_the_interface_link_that_names_it() {
        let test = CursorTest::new(
            r#"interface Named { name: string }

class P {
    <[CURSOR]label: string

    implements Named {
        name as label
    }
}

function read(p: P) -> string throws never { p.label }
"#,
        );
        let mut edits: Vec<String> =
            rename(&test.db, test.cursor.file, test.cursor.offset, "caption")
                .expect("a class field is renameable")
                .iter()
                .map(|span| test.format_file_range(span.file, span.range))
                .collect();
        edits.sort();
        assert_eq!(
            edits,
            vec![
                "test.baml:11:48",
                "test.baml:4:5",
                "test.baml:7:17",
            ],
            "got {edits:?}"
        );
    }

    #[test]
    fn an_interface_field_rename_covers_its_links_and_reads() {
        let test = CursorTest::new(
            r#"interface Named {
    <[CURSOR]name: string
    function greet(self) -> string throws never { self.name }
}

class P {
    label: string

    implements Named {
        name as label
    }
}

function read(n: Named) -> string throws never { n.name }
"#,
        );
        let mut edits: Vec<String> =
            rename(&test.db, test.cursor.file, test.cursor.offset, "title")
                .expect("an interface field with explicit links is renameable")
                .iter()
                .map(|span| test.format_file_range(span.file, span.range))
                .collect();
        edits.sort();
        assert_eq!(
            edits,
            vec![
                "test.baml:10:9",
                "test.baml:14:52",
                "test.baml:2:5",
                "test.baml:3:56",
            ],
            "got {edits:?}"
        );
    }

    #[test]
    fn a_field_coupled_by_spelling_alone_is_refused() {
        const SRC: &str = r#"interface Named {
    name: string
}

class P {
    name: string

    implements Named {}
}
"#;
        for marked in [
            SRC.replace(
                "\n    name: string\n\n    implements",
                "\n    <[CURSOR]name: string\n\n    implements",
            ),
            SRC.replacen("    name: string", "    <[CURSOR]name: string", 1),
        ] {
            let test = CursorTest::new(&marked);
            let error = rename(&test.db, test.cursor.file, test.cursor.offset, "title")
                .expect_err("spelling-only coupling has no token to rewrite");
            assert_eq!(
                error,
                RenameError::ImplicitInterfaceField {
                    interface: "Named".to_string(),
                    field: "name".to_string(),
                }
            );
            assert!(
                error.to_string().contains("name as name"),
                "the message names the link to write: {error}"
            );
        }
    }

    #[test]
    fn applying_a_rename_leaves_the_program_compiling() {
        const SRC: &str = r#"interface Named {
    name: string
    function greet(self) -> string throws never { self.name }
}

interface Shows {
    function show(self) -> string throws never
}

class P {
    label: string

    implements Named {
        name as label
    }

    implements Shows {
        function show(self) -> string throws never { self.label }
    }
}

class Q { v: int }

implement Shows for Q {
    function show(self) -> string throws never { "q" }
}

function read(p: P, n: Named, s: Shows) -> string throws never {
    p.label + n.name + s.show() + p.greet()
}
"#;
        for (marker, old) in [
            ("    name: string", "name"),
            ("    label: string", "label"),
            ("    function show(self) -> string throws never\n", "show"),
            ("implement Shows for Q {\n    function show", "show"),
            ("    function greet", "greet"),
        ] {
            let start = SRC
                .find(marker)
                .unwrap_or_else(|| unreachable!("fixture contains {marker:?}"));
            let at = SRC[start..]
                .find(old)
                .unwrap_or_else(|| unreachable!("{marker:?} is followed by {old:?}"))
                + start;
            let test = CursorTest::new(&format!("{}<[CURSOR]{}", &SRC[..at], &SRC[at..]));

            let new_name = format!("{old}_renamed");
            let mut edits = rename(&test.db, test.cursor.file, test.cursor.offset, &new_name)
                .unwrap_or_else(|error| unreachable!("`{old}` at {marker:?} renames: {error}"));
            edits.sort_by_key(|span| std::cmp::Reverse(span.range.start()));
            let mut edited = SRC.to_string();
            for span in &edits {
                edited.replace_range(std::ops::Range::<usize>::from(span.range), &new_name);
            }

            let mut db = baml_db::ProjectDatabase::default();
            let root = std::path::Path::new("/rename-check");
            db.workspace(root);
            db.file(root.join("test.baml"), &edited);
            let errors: Vec<String> = baml_db::testing::check_user_files(&db)
                .iter()
                .filter(|diagnostic| {
                    diagnostic.severity == baml_db::baml_compiler_diagnostics::Severity::Error
                })
                .map(|diagnostic| format!("{:?}: {}", diagnostic.id, diagnostic.message))
                .collect();
            assert!(
                errors.is_empty(),
                "renaming `{old}` to `{new_name}` broke the program: {errors:?}\n{edited}"
            );
        }
    }

    #[test]
    fn a_group_reaching_read_only_source_is_refused() {
        let test = CursorTest::new(
            r#"class Money {
    cents: int

    implements baml.ToString {
        function <[CURSOR]to_string(self) -> string throws never { "money" }
    }
}
"#,
        );
        let error = rename(&test.db, test.cursor.file, test.cursor.offset, "render")
            .expect_err("the interface's declaration is stdlib source");
        assert!(
            matches!(error, RenameError::NotInWorkspace { .. }),
            "got {error:?}"
        );
        assert!(prepare_rename(&test.db, test.cursor.file, test.cursor.offset).is_err());
    }

    #[test]
    fn the_standard_library_is_read_only() {
        let test = at("let a = Status.Active", "Status");
        assert!(rename(&test.db, test.cursor.file, test.cursor.offset, "State").is_ok());

        let stdlib = CursorTest::new(
            "function f() -> int throws never {\n    let d = baml.time.Dur<[CURSOR]ation;\n    0\n}\n",
        );
        let error = rename(&stdlib.db, stdlib.cursor.file, stdlib.cursor.offset, "Span")
            .expect_err("stdlib sources are read-only");
        assert!(
            matches!(error, RenameError::NotInWorkspace { .. }),
            "got {error:?}"
        );
    }

    #[test]
    fn the_replacement_must_be_one_identifier() {
        let test = at("enum Status", "Status");
        for bad in ["", "2legit", "has space", "with.dot", "with-dash", "class"] {
            let error = rename(&test.db, test.cursor.file, test.cursor.offset, bad)
                .expect_err("`{bad}` is not an identifier");
            assert_eq!(
                error,
                RenameError::InvalidName {
                    name: bad.to_string()
                },
                "renaming to {bad:?}"
            );
        }
    }

    #[test]
    fn prepare_rename_returns_the_token_under_the_cursor() {
        let test = at("let a = Status.Active", "Status");
        let range = prepare_rename(&test.db, test.cursor.file, test.cursor.offset)
            .expect("a use site is renameable");
        let text = test.cursor.file.text(&test.db);
        assert_eq!(&text[range.range], "Status");
    }

    #[test]
    fn a_position_that_names_nothing_is_refused() {
        let test = CursorTest::new("function f() -> int throws never {\n    <[CURSOR]42\n}\n");
        assert_eq!(
            prepare_rename(&test.db, test.cursor.file, test.cursor.offset),
            Err(RenameError::NotASymbol)
        );
    }
}
