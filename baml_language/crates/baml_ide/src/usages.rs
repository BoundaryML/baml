use baml_base::{Name, SourceFile};
use baml_compiler2_ast::{Expr, ExprBody};
use baml_compiler2_hir::{
    item_data,
    loc::DeclRef,
    scope::FileScopeId,
    semantic_index::{
        BindingId, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex, PathResolution,
    },
};
use baml_compiler2_hir_ty::{extern_loc::DefinitionRef, infer::PathBase};
use baml_syntax::token::{Ident, TokenSet as _};
use text_size::{TextRange, TextSize};

use crate::resolve::{Location, SymbolTarget, member_resolution_target, symbol_at};

pub fn usages_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Vec<Location> {
    let Some(target) = symbol_at(db, file, offset) else {
        return Vec::new();
    };
    usages_of(db, file, target)
}

pub(crate) fn usages_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    target: SymbolTarget<'db>,
) -> Vec<Location> {
    match target {
        SymbolTarget::Item(def) => find_item_usages(db, anchor, def),
        SymbolTarget::Local {
            owner,
            owner_scope,
            binding,
        } => find_local_usages(db, owner, owner_scope, binding),
        SymbolTarget::Field { .. }
        | SymbolTarget::Variant { .. }
        | SymbolTarget::Method { .. }
        | SymbolTarget::InterfaceField { .. }
        | SymbolTarget::AssociatedType { .. } => find_member_usages(db, anchor, target),
    }
}

fn workspace_search_files(
    db: &dyn baml_compiler2_hir::Db,
    current_file: SourceFile,
) -> Vec<SourceFile> {
    let mut files: Vec<SourceFile> = baml_compiler2_hir::package::workspace_roots(db)
        .iter()
        .flat_map(|root| root.files(db).iter().copied())
        .collect();
    if !files.contains(&current_file) {
        files.push(current_file);
    }
    files
}

fn find_item_usages(
    db: &dyn baml_compiler2_hir::Db,
    current_file: SourceFile,
    def: DefinitionRef<'_>,
) -> Vec<Location> {
    let name = match def {
        DeclRef::Source(def) => match def.contribution(db) {
            Some((name, _)) => name.clone(),
            None => return Vec::new(),
        },
        DeclRef::External(def) => def.name(db),
    };
    let name_text = name.as_str();

    let mut results = Vec::new();
    for sf in workspace_search_files(db, current_file) {
        db.unwind_if_revision_cancelled();

        let text = sf.text(db);
        if !text.contains(name_text) {
            continue;
        }

        let tree = baml_parser::typed_tree(db, sf);
        let tokens = tree.tokens();
        for idx in tokens.iter() {
            if !Ident::KINDS.contains(tokens.kind(idx)) || tree.token_text(idx) != name_text {
                continue;
            }
            let range = tokens.range(idx);

            // Confirm this token resolves to the same definition — through
            // the same road goto-definition takes from it, which also names a
            // served package's exported row. A bare-name lookup at the token
            // is not enough: it cannot see a qualified spelling
            // (`root.settings.TIMEOUT`), and at the name of a local `own`
            // that shadows the item it still sees the item, because the local
            // only comes into scope after its own statement.
            let same = symbol_at(db, sf, range.start()) == Some(SymbolTarget::Item(def));
            if same {
                results.push(Location { file: sf, range });
            }
        }
    }
    results
}

fn find_local_usages(
    db: &dyn baml_compiler2_hir::Db,
    owner: baml_compiler2_hir::body::BodyOwnerId<'_>,
    func_scope: FileScopeId,
    target_binding: BindingId,
) -> Vec<Location> {
    let file = owner.file(db);
    let index = baml_compiler2_hir::file_semantic_index(db, file);

    let Some(expr_body) = baml_compiler2_hir::body::body(db, owner) else {
        return Vec::new();
    };
    let Some(source_map) = baml_compiler2_hir::body::body_source_map(db, owner) else {
        return Vec::new();
    };

    let Some(name) = index.binding_name(target_binding) else {
        return Vec::new();
    };

    let mut collector = LocalUsageCollector {
        file,
        index,
        name: name.clone(),
        target_binding,
        results: Vec::new(),
    };
    collector.collect(
        expr_body.root_expr,
        expr_body,
        ExprMetadataScope::Body(func_scope),
        source_map,
    );

    // A defaults arena is a *forest* — one root per defaulted parameter, and
    // `root_expr` is always `None` for it. Walk each parameter's default
    // separately. A global initializer has no parameters.
    let baml_compiler2_hir::body::BodyOwnerId::Function(func) = owner else {
        return collector.results;
    };
    let defaults = baml_compiler2_hir::signature::function_parameter_defaults(db, func);
    for default in defaults.params.iter().flatten() {
        collector.collect(
            Some(default.expr()),
            &defaults.defaults.exprs,
            ExprMetadataScope::ParameterDefault(func_scope),
            &defaults.defaults.source_map,
        );
    }

    collector.results
}

struct LocalUsageCollector<'index, 'db> {
    file: SourceFile,
    index: &'index FileSemanticIndex<'db>,
    name: Name,
    target_binding: BindingId,
    results: Vec<Location>,
}

impl LocalUsageCollector<'_, '_> {
    /// Walk the expressions keyed under `metadata_scope`, recursing into
    /// lambda bodies under *their* scope.
    ///
    /// Structural rather than a flat arena scan: lambda bodies share this
    /// arena but are recorded under their own metadata namespace, so
    /// visiting them here would look them up under the wrong key and
    /// silently find nothing.
    fn collect(
        &mut self,
        root: Option<baml_compiler2_ast::ExprId>,
        expr_body: &ExprBody,
        metadata_scope: ExprMetadataScope,
        source_map: &baml_compiler2_ast::AstSourceMap,
    ) {
        let nodes = root
            .map(|root| expr_body.reachable_excluding_lambdas(root))
            .unwrap_or_default();
        for node in nodes {
            let baml_compiler2_ast::BodyNode::Expr(expr_id) = node else {
                continue;
            };
            let expr = &expr_body.exprs[expr_id];
            match expr {
                Expr::Path(segments) if segments.first() == Some(&self.name) => {
                    let segment_range = source_map.path_segment_span(expr_id, 0);
                    let range =
                        TextRange::at(segment_range.start(), TextSize::of(segments[0].as_str()));
                    if range.is_empty() {
                        continue;
                    }

                    let key = ExprMetadataKey::new(metadata_scope, expr_id);
                    if self.index.path_resolution(key)
                        == Some(PathResolution::Local(self.target_binding))
                    {
                        self.results.push(Location {
                            file: self.file,
                            range,
                        });
                    }
                }
                Expr::Lambda(func_def) => {
                    let key = ExprMetadataKey::new(metadata_scope, expr_id);
                    let Some(lambda_scope) = self.index.lambda_scope(key) else {
                        continue;
                    };

                    for param in &func_def.params {
                        let Some(default) = param.default else {
                            continue;
                        };
                        self.collect(
                            Some(default.expr()),
                            &func_def.defaults.exprs,
                            ExprMetadataScope::ParameterDefault(lambda_scope),
                            &func_def.defaults.source_map,
                        );
                    }

                    self.collect(
                        func_def.body,
                        expr_body,
                        ExprMetadataScope::Body(lambda_scope),
                        source_map,
                    );
                }
                _ => {}
            }
        }
    }
}

fn find_member_usages(
    db: &dyn baml_compiler2_hir::Db,
    current_file: SourceFile,
    target: SymbolTarget<'_>,
) -> Vec<Location> {
    let Some(name) = member_target_name(db, target) else {
        return Vec::new();
    };
    let name_text = name.as_str();

    let mut results = Vec::new();
    for sf in workspace_search_files(db, current_file) {
        db.unwind_if_revision_cancelled();

        let text = sf.text(db);
        if !text.contains(name_text) {
            continue;
        }

        let sf_index = baml_compiler2_hir::file_semantic_index(db, sf);
        for scope_idx in 0..sf_index.scopes.len() {
            // Every body: a function's, a global variable's initializer, and
            // an item's tag arguments. The recorded item↔scope link: a scope
            // opened for no such item is skipped.
            let Some(owner) = crate::resolve::scope_body_owner(
                sf_index,
                baml_compiler2_hir::scope::FileScopeId::new(
                    u32::try_from(scope_idx).expect("a file's scope count fits u32"),
                ),
            ) else {
                continue;
            };
            let Some(expr_body) = baml_compiler2_hir::body::body(db, owner) else {
                continue;
            };
            let Some(source_map) = baml_compiler2_hir::body::body_source_map(db, owner) else {
                continue;
            };
            let inference = baml_compiler2_hir_ty::infer::infer_body(db, owner);

            // Expression-level member sites. A dotted *name* (`p.name`)
            // lowers as a `Path` expression and can carry BOTH an
            // expression-level member resolution and a per-segment ladder;
            // when the ladder resolved any segment it owns the site (below),
            // otherwise the expression-level entry is the only record (e.g.
            // an enum-variant path `Status.Active`) and is reported here
            // with the last segment's span.
            for (expr_id, resolution) in &inference.member_resolutions {
                if member_resolution_target(db, resolution) != Some(target) {
                    continue;
                }
                let range = if let Expr::Path(segments) = &expr_body.exprs[*expr_id] {
                    let ladder_resolved = inference
                        .path_resolutions
                        .get(expr_id)
                        .is_some_and(|path| path.resolutions().next().is_some());
                    if ladder_resolved {
                        continue;
                    }
                    source_map.path_segment_span(*expr_id, segments.len() - 1)
                } else {
                    let Some(range) = source_map.member_name_span(*expr_id) else {
                        continue;
                    };
                    range
                };
                if !range.is_empty() {
                    results.push(Location { file: sf, range });
                }
            }

            for (expr_id, resolved_path) in &inference.path_resolutions {
                let first_member = resolved_path.base.written_segments();
                match &resolved_path.base {
                    PathBase::Variant {
                        enum_loc, variant, ..
                    } if crate::resolve::variant_target(db, *enum_loc, variant) == Some(target) => {
                        let range = source_map.path_segment_span(*expr_id, first_member - 1);
                        if !range.is_empty() {
                            results.push(Location { file: sf, range });
                        }
                    }
                    PathBase::Variant { .. } | PathBase::Local | PathBase::Global { .. } => {}
                }
                for (member_idx, step) in resolved_path.members.iter().enumerate() {
                    let Some(resolution) = step.resolution.as_ref() else {
                        continue;
                    };
                    if member_resolution_target(db, resolution) == Some(target) {
                        let range =
                            source_map.path_segment_span(*expr_id, first_member + member_idx);
                        if !range.is_empty() {
                            results.push(Location { file: sf, range });
                        }
                    }
                }
            }

            if let SymbolTarget::Field { class, .. } = target {
                collect_constructor_key_usages(
                    db,
                    sf,
                    class,
                    &name,
                    expr_body,
                    source_map,
                    inference,
                    &mut results,
                );
            }
        }
    }
    results
}

fn member_target_name(db: &dyn baml_compiler2_hir::Db, target: SymbolTarget<'_>) -> Option<Name> {
    use baml_compiler2_hir_ty::extern_loc::{
        extern_class_row, extern_enum_row, extern_function_row, extern_interface_row,
    };
    match target {
        SymbolTarget::Field { class, field_index } => match class {
            DeclRef::Source(class) => item_data::class_data(db, class)
                .fields
                .get(field_index)
                .map(|f| f.name.clone()),
            DeclRef::External(class) => extern_class_row(db, class)
                .body
                .fields()
                .get(field_index)
                .map(|(name, ..)| name.clone()),
        },
        SymbolTarget::Variant {
            enum_loc,
            variant_index,
        } => match enum_loc {
            DeclRef::Source(enum_loc) => item_data::enum_data(db, enum_loc)
                .variants
                .get(variant_index)
                .map(|v| v.name.clone()),
            DeclRef::External(enum_loc) => extern_enum_row(db, enum_loc)
                .variants
                .get(variant_index)
                .cloned(),
        },
        SymbolTarget::Method { func } => Some(match func {
            DeclRef::Source(func) => item_data::function_data(db, func).name.clone(),
            DeclRef::External(func) => extern_function_row(db, func).name.clone(),
        }),
        SymbolTarget::InterfaceField { iface, field_index } => match iface {
            DeclRef::Source(iface) => item_data::interface_data(db, iface)
                .fields
                .get(field_index)
                .map(|f| f.name.clone()),
            DeclRef::External(iface) => extern_interface_row(db, iface)
                .fields
                .get(field_index)
                .map(|(name, ..)| name.clone()),
        },
        // Associated types appear only in TYPE positions, which carry no
        // inference records — the walker finds no body usages (honest
        // absence until type-reference resolution is recorded).
        SymbolTarget::AssociatedType { iface, assoc_index } => item_data::interface_data(db, iface)
            .associated_types
            .get(assoc_index)
            .map(|assoc| assoc.name.clone()),
        SymbolTarget::Item(_) | SymbolTarget::Local { .. } => None,
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "per-scope walk context threaded through one call site"
)]
fn collect_constructor_key_usages(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    class: baml_compiler2_hir_ty::extern_loc::ClassRef<'_>,
    field_name: &Name,
    expr_body: &ExprBody,
    source_map: &baml_compiler2_ast::AstSourceMap,
    inference: &baml_compiler2_hir_ty::infer::InferenceResult<'_>,
    results: &mut Vec<Location>,
) {
    use baml_type::Ty;

    for (expr_id, expr) in expr_body.exprs.iter() {
        let Expr::Object { members, .. } = expr else {
            continue;
        };
        let Some(field) = baml_compiler2_ast::ObjectExprMember::fields(members)
            .find(|field| field.name == *field_name)
        else {
            continue;
        };

        let Some(obj_ty) = inference.type_of_expr.get(&expr_id).cloned() else {
            continue;
        };
        let Ty::Class(ref qtn, _) = obj_ty else {
            continue;
        };

        if crate::resolve::constructed_class(db, qtn) != Some(class) {
            continue;
        }

        let range = source_map.object_field_name_span(expr_id, field.value);
        if !range.is_empty() {
            results.push(Location { file, range });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::usages_at;
    use crate::{resolve::Location, test_support::CursorTest};

    trait UsagesExt {
        fn find_all_usages(&self) -> Vec<Location>;
        fn format_location_with_name(&self, loc: &Location) -> String;
    }

    impl UsagesExt for CursorTest {
        fn find_all_usages(&self) -> Vec<Location> {
            usages_at(&self.db, self.cursor.file, self.cursor.offset)
        }

        fn format_location_with_name(&self, loc: &Location) -> String {
            self.format_file_range_with_text(loc.file, loc.range)
        }
    }

    #[test]
    fn test_find_refs_local_variable() {
        let test = CursorTest::new(
            r#"
function example() -> string {
    own <[CURSOR]x = "hello"
    own y = x
    own z = x + " world"
    x
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            usages.len() >= 3,
            "Should find at least 3 usages of 'x', found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_parameter() {
        let test = CursorTest::new(
            r#"
function process(<[CURSOR]input: string) -> string {
    own a = input
    own b = input + "!"
    match (input) {
        "test" => input
        _ => "default"
    }
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            usages.len() >= 3,
            "Should find at least 3 usages of 'input', found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_lambda_parameter_in_nested_lambda() {
        let test = CursorTest::new(
            r#"
function example() -> int {
    own f = (<[CURSOR]x: int) -> int {
        own y = x
        own g = () -> int { x + y }
        x + g()
    }
    f(1)
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(
            usages.len(),
            3,
            "Should find lambda-parameter usages across nested lambda arenas, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_function() {
        let test = CursorTest::new(
            r#"
function <[CURSOR]Helper(x: string) -> string {
    x + "!"
}

function main() -> string {
    own a = Helper("test")
    Helper("another")
}

function other() -> string {
    Helper("third")
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            usages.len() >= 3,
            "Should find at least 3 usages of 'Helper', found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_class() {
        let test = CursorTest::new(
            r#"
class <[CURSOR]Person {
    name: string
    age: int
}

function create_person() -> Person {
    Person { name: "Alice", age: 30 }
}

function process_person(p: Person) -> string {
    p.name
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            !usages.is_empty(),
            "Should find at least 1 usage of 'Person', found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_interface_in_out_of_body_implements() {
        let test = CursorTest::new(
            r#"
interface <[CURSOR]Animal {
    function speak(self) -> string
}

class Dog {}

implements Animal for Dog {
    function speak(self) -> string { return "woof" }
}
"#,
        );

        let usages = test.find_all_usages();
        let formatted = usages
            .iter()
            .map(|l| test.format_location_with_name(l))
            .collect::<Vec<_>>();

        assert!(
            formatted
                .iter()
                .any(|usage| usage.ends_with("-> Animal") && usage.contains("test.baml:")),
            "Should find the interface reference in the out-of-body implements target, found: {formatted:?}"
        );
    }

    #[test]
    fn an_interface_method_declaration_finds_its_virtual_call_sites() {
        const SRC: &str = r#"interface Shows {
    function show(self) -> string throws never
    function twice(self) -> string throws never { self.show() }
}

class Box { item: int }

implement Shows for Box {
    function show(self) -> string throws never { "b" }
}

function generic<T extends Shows>(t: T) -> string throws never { t.show() }

function existential(s: Shows) -> string throws never { s.show() }

function ufcs(b: Box) -> string throws never { Shows.show(b) }
"#;
        let at_decl =
            CursorTest::new(&SRC.replacen("    function show", "    function <[CURSOR]show", 1));
        let from_decl: Vec<String> = at_decl
            .find_all_usages()
            .iter()
            .map(|l| at_decl.format_location_with_name(l))
            .collect();
        assert_eq!(
            from_decl.len(),
            4,
            "the default body, the generic call, the existential call, and the \
             UFCS call all dispatch through this slot: {from_decl:?}"
        );

        let at_call = CursorTest::new(&SRC.replace("s.show()", "s.<[CURSOR]show()"));
        let from_call: Vec<String> = at_call
            .find_all_usages()
            .iter()
            .map(|l| at_call.format_location_with_name(l))
            .collect();
        assert_eq!(
            from_decl, from_call,
            "declaration and call are the same symbol"
        );
    }

    #[test]
    fn every_spelling_of_a_member_read_is_a_reference() {
        let test = CursorTest::new(
            r#"interface Shows {
    function <[CURSOR]show(self) -> string throws never
}

class Box { item: int }

implement Shows for Box {
    function show(self) -> string throws never { "b" }
}

function projection(b: Box) -> string throws never { (Box as Shows).show(b) }

function shorthand(b: Box) -> string throws never { Shows.show(b) }

function existential(s: Shows) -> string throws never { s.show() }

function optional(s: Shows?) -> string? throws never { s?.show() }
"#,
        );
        let mut found: Vec<String> = test
            .find_all_usages()
            .iter()
            .map(|l| test.format_location_with_name(l))
            .collect();
        found.sort();
        assert_eq!(found.len(), 4, "one per call spelling: {found:?}");
        for usage in &found {
            assert!(
                usage.ends_with("-> show"),
                "a reference is the NAME: {usage:?}"
            );
        }
    }

    #[test]
    fn test_find_refs_enum() {
        let test = CursorTest::new(
            r#"
enum <[CURSOR]Status {
    Active
    Inactive
}

function get_status() -> Status {
    Status.Active
}

function use_status() -> Status {
    own s = Status.Active
    Status.Inactive
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            usages.len() >= 2,
            "Should find at least 2 usages of 'Status', found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_field() {
        let test = CursorTest::new(
            r#"
class Person {
    <[CURSOR]name: string
    age: int
}

function get_name(p: Person) -> string {
    p.name
}

function set_name(p: Person, n: string) -> Person {
    Person { name: n, age: p.age }
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            usages.len() >= 2,
            "Should find at least 2 usages of 'name' (field access + constructor), found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_no_references() {
        let test = CursorTest::new(
            r#"
function example() -> string {
    own <[CURSOR]unused = "value"
    "other"
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            usages.is_empty(),
            "Unused variable should have no usages, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_across_blocks() {
        let test = CursorTest::new(
            r#"
function example() -> string {
    own <[CURSOR]x = "outer"
    own y = x
    own z = x + x
    x
}
"#,
        );

        let usages = test.find_all_usages();
        assert!(
            !usages.is_empty(),
            "Should find usages of local variable, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_local_variable_ignores_shadowed_binding() {
        let test = CursorTest::new(
            r#"
function example() -> string {
    own <[CURSOR]x = "outer"
    own y = x
    {
        own x = "inner"
        x
    }
    x
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(
            usages.len(),
            2,
            "Should only find usages of the outer 'x', found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn test_find_refs_multi_file() {
        let mut builder = CursorTest::builder();
        builder.source(
            "types.baml",
            r#"
class <[CURSOR]Person {
    name: string
}
"#,
        );
        builder.source(
            "functions.baml",
            r#"
function create_person() -> Person {
    Person { name: "Alice" }
}

function process_person(p: Person) -> string {
    p.name
}
"#,
        );
        let test = builder.build();

        let usages = test.find_all_usages();
        assert!(
            !usages.is_empty(),
            "Should find usages across files, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn find_refs_field_from_access_position() {
        let test = CursorTest::new(
            r#"
class Person {
    name: string
}

function greet(p: Person) -> string {
    p.<[CURSOR]name
}

function shout(p: Person) -> string {
    p.name + "!"
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(
            usages.len(),
            2,
            "both accesses, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
        for usage in &usages {
            assert_eq!(
                &test.cursor.file.text(&test.db)
                    [usize::from(usage.range.start())..usize::from(usage.range.end())],
                "name",
                "reference spans exactly the member token"
            );
        }
    }

    #[test]
    fn find_refs_field_span_is_exact_in_chained_access() {
        let test = CursorTest::new(
            r#"
class Wrap {
    inner: Wrap
}

class Holder {
    <[CURSOR]value: string
}

function f(h: Holder, k: Holder) -> string {
    h.value + k.value
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(usages.len(), 2, "one per access");
        let text = test.cursor.file.text(&test.db);
        for usage in &usages {
            assert_eq!(
                &text[usize::from(usage.range.start())..usize::from(usage.range.end())],
                "value"
            );
        }
    }

    #[test]
    fn find_refs_constructor_key_ignores_same_named_key_of_other_class() {
        let test = CursorTest::new(
            r#"
class Inner {
    data: int
}

class Outer {
    <[CURSOR]data: Inner
}

function build() -> Outer {
    Outer { data: Inner { data: 1 } }
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(
            usages.len(),
            1,
            "only Outer's key, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
        let text = test.cursor.file.text(&test.db);
        let outer_key = text.rfind("Outer { data").unwrap_or_else(|| unreachable!()) + 8;
        assert_eq!(usize::from(usages[0].range.start()), outer_key);
    }

    #[test]
    fn find_refs_enum_variant_expression_positions() {
        let test = CursorTest::new(
            r#"
enum Status {
    <[CURSOR]Active
    Inactive
}

function check(s: Status) -> string {
    match (s) {
        Status.Active => "on"
        Status.Inactive => "off"
    }
}

function make() -> Status {
    Status.Active
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(
            usages.len(),
            1,
            "constructor expression, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
        assert_eq!(
            test.format_location_with_name(&usages[0]),
            "test.baml:15:12 -> Active"
        );
    }

    #[test]
    fn find_refs_method_from_call_site() {
        let test = CursorTest::new(
            r#"
class Counter {
    n: int

    function bump(self) -> int {
        self.n + 1
    }
}

function use_once(c: Counter) -> int {
    c.<[CURSOR]bump()
}

function use_twice(c: Counter) -> int {
    c.bump() + c.bump()
}
"#,
        );

        let usages = test.find_all_usages();
        assert_eq!(
            usages.len(),
            3,
            "all three call sites, found: {:?}",
            usages
                .iter()
                .map(|l| test.format_location_with_name(l))
                .collect::<Vec<_>>()
        );
    }
}
