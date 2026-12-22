//! Phase 2 tests for `baml_compiler2_hir`.
//!
//! Covers:
//! - Multi-file `package_items` aggregation
//! - Targeted unit tests: cross-file symbol merging
//! - Early-cutoff: comment-only changes don't re-run `namespace_items`
//! - Package namespace order, package-interface artifacts, and body-owner
//!   dispatch

#[cfg(test)]
mod tests {
    use baml_base::Name;
    use baml_compiler2_hir::{
        file_semantic_index,
        loc::FunctionLoc,
        namespace::NamespaceId,
        package::package_items,
        signature::{
            elaborated_function_signature, function_parameter_defaults, function_signature,
        },
    };
    use baml_db::ProjectDatabase;
    use salsa::Setter;

    use crate::engine::TestDbExt;

    // ── Helper ────────────────────────────────────────────────────────────────

    /// Create a minimal test database with a project root at ".".
    fn make_db() -> ProjectDatabase {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("."));
        db
    }

    fn find_function_loc<'db>(
        db: &'db ProjectDatabase,
        file: baml_base::SourceFile,
        name: &str,
    ) -> FunctionLoc<'db> {
        *baml_compiler2_hir::item_data::file_functions(db, file)
            .iter()
            .find(|&&loc| {
                baml_compiler2_hir::item_data::function_data(db, loc)
                    .name
                    .as_str()
                    == name
            })
            .unwrap_or_else(|| panic!("missing function {name}"))
    }

    fn find_method_loc<'db>(
        db: &'db ProjectDatabase,
        file: baml_base::SourceFile,
        class_name: &str,
        method_name: &str,
    ) -> FunctionLoc<'db> {
        let class_loc = *baml_compiler2_hir::item_data::file_classes(db, file)
            .iter()
            .find(|&&loc| {
                baml_compiler2_hir::item_data::class_data(db, loc)
                    .name
                    .as_str()
                    == class_name
            })
            .unwrap_or_else(|| panic!("missing class {class_name}"));
        *baml_compiler2_hir::item_data::class_data(db, class_loc)
            .methods
            .iter()
            .find(|&&method_loc| {
                baml_compiler2_hir::item_data::function_data(db, method_loc)
                    .name
                    .as_str()
                    == method_name
            })
            .unwrap_or_else(|| panic!("missing method {class_name}.{method_name}"))
    }

    // ── 1. Targeted unit test: multi-file package_items ──────────────────────

    /// `user/a.baml` defines `class Foo`, `user/b.baml` defines `function bar` —
    /// `package_items(db, user_pkg)` contains both.
    #[test]
    fn package_items_merges_multiple_files() {
        let mut db = make_db();

        let _file_a = db.file("a.baml", "class Foo { name string }");
        let _file_b = db.file(
            "b.baml",
            "function bar(x: string) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }",
        );

        let user_pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, user_pkg_id);

        // Root namespace (empty path)
        let ns = items.namespaces.get(&vec![]).expect("user root namespace");

        // Foo should be in the type namespace
        assert!(
            ns.types.contains_key(&Name::new("Foo")),
            "Expected 'Foo' in type namespace. Got: {:?}",
            ns.types.keys().collect::<Vec<_>>()
        );

        // bar should be in the value namespace
        assert!(
            ns.values.contains_key(&Name::new("bar")),
            "Expected 'bar' in value namespace. Got: {:?}",
            ns.values.keys().collect::<Vec<_>>()
        );
    }

    /// Enums and type aliases appear in the type namespace.
    #[test]
    fn package_items_includes_enum_and_type_alias() {
        let mut db = make_db();
        let _f = db.file(
            "types.baml",
            "enum Color { Red\nGreen\nBlue }\ntype Str = string",
        );

        let pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, pkg_id);
        let ns = items.namespaces.get(&vec![]).unwrap();

        assert!(
            ns.types.contains_key(&Name::new("Color")),
            "Expected Color enum"
        );
        assert!(
            ns.types.contains_key(&Name::new("Str")),
            "Expected Str type alias"
        );
    }

    /// Class methods are NOT contributed as top-level value symbols.
    #[test]
    fn class_methods_not_in_value_namespace() {
        let mut db = make_db();
        let _f = db.file(
            "methods.baml",
            "class MyClass {\n  name string\n  function helper(x: string) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }\n}",
        );

        let pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, pkg_id);
        let ns = items.namespaces.get(&vec![]).unwrap();

        // The class itself should be in types
        assert!(
            ns.types.contains_key(&Name::new("MyClass")),
            "Expected MyClass"
        );
        // But the method should NOT be in the top-level value namespace
        assert!(
            !ns.values.contains_key(&Name::new("helper")),
            "helper() should NOT be a top-level value (it's a class method)"
        );
    }

    /// lookup_type and lookup_value helpers work correctly.
    #[test]
    fn package_items_lookup_helpers() {
        let mut db = make_db();
        let _f = db.file("lookup.baml", "class Point {}\nenum Dir { N\nS }");

        let pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, pkg_id);

        assert!(
            items.lookup_type(&[], &Name::new("Point")).is_some(),
            "Point should resolve"
        );
        assert!(
            items.lookup_type(&[], &Name::new("Dir")).is_some(),
            "Dir should resolve"
        );
        assert!(
            items.lookup_type(&[], &Name::new("Missing")).is_none(),
            "Missing should not resolve"
        );
    }

    /// The new (namespace, item) API correctly handles namespace-qualified lookups.
    #[test]
    fn lookup_type_namespace_item_api() {
        let mut db = make_db();
        let _f1 = db.file("main.baml", "class Config { key string }");
        let _f2 = db.file("llm/models.baml", "class Response { text string }");

        let pkg_id = db.workspace_root().unwrap();
        let pkg_items = package_items(&db, pkg_id);

        // Response is only in ["llm"] namespace
        let response_name = Name::new("Response");
        assert!(
            pkg_items
                .lookup_type(&[Name::new("llm")], &response_name)
                .is_some(),
            "lookup_type(['llm'], 'Response') should find it"
        );
        assert!(
            pkg_items.lookup_type(&[], &response_name).is_none(),
            "lookup_type([], 'Response') should not find it in root"
        );

        // Config is only in root namespace
        let config_name = Name::new("Config");
        assert!(
            pkg_items.lookup_type(&[], &config_name).is_some(),
            "lookup_type([], 'Config') should find it in root"
        );
        assert!(
            pkg_items
                .lookup_type(&[Name::new("llm")], &config_name)
                .is_none(),
            "lookup_type(['llm'], 'Config') should not find it in llm namespace"
        );
    }

    // ── 2. namespace_items query ──────────────────────────────────────────────

    /// namespace_items for a specific NamespaceId returns the right symbols.
    #[test]
    fn namespace_items_for_user_root() {
        let mut db = make_db();
        let _f = db.file("ns.baml", "class Widget {}");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        assert!(ns.types.contains_key(&Name::new("Widget")));
    }

    // ── 3. item-data firewall: function data + impl representation ─────────────

    /// The enriched ItemTree stores function params and return types.
    #[test]
    fn item_tree_stores_function_data() {
        let mut db = make_db();
        let file = db.file(
            "fn.baml",
            "function greet(name: string) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }",
        );

        // Find the function via the firewall.
        let greet = *baml_compiler2_hir::item_data::file_functions(&db, file)
            .iter()
            .find(|&&loc| {
                baml_compiler2_hir::item_data::function_data(&db, loc).name == Name::new("greet")
            })
            .expect("function 'greet' should be in item tree");
        let func = baml_compiler2_hir::item_data::function_data(&db, greet);

        assert_eq!(
            func.params.len(),
            3,
            "LLM function should have user params plus injected client and on_event params"
        );
        assert_eq!(
            func.params[0].name,
            Name::new("name"),
            "param name should be 'name'"
        );
        assert_eq!(
            func.params[1].name,
            Name::new("client"),
            "LLM function should append default client param"
        );
        assert_eq!(
            func.params[2].name,
            Name::new("on_event"),
            "LLM function should append default on_event param"
        );
        assert!(
            func.return_type.is_some(),
            "greet should have a return type"
        );
    }

    /// Every `implements` block, in either spelling, is one `ImplBlock` with a
    /// for-target and an origin; a block for a class of its file is found
    /// from the class, a blanket impl is not.
    #[test]
    fn impls_have_one_shape_with_an_origin() {
        let mut db = make_db();
        let file = db.file(
            "impls.baml",
            r#"
            interface Show {
                function show(self) -> string
            }
            class Dog {
                breed: string
                implements Show {
                    function show(self) -> string { return self.breed }
                }
            }
            class Cat {
                name: string
            }
            implements Show for Cat {
                function show(self) -> string { return self.name }
            }
            class Box<T> {
                value: T
            }
            implements<T> Show for Box<T> {
                function show(self) -> string { return "box" }
            }
            "#,
        );

        use baml_compiler2_ast::ImplOrigin;
        use baml_compiler2_hir::item_data::{
            class_impls, file_classes, file_impls, impl_block_data, impl_enclosing_class,
        };

        // One `ImplBlock` per block written, in source order, whatever its
        // spelling: Dog's in-body block, `Show for Cat`, `Show<T> for Box<T>`.
        let impls = file_impls(&db, file);
        assert_eq!(impls.len(), 3);
        let origins: Vec<ImplOrigin> = impls
            .iter()
            .map(|&b| impl_block_data(&db, b).origin)
            .collect();
        assert_eq!(
            origins,
            [
                ImplOrigin::InBody,
                ImplOrigin::OutOfBody,
                ImplOrigin::OutOfBody
            ]
        );

        // A block for a class of this file — written in its body, or
        // out-of-body for exactly that class — is that class's; the blanket
        // impl for `Box<T>` is nobody's.
        let classes = file_classes(&db, file);
        let per_class: Vec<usize> = classes.iter().map(|&c| class_impls(&db, c).len()).collect();
        assert_eq!(per_class, [1, 1, 0], "Dog, Cat, Box");
        let enclosing: Vec<Option<_>> = impls
            .iter()
            .map(|&b| impl_enclosing_class(&db, b))
            .collect();
        assert_eq!(enclosing, [Some(classes[0]), Some(classes[1]), None]);

        // Every impl carries its lowered method ids (here, `show`).
        for &block in file_impls(&db, file) {
            assert!(
                !impl_block_data(&db, block).methods.is_empty(),
                "impl block should carry its method ids"
            );
        }
    }

    /// The canonical `get_implements_block` resolver enforces a blanket impl's
    /// generic bounds and restricts a bare blanket `for T` to concrete
    /// receivers: a receiver that fails the bound resolves to no impl, and an
    /// interface-existential never binds a bare blanket.
    #[test]
    fn get_implements_block_enforces_bounds_and_blanket_concreteness() {
        use baml_compiler2_hir::contributions::Definition;
        use baml_type::Ty;

        let mut db = make_db();
        let file = db.file(
            "resolver.baml",
            r#"
            interface Printable { function p(self) -> string }
            interface Loud { function loud(self) -> string }
            implements<T extends Printable> Loud for T {
                function loud(self) -> string { return "loud" }
            }
            class Widget {
                implements Printable {
                    function p(self) -> string { return "w" }
                }
            }
            class Plain {
                name: string
            }
            "#,
        );

        let pkg_id = db.workspace_root().unwrap();
        let aliases = std::collections::HashMap::new();

        let class_ty = |class_name: &str| {
            let loc = *baml_compiler2_hir::item_data::file_classes(&db, file)
                .iter()
                .find(|&&loc| {
                    baml_compiler2_hir::item_data::class_data(&db, loc).name
                        == Name::new(class_name)
                })
                .expect("class in item tree");
            let data = baml_compiler2_hir::item_data::class_data(&db, loc);
            let qtn =
                baml_compiler2_hir_ty::lower::qualify_def(&db, Definition::Class(loc), &data.name);
            Ty::Class(qtn, Box::new([]))
        };
        let iface = |iface_name: &str| {
            let loc = *baml_compiler2_hir::item_data::file_interfaces(&db, file)
                .iter()
                .find(|&&loc| {
                    baml_compiler2_hir::item_data::interface_data(&db, loc).name
                        == Name::new(iface_name)
                })
                .expect("interface in item tree");
            let qtn = baml_compiler2_hir_ty::interfaces::interface_loc_qtn(&db, loc)
                .expect("interface loc resolves to a qtn");
            baml_type::Interface {
                name: qtn,
                generics: Box::new([]),
                associated_types: Box::new([]),
            }
        };

        let loud = iface("Loud");

        // H2: Widget implements Printable, so the bounded blanket
        // `Loud for T extends Printable` applies.
        assert!(
            baml_compiler2_hir_ty::interfaces::get_implements_block(
                &db,
                pkg_id,
                &class_ty("Widget"),
                &loud,
                &aliases,
            )
            .is_some(),
            "Widget satisfies `T extends Printable`, so the blanket Loud impl applies"
        );

        // H2: Plain does not implement Printable, so the bound fails and the
        // blanket must not apply.
        assert!(
            baml_compiler2_hir_ty::interfaces::get_implements_block(
                &db,
                pkg_id,
                &class_ty("Plain"),
                &loud,
                &aliases,
            )
            .is_none(),
            "Plain does not implement Printable, so the bounded blanket Loud impl is rejected"
        );

        // H3: a bare blanket `for T` applies only to concrete receivers. An
        // interface-existential is typevar-free (so it passes the realized
        // precondition) yet must not bind the blanket.
        let printable = iface("Printable");
        let printable_existential = Ty::Interface(
            printable.name,
            printable.generics,
            printable.associated_types,
        );
        assert!(
            baml_compiler2_hir_ty::interfaces::get_implements_block(
                &db,
                pkg_id,
                &printable_existential,
                &loud,
                &aliases,
            )
            .is_none(),
            "a bare blanket `for T` must not bind an interface-existential receiver"
        );
    }

    // ── 4. scope_bindings via FileSemanticIndex ───────────────────────────────

    /// Per-scope bindings are accessible from the FileSemanticIndex.
    /// The pre-interned ScopeId can be used to call scope_bindings_query.
    #[test]
    fn scope_bindings_returns_params_from_index() {
        let mut db = make_db();
        let file = db.file(
            "bindings.baml",
            "function add(a: int, b: int) -> int { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }",
        );

        let index = file_semantic_index(&db, file);

        // Find the function scope index
        let func_scope_idx = index
            .scopes
            .iter()
            .enumerate()
            .find(|(_, s)| matches!(s.kind, baml_compiler2_hir::scope::ScopeKind::Function));

        if let Some((i, _)) = func_scope_idx {
            // scope_bindings is directly accessible from the index (parallel vec)
            let bindings = &index.scope_bindings[i];
            assert_eq!(
                bindings.params.len(),
                4,
                "LLM function 'add' should have 2 user params plus injected client and on_event params"
            );
            // params are in order: a=0, b=1, client=2, on_event=3
            assert!(
                bindings
                    .params
                    .iter()
                    .any(|(n, idx)| n == &Name::new("a") && *idx == 0)
            );
            assert!(
                bindings
                    .params
                    .iter()
                    .any(|(n, idx)| n == &Name::new("b") && *idx == 1)
            );
            assert!(
                bindings
                    .params
                    .iter()
                    .any(|(n, idx)| n == &Name::new("client") && *idx == 2)
            );
            assert!(
                bindings
                    .params
                    .iter()
                    .any(|(n, idx)| n == &Name::new("on_event") && *idx == 3)
            );

            // scope_bindings_query also works using the pre-interned ScopeId
            let scope_id = index.scope_ids[i];
            let bindings2 = baml_compiler2_hir::scope_bindings_query(&db, scope_id);
            assert_eq!(bindings2.params.len(), 4);
        } else {
            panic!("No Function scope found in index");
        }
    }

    // ── 5. Duplicate name detection ─────────────────────────────────────────

    /// Two files defining `class Foo` in the same namespace produces a conflict.
    /// The first file alphabetically wins for resolution.
    #[test]
    fn duplicate_type_name_across_files_produces_conflict() {
        let mut db = make_db();
        let _file_a = db.file("a.baml", "class Foo { x int }");
        let _file_b = db.file("b.baml", "class Foo { y string }");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        // First wins (a.baml < b.baml alphabetically)
        assert!(ns.types.contains_key(&Name::new("Foo")));

        // Exactly one conflict for "Foo"
        assert_eq!(
            ns.conflicts().len(),
            1,
            "Expected 1 conflict, got: {:?}",
            ns.conflicts()
        );
        assert_eq!(ns.conflicts()[0].name, Name::new("Foo"));
        assert_eq!(ns.conflicts()[0].entries.len(), 2);
    }

    /// Three files all defining the same function name.
    #[test]
    fn duplicate_value_name_three_files() {
        let mut db = make_db();
        let _file_a = db.file(
            "a.baml",
            "function greet(x: string) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }",
        );
        let _file_b = db.file(
            "b.baml",
            "function greet(y: int) -> int { client: \"openai/gpt-4o-mini\"\nprompt: `hey` }",
        );
        let _file_c = db.file(
            "c.baml",
            "function greet(z: bool) -> bool { client: \"openai/gpt-4o-mini\"\nprompt: `yo` }",
        );

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        // First wins
        assert!(ns.values.contains_key(&Name::new("greet")));

        // Six conflicts: greet, greet@spec, greet@render_prompt,
        // greet@build_request, greet@parse, and greet@stream. Each LLM
        // function expands to AST-level companions, all duplicated across 3
        // files.
        assert_eq!(ns.conflicts().len(), 6);
        for conflict in ns.conflicts() {
            assert_eq!(conflict.entries.len(), 3);
        }
    }

    /// Different item kinds competing for the same type name (class vs enum).
    #[test]
    fn different_kinds_same_name_produces_conflict() {
        let mut db = make_db();
        let _file_a = db.file("a.baml", "class Thing { x int }");
        let _file_b = db.file("b.baml", "enum Thing { A\nB }");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        assert_eq!(ns.conflicts().len(), 1);
        let conflict = &ns.conflicts()[0];
        assert_eq!(conflict.name, Name::new("Thing"));

        // First alphabetically is a.baml (class), second is b.baml (enum)
        assert_eq!(conflict.entries[0].definition.kind_name(), "class");
        assert_eq!(conflict.entries[1].definition.kind_name(), "enum");

        // The resolved type should be the class (first wins)
        assert!(matches!(
            ns.types.get(&Name::new("Thing")),
            Some(baml_compiler2_hir::contributions::Definition::Class(_))
        ));
    }

    /// Type and value lookup are separate implementation details; declarations
    /// still share one BAML namespace and produce one complete diagnostic.
    #[test]
    fn mixed_declaration_kinds_across_files_produce_one_conflict() {
        let mut db = make_db();
        let file_a = db.file("a.baml", "class Shared { value int }");
        let file_b = db.file("b.baml", "enum Shared { One\nTwo }");
        let file_c = db.file("c.baml", "type Shared = string");
        let file_d = db.file("d.baml", "function Shared() -> int { 1 }");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        assert_eq!(ns.conflicts().len(), 1);
        let conflict = &ns.conflicts()[0];
        assert_eq!(conflict.name, Name::new("Shared"));
        assert_eq!(conflict.entries.len(), 4);
        assert_eq!(
            conflict
                .entries
                .iter()
                .map(|entry| entry.definition.kind_name())
                .collect::<Vec<_>>(),
            vec!["class", "enum", "type", "function"]
        );
        assert!(
            conflict
                .entries
                .iter()
                .map(|entry| entry.definition.file(&db))
                .eq([file_a, file_b, file_c, file_d])
        );

        let diagnostic = conflict.to_diagnostic(&db);
        assert_eq!(diagnostic.annotations.len(), 4);
        assert_eq!(
            diagnostic
                .annotations
                .iter()
                .map(|annotation| annotation.span.file_id)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4,
            "every conflicting source location must be included"
        );
    }

    #[test]
    fn type_and_global_names_collide_across_files() {
        let mut db = make_db();
        let _type_file = db.file("types.baml", "type Backend = string");
        let _client_file = db.file(
            "clients.baml",
            r#"const Backend = openai.ResponsesClient.new(model = "gpt-4o-mini");"#,
        );

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);
        assert_eq!(ns.conflicts().len(), 1);
        assert_eq!(
            ns.conflicts()[0]
                .entries
                .iter()
                .map(|entry| entry.definition.kind_name())
                .collect::<std::collections::HashSet<_>>(),
            std::collections::HashSet::from(["type", "const"])
        );
    }

    #[test]
    fn type_and_value_names_in_different_baml_namespaces_are_legal() {
        let mut db = make_db();
        let _type_file = db.file("models/types.baml", "class Shared { value int }");
        let _value_file = db.file("api/functions.baml", "function Shared() -> int { 1 }");

        let package = db.workspace_root().unwrap();
        assert!(package_items(&db, package).conflicts().is_empty());
    }

    /// No conflict when names are unique across files.
    #[test]
    fn no_conflict_for_unique_names() {
        let mut db = make_db();
        let _file_a = db.file("a.baml", "class Foo { x int }");
        let _file_b = db.file("b.baml", "class Bar { y string }");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        assert!(ns.conflicts().is_empty());
    }

    /// Conflicts propagate to package_items.
    #[test]
    fn package_items_propagates_conflicts() {
        let mut db = make_db();
        let _file_a = db.file("a.baml", "class Dup {}");
        let _file_b = db.file("b.baml", "class Dup {}");

        let pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, pkg_id);

        assert_eq!(items.conflicts().len(), 1);
        assert_eq!(items.conflicts()[0].name, Name::new("Dup"));

        // Resolution still works (first wins)
        let resolved = items.lookup_type(&[], &Name::new("Dup"));
        assert!(resolved.is_some());
    }

    /// Alphabetical file ordering is deterministic: a.baml always wins over z.baml.
    #[test]
    fn alphabetical_ordering_is_deterministic() {
        let mut db = make_db();
        // Add z.baml first, then a.baml — a.baml should still win
        let file_z = db.file("z.baml", "class Widget { z_field string }");
        let file_a = db.file("a.baml", "class Widget { a_field int }");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        assert_eq!(ns.conflicts().len(), 1);
        // The winner should be from a.baml
        let winner = ns.types.get(&Name::new("Widget")).unwrap();
        assert!(winner.file(&db) == file_a, "a.baml should win over z.baml");

        // Verify the conflict definitions are ordered: a.baml first, z.baml second
        assert!(ns.conflicts()[0].entries[0].definition.file(&db) == file_a);
        assert!(ns.conflicts()[0].entries[1].definition.file(&db) == file_z);
    }

    /// Same-file duplicates: enum Foo + class Foo in one file.
    #[test]
    fn same_file_duplicate_type_produces_conflict() {
        let mut db = make_db();
        let _file = db.file("mixed.baml", "enum Foo { A\nB }\nclass Foo { x int }");

        let ns_id = NamespaceId::new(&db, db.workspace_root().unwrap(), vec![]);
        let ns = baml_compiler2_hir::namespace::namespace_items(&db, ns_id);

        assert_eq!(ns.conflicts().len(), 1);
        assert_eq!(ns.conflicts()[0].name, Name::new("Foo"));
        assert_eq!(ns.conflicts()[0].entries.len(), 2);
        // enum appears first in source order
        assert_eq!(ns.conflicts()[0].entries[0].definition.kind_name(), "enum");
        assert_eq!(ns.conflicts()[0].entries[1].definition.kind_name(), "class");
    }

    /// Duplicate methods within a class produce a DuplicateDefinition diagnostic.
    #[test]
    fn duplicate_method_in_class_produces_diagnostic() {
        use baml_compiler2_hir::{contributions::DefinitionKind, diagnostic::Hir2Diagnostic};

        let mut db = make_db();
        let file = db.file(
            "dup_method.baml",
            "class Foo {\n  name string\n  function Bar(self) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }\n  function Bar(self) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `bye` }\n}",
        );

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();

        let dups: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d, Hir2Diagnostic::DuplicateDefinition { name, .. } if name == &Name::new("Bar")))
            .collect();
        assert_eq!(dups.len(), 1, "Expected 1 duplicate diagnostic for 'Bar'");

        let Hir2Diagnostic::DuplicateDefinition { name, scope, sites } = dups[0] else {
            panic!("expected DuplicateDefinition diagnostic");
        };
        assert_eq!(name, &Name::new("Bar"));
        assert_eq!(scope.as_ref().unwrap(), &Name::new("Foo"));
        assert_eq!(sites.len(), 2);
        assert!(sites.iter().all(|s| s.kind == DefinitionKind::Method));
    }

    /// Duplicate fields within a class produce a DuplicateDefinition diagnostic.
    #[test]
    fn duplicate_field_in_class_produces_diagnostic() {
        use baml_compiler2_hir::{contributions::DefinitionKind, diagnostic::Hir2Diagnostic};

        let mut db = make_db();
        let file = db.file(
            "dup_field.baml",
            "class Foo {\n  name string\n  name int\n}",
        );

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();

        let dups: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d, Hir2Diagnostic::DuplicateDefinition { name, .. } if name == &Name::new("name")))
            .collect();
        assert_eq!(dups.len(), 1);

        let Hir2Diagnostic::DuplicateDefinition { scope, sites, .. } = dups[0] else {
            panic!("expected DuplicateDefinition diagnostic");
        };
        assert_eq!(scope.as_ref().unwrap(), &Name::new("Foo"));
        assert_eq!(sites.len(), 2);
        assert!(sites.iter().all(|s| s.kind == DefinitionKind::Field));
    }

    /// Two fields sharing the same `@sap.Alias` value serialize to the same JSON
    /// key — an unsatisfiable schema (B-615). Fires `DuplicateSerializedKey`.
    #[test]
    fn duplicate_alias_value_produces_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_class_tags};

        let mut db = make_db();
        let file = db.file(
            "dup_alias.baml",
            "class Foo {\n  a string @sap.Alias(\"x\")\n  b string @sap.Alias(\"x\")\n}",
        );

        let class_loc = baml_compiler2_hir::item_data::file_classes(&db, file)[0];
        let checked = checked_class_tags(&db, class_loc);

        let dups: Vec<_> = checked
            .diagnostics
            .iter()
            .filter(|(_, d)| {
                matches!(d, TirTypeError::DuplicateSerializedKey { key, is_enum: false } if key == "x")
            })
            .collect();
        assert_eq!(dups.len(), 1);
    }

    /// A plain field name colliding with another field's `@sap.Alias` also fires
    /// `DuplicateSerializedKey`.
    #[test]
    fn field_name_vs_alias_produces_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_class_tags};

        let mut db = make_db();
        let file = db.file(
            "name_vs_alias.baml",
            "class Foo {\n  x string\n  b string @sap.Alias(\"x\")\n}",
        );

        let class_loc = baml_compiler2_hir::item_data::file_classes(&db, file)[0];
        let checked = checked_class_tags(&db, class_loc);

        let dups: Vec<_> = checked
            .diagnostics
            .iter()
            .filter(|(_, d)| {
                matches!(d, TirTypeError::DuplicateSerializedKey { key, is_enum: false } if key == "x")
            })
            .collect();
        assert_eq!(dups.len(), 1);
    }

    /// A field whose `@sap.Alias` equals its OWN name is the sole occupant of that
    /// key — no collision.
    #[test]
    fn alias_equals_own_name_has_no_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_class_tags};

        let mut db = make_db();
        let file = db.file(
            "alias_own_name.baml",
            "class Foo {\n  a string @sap.Alias(\"a\")\n  b string\n}",
        );

        let class_loc = baml_compiler2_hir::item_data::file_classes(&db, file)[0];
        let checked = checked_class_tags(&db, class_loc);

        assert!(
            !checked
                .diagnostics
                .iter()
                .any(|(_, d)| matches!(d, TirTypeError::DuplicateSerializedKey { .. })),
            "a field aliased to its own name must not be flagged"
        );
    }

    /// A `@sap.Skip`'d field is excluded from the serialized schema, so it cannot
    /// collide with another field's key.
    #[test]
    fn skipped_field_has_no_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_class_tags};

        let mut db = make_db();
        let file = db.file(
            "skip_no_collide.baml",
            "class Foo {\n  a string @sap.Alias(\"x\")\n  b string @sap.Alias(\"x\") @sap.Skip\n}",
        );

        let class_loc = baml_compiler2_hir::item_data::file_classes(&db, file)[0];
        let checked = checked_class_tags(&db, class_loc);

        assert!(
            !checked
                .diagnostics
                .iter()
                .any(|(_, d)| matches!(d, TirTypeError::DuplicateSerializedKey { .. })),
            "a @sap.Skip'd field must not participate in serialized-key collisions"
        );
    }

    /// A plain duplicate field *name* (no aliasing) is left to `DuplicateField`
    /// (E0012); the new rule must not double-report it.
    #[test]
    fn duplicate_field_name_does_not_also_emit_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_class_tags};

        let mut db = make_db();
        let file = db.file(
            "dup_name_only.baml",
            "class Foo {\n  name string\n  name int\n}",
        );

        let class_loc = baml_compiler2_hir::item_data::file_classes(&db, file)[0];
        let checked = checked_class_tags(&db, class_loc);

        assert!(
            !checked
                .diagnostics
                .iter()
                .any(|(_, d)| matches!(d, TirTypeError::DuplicateSerializedKey { .. })),
            "pure duplicate field names are covered by DuplicateField, not DuplicateSerializedKey"
        );
    }

    /// Two enum variants sharing the same `@sap.Alias` value serialize to the same
    /// label — an unsatisfiable schema (B-649). Fires `DuplicateSerializedKey` with
    /// `is_enum: true`.
    #[test]
    fn duplicate_variant_alias_value_produces_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_enum_tags};

        let mut db = make_db();
        let file = db.file(
            "dup_variant_alias.baml",
            "enum E {\n  A @sap.Alias(\"x\")\n  B @sap.Alias(\"x\")\n}",
        );

        let enum_loc = baml_compiler2_hir::item_data::file_enums(&db, file)[0];
        let checked = checked_enum_tags(&db, enum_loc);

        let dups: Vec<_> = checked
            .diagnostics
            .iter()
            .filter(|(_, d)| {
                matches!(d, TirTypeError::DuplicateSerializedKey { key, is_enum: true } if key == "x")
            })
            .collect();
        assert_eq!(dups.len(), 1);
    }

    /// A plain variant name colliding with another variant's `@sap.Alias` also fires
    /// `DuplicateSerializedKey`.
    #[test]
    fn variant_name_vs_alias_produces_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_enum_tags};

        let mut db = make_db();
        let file = db.file(
            "variant_name_vs_alias.baml",
            "enum E {\n  Shared\n  B @sap.Alias(\"Shared\")\n}",
        );

        let enum_loc = baml_compiler2_hir::item_data::file_enums(&db, file)[0];
        let checked = checked_enum_tags(&db, enum_loc);

        let dups: Vec<_> = checked
            .diagnostics
            .iter()
            .filter(|(_, d)| {
                matches!(d, TirTypeError::DuplicateSerializedKey { key, is_enum: true } if key == "Shared")
            })
            .collect();
        assert_eq!(dups.len(), 1);
    }

    /// A variant whose `@sap.Alias` equals its OWN name is the sole occupant of that
    /// key — no collision.
    #[test]
    fn variant_alias_equals_own_name_has_no_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_enum_tags};

        let mut db = make_db();
        let file = db.file(
            "variant_alias_own_name.baml",
            "enum E {\n  A @sap.Alias(\"A\")\n  B\n}",
        );

        let enum_loc = baml_compiler2_hir::item_data::file_enums(&db, file)[0];
        let checked = checked_enum_tags(&db, enum_loc);

        assert!(
            !checked
                .diagnostics
                .iter()
                .any(|(_, d)| matches!(d, TirTypeError::DuplicateSerializedKey { .. })),
            "a variant aliased to its own name must not be flagged"
        );
    }

    /// A `@sap.Skip`'d variant is excluded from the serialized schema, so it cannot
    /// collide with another variant's key.
    #[test]
    fn skipped_variant_has_no_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_enum_tags};

        let mut db = make_db();
        let file = db.file(
            "skip_variant_no_collide.baml",
            "enum E {\n  A @sap.Alias(\"x\")\n  B @sap.Alias(\"x\") @sap.Skip\n}",
        );

        let enum_loc = baml_compiler2_hir::item_data::file_enums(&db, file)[0];
        let checked = checked_enum_tags(&db, enum_loc);

        assert!(
            !checked
                .diagnostics
                .iter()
                .any(|(_, d)| matches!(d, TirTypeError::DuplicateSerializedKey { .. })),
            "a @sap.Skip'd variant must not participate in serialized-key collisions"
        );
    }

    /// A plain duplicate variant *name* (no aliasing) is left to the duplicate
    /// variant check; the new rule must not double-report it.
    #[test]
    fn duplicate_variant_name_does_not_also_emit_field_alias_diagnostic() {
        use baml_compiler2_hir_ty::{diagnostics::TirTypeError, tags::checked_enum_tags};

        let mut db = make_db();
        let file = db.file("dup_variant_name_only.baml", "enum E {\n  A\n  A\n}");

        let enum_loc = baml_compiler2_hir::item_data::file_enums(&db, file)[0];
        let checked = checked_enum_tags(&db, enum_loc);

        assert!(
            !checked
                .diagnostics
                .iter()
                .any(|(_, d)| matches!(d, TirTypeError::DuplicateSerializedKey { .. })),
            "pure duplicate variant names are covered by the duplicate-variant check, \
             not DuplicateSerializedKey"
        );
    }

    /// Duplicate variants within an enum produce a DuplicateDefinition diagnostic.
    #[test]
    fn duplicate_variant_in_enum_produces_diagnostic() {
        use baml_compiler2_hir::{contributions::DefinitionKind, diagnostic::Hir2Diagnostic};

        let mut db = make_db();
        let file = db.file("dup_variant.baml", "enum Color { Red\nGreen\nRed }");

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();

        let dups: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d, Hir2Diagnostic::DuplicateDefinition { name, .. } if name == &Name::new("Red")))
            .collect();
        assert_eq!(dups.len(), 1);

        let Hir2Diagnostic::DuplicateDefinition { scope, sites, .. } = dups[0] else {
            panic!("expected DuplicateDefinition diagnostic");
        };
        assert_eq!(scope.as_ref().unwrap(), &Name::new("Color"));
        assert_eq!(sites.len(), 2);
        assert!(sites.iter().all(|s| s.kind == DefinitionKind::Variant));
    }

    /// Duplicate parameter names within a function signature — across any
    /// combination of positional and defaulted parameters — produce a
    /// `DuplicateDefinition` diagnostic.
    #[test]
    fn duplicate_function_param_produces_diagnostic() {
        use baml_compiler2_hir::{contributions::DefinitionKind, diagnostic::Hir2Diagnostic};

        let cases: &[(&str, &str, &str)] = &[
            (
                "positional/positional",
                "dup_param_pos_pos.baml",
                "function Foo(x: int, x: string) -> string { x }",
            ),
            (
                "positional/defaulted",
                "dup_param_pos_opt.baml",
                "function Foo(x: int, x: string = \"hi\") -> string { x }",
            ),
            (
                "defaulted/defaulted",
                "dup_param_opt_opt.baml",
                "function Foo(x: int = 0, x: string = \"hi\") -> string { x }",
            ),
        ];

        for (label, file_name, source) in cases {
            let mut db = make_db();
            let file = db.file(file_name, source);
            let index = file_semantic_index(&db, file);
            let diags = index.diagnostics();
            let dups: Vec<_> = diags
                .iter()
                .filter(|d| matches!(d, Hir2Diagnostic::DuplicateDefinition { name, .. } if name == &Name::new("x")))
                .collect();
            assert_eq!(
                dups.len(),
                1,
                "{label}: expected 1 duplicate diagnostic for 'x'"
            );
            let Hir2Diagnostic::DuplicateDefinition { scope, sites, .. } = dups[0] else {
                panic!("{label}: expected DuplicateDefinition diagnostic");
            };
            assert_eq!(scope.as_ref().unwrap(), &Name::new("Foo"), "{label}");
            assert_eq!(sites.len(), 2, "{label}");
            assert!(
                sites.iter().all(|s| s.kind == DefinitionKind::Parameter),
                "{label}: all sites should be Parameter kind"
            );
        }
    }

    #[test]
    fn duplicate_array_pattern_bindings_produce_hir_diagnostic() {
        use baml_compiler2_hir::diagnostic::Hir2Diagnostic;

        let mut db = make_db();
        let file = db.file(
            "dup_array_pattern.baml",
            r#"
function foo(xs: int[]) -> int {
  let [let x, let x] = xs else { return 0 };
  x
}
"#,
        );

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();
        assert!(diags.iter().any(
            |d| matches!(d, Hir2Diagnostic::DuplicatePatternBinding { name, .. } if name == &Name::new("x"))
        ));
    }

    #[test]
    fn duplicate_class_pattern_bindings_produce_hir_diagnostic() {
        use baml_compiler2_hir::diagnostic::Hir2Diagnostic;

        let mut db = make_db();
        let file = db.file(
            "dup_class_pattern.baml",
            r#"
class User {
  a int
  b int
}

function foo(user: User) -> int {
  let User { a: let x, b: let x } = user;
  x
}
"#,
        );

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();
        assert!(diags.iter().any(
            |d| matches!(d, Hir2Diagnostic::DuplicatePatternBinding { name, .. } if name == &Name::new("x"))
        ));
    }

    #[test]
    fn duplicate_chain_alias_and_inner_binding_produce_hir_diagnostic() {
        use baml_compiler2_hir::diagnostic::Hir2Diagnostic;

        let mut db = make_db();
        let file = db.file(
            "dup_chain_pattern.baml",
            r#"
class User {
  name string
}

function foo(user: User) -> string {
  let x: User { name: let x } = user;
  x
}
"#,
        );

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();
        assert!(diags.iter().any(
            |d| matches!(d, Hir2Diagnostic::DuplicatePatternBinding { name, .. } if name == &Name::new("x"))
        ));
    }

    #[test]
    fn shadowing_initializer_resolves_previous_binding() {
        use baml_compiler2_hir::scope::ScopeKind;
        use text_size::TextSize;

        let mut db = make_db();
        let file = db.file(
            "initializer_shadow.baml",
            "function foo() -> int {\n  let x = 1;\n  let x = x + 1;\n  x\n}",
        );

        let index = file_semantic_index(&db, file);
        let function_scope = index
            .scopes
            .iter()
            .enumerate()
            .find_map(|(idx, scope)| {
                matches!(scope.kind, ScopeKind::Function)
                    .then_some(baml_compiler2_hir::scope::FileScopeId::new(idx as u32))
            })
            .expect("function scope");
        let x_bindings = index.scope_bindings[function_scope.index() as usize]
            .bindings
            .iter()
            .filter(|binding| binding.name == Name::new("x"))
            .collect::<Vec<_>>();
        assert_eq!(x_bindings.len(), 2);

        let text = file.text(&db);
        let init_x_offset = TextSize::from(text.find("x + 1").expect("initializer x") as u32);
        let use_scope = index.scope_at_offset(init_x_offset, Some(&Name::new("foo")));
        let resolved = index
            .visible_binding_at(use_scope, init_x_offset, &Name::new("x"))
            .expect("initializer x should resolve");

        assert_eq!(
            index
                .local_binding(resolved)
                .expect("initializer x should resolve to a local binding")
                .site,
            x_bindings[0].site
        );
    }

    #[test]
    fn lambda_does_not_capture_its_own_nested_block_binding() {
        use baml_compiler2_hir::scope::ScopeKind;

        let mut db = make_db();
        let file = db.file(
            "lambda_local_block.baml",
            "function foo() -> int {\n  let f = () -> int {\n    { let x = 1; x }\n  };\n  f()\n}",
        );

        let index = file_semantic_index(&db, file);
        let lambda_scope = index
            .scopes
            .iter()
            .enumerate()
            .find_map(|(idx, scope)| {
                matches!(scope.kind, ScopeKind::Lambda)
                    .then_some(baml_compiler2_hir::scope::FileScopeId::new(idx as u32))
            })
            .expect("lambda scope");

        assert!(
            index.scope_bindings[lambda_scope.index() as usize]
                .captures
                .is_empty(),
            "lambda-local block binding should not be recorded as a capture"
        );
    }

    #[test]
    fn lambda_default_capture_is_owned_by_lambda_scope() {
        use baml_compiler2_hir::scope::ScopeKind;

        let mut db = make_db();
        let file = db.file(
            "lambda_default_capture.baml",
            "function foo() -> int {\n  let seed = 1;\n  let f = (x: int = seed) -> int { x };\n  f()\n}",
        );

        let index = file_semantic_index(&db, file);
        let lambda_scope = index
            .scopes
            .iter()
            .enumerate()
            .find_map(|(idx, scope)| {
                matches!(scope.kind, ScopeKind::Lambda)
                    .then_some(baml_compiler2_hir::scope::FileScopeId::new(idx as u32))
            })
            .expect("lambda scope");

        let captures = &index.scope_bindings[lambda_scope.index() as usize].captures;
        assert!(
            captures.iter().any(|(name, _)| name == &Name::new("seed")),
            "lambda default should record `seed` as a lambda capture, got: {captures:?}"
        );
    }

    /// A `let` inside a while body must not share the enclosing function's
    /// scope. The body is an `Expr::Block` which pushes its own scope, so
    /// the inner `let x = 99` must register in that scope, not the function
    /// scope.
    ///
    /// This test pins the desired invariant. Without `Stmt::While` walking the
    /// body inside its own block scope, find-references / rename / capture
    /// analysis would walk ancestors from the wrong starting scope.
    #[test]
    fn while_body_let_lives_in_inner_scope() {
        use baml_compiler2_hir::scope::ScopeKind;
        use text_size::TextSize;

        let mut db = make_db();
        let file = db.file(
            "while_scope.baml",
            "function foo() -> int {\n  let x = 1;\n  let once = true;\n  while (once) {\n    let x = 99;\n    once = false;\n  };\n  x\n}",
        );

        let index = file_semantic_index(&db, file);

        // Locate the function scope.
        let function_scope = index
            .scopes
            .iter()
            .enumerate()
            .find_map(|(idx, scope)| {
                matches!(scope.kind, ScopeKind::Function)
                    .then_some(baml_compiler2_hir::scope::FileScopeId::new(idx as u32))
            })
            .expect("function scope");

        // Find the offset of the inner `x = 99` token.
        let text = file.text(&db);
        let inner_x_decl = text.find("x = 99").expect("inner x decl");
        let inner_x_offset = TextSize::from(inner_x_decl as u32);

        let scope_at_inner = index.scope_at_offset(inner_x_offset, Some(&Name::new("foo")));
        assert_ne!(
            scope_at_inner, function_scope,
            "inner `let x = 99` inside while body must resolve to a non-function scope; got function scope"
        );

        // The inner binding must register in some descendant of the function
        // scope, not the function scope itself.
        let inner_bindings = index.scope_bindings[scope_at_inner.index() as usize]
            .bindings
            .iter()
            .filter(|b| b.name == Name::new("x"))
            .count();
        assert!(
            inner_bindings >= 1,
            "inner scope must contain the inner `x` binding"
        );

        // The outer `x = 1` binding must remain in the function scope.
        let outer_x_in_function = index.scope_bindings[function_scope.index() as usize]
            .bindings
            .iter()
            .filter(|b| b.name == Name::new("x"))
            .count();
        assert_eq!(
            outer_x_in_function, 1,
            "outer `let x = 1` must stay in function scope; got {} `x` bindings",
            outer_x_in_function
        );
    }

    /// Verify the HIR scope tree contains Block, MatchArm, CatchClause, and
    /// CatchArm scope kinds nested under a Function. A future regression
    /// that drops one of these kinds (e.g. a refactor that name-keys some
    /// lookup and "doesn't need" the explicit scope) will fail this test
    /// loudly.
    #[test]
    fn scope_tree_includes_block_match_catch_kinds() {
        use baml_compiler2_hir::scope::ScopeKind;

        let mut db = make_db();
        let file = db.file(
            "scope_kinds.baml",
            r#"function f(x: int) -> int {
  let _local = 1
  {
    let _block_local = 2
  }
  let _matched = match (x) {
    n => n
    _ => 0
  }
  try {
    1
  } catch (e) {
    _ => 2
  }
}"#,
        );

        let index = file_semantic_index(&db, file);

        // Each kind must appear at least once.
        let kinds: Vec<&ScopeKind> = index.scopes.iter().map(|s| &s.kind).collect();
        let has_kind = |kind: ScopeKind| {
            kinds
                .iter()
                .any(|k| std::mem::discriminant(*k) == std::mem::discriminant(&kind))
        };

        assert!(
            has_kind(ScopeKind::Function),
            "scope tree missing Function scope; kinds = {:?}",
            kinds
        );
        assert!(
            has_kind(ScopeKind::Block),
            "scope tree missing Block scope; kinds = {:?}",
            kinds
        );
        assert!(
            has_kind(ScopeKind::MatchArm),
            "scope tree missing MatchArm scope; kinds = {:?}",
            kinds
        );
        assert!(
            has_kind(ScopeKind::CatchClause),
            "scope tree missing CatchClause scope; kinds = {:?}",
            kinds
        );
        assert!(
            has_kind(ScopeKind::CatchArm),
            "scope tree missing CatchArm scope; kinds = {:?}",
            kinds
        );
    }

    /// A field and a method with the same name in a class produce a cross-kind diagnostic.
    #[test]
    fn field_method_same_name_produces_cross_kind_diagnostic() {
        use baml_compiler2_hir::{contributions::DefinitionKind, diagnostic::Hir2Diagnostic};

        let mut db = make_db();
        let file = db.file(
            "cross_kind.baml",
            "class Foo {\n  bar string\n  function bar(self) -> string { client: \"openai/gpt-4o-mini\"\nprompt: `hi` }\n}",
        );

        let index = file_semantic_index(&db, file);
        let diags = index.diagnostics();

        let dups: Vec<_> = diags
            .iter()
            .filter(|d| matches!(d, Hir2Diagnostic::DuplicateDefinition { name, .. } if name == &Name::new("bar")))
            .collect();
        assert_eq!(dups.len(), 1, "Expected cross-kind duplicate for 'bar'");

        let Hir2Diagnostic::DuplicateDefinition { scope, sites, .. } = dups[0] else {
            panic!("expected DuplicateDefinition diagnostic");
        };
        assert_eq!(scope.as_ref().unwrap(), &Name::new("Foo"));
        assert_eq!(sites.len(), 2);
        let kinds: Vec<_> = sites.iter().map(|s| s.kind).collect();
        assert!(kinds.contains(&DefinitionKind::Field));
        assert!(kinds.contains(&DefinitionKind::Method));
    }

    #[test]
    fn user_rust_items_are_allowed_while_builtin_and_baml_runtime_remain_rejected() {
        use baml_base::RustPayloadKind;
        use baml_compiler_diagnostics::DiagnosticId;
        use baml_compiler2_hir::{
            diagnostic::Hir2Diagnostic,
            item_data::{class_data, file_classes},
        };

        let mut db = make_db();
        let file = db.file(
            "user_rust_items.baml",
            r#"
class MyError {
    msg string
}

rust class ForeignHandle {}

rust function deep_copy<T>(value: T) -> T throws MyError

rust function bad_default(x: int = 1) -> int

rust "baml_runtime" function reserved_fn() -> int

rust "baml_runtime" class ReservedClass {}

builtin function intrinsic_fn() -> int
"#,
        );

        let file_id = file.file_id(&db);
        let index = file_semantic_index(&db, file);

        // `rust class` and `rust function` are unlocked in ordinary packages.
        assert!(
            !index.diagnostics().iter().any(|diag| matches!(
                diag,
                Hir2Diagnostic::BuiltinOnlySyntax { feature, .. }
                    if feature == "rust function" || feature == "rust class"
            )),
            "user rust function/class must be allowed: {:#?}",
            index.diagnostics()
        );

        // Non-stdlib `rust class`es are forced to `RustPayloadKind::Foreign`.
        let handle_loc = *file_classes(&db, file)
            .iter()
            .find(|&&loc| class_data(&db, loc).name.as_str() == "ForeignHandle")
            .expect("ForeignHandle");
        assert_eq!(
            class_data(&db, handle_loc).rust_type,
            Some(RustPayloadKind::Foreign)
        );

        // `builtin function` remains strictly stdlib-only.
        assert!(index.diagnostics().iter().any(|diag| matches!(
            diag,
            Hir2Diagnostic::BuiltinOnlySyntax { feature, .. } if feature == "builtin function"
        )));

        let rendered: Vec<_> = index
            .diagnostics()
            .iter()
            .map(|d| d.to_diagnostic(file_id))
            .collect();

        // `rust "baml_runtime"` is rejected with E0193 on both functions and classes.
        let baml_runtime_errors: Vec<_> = rendered
            .iter()
            .filter(|d| d.id == DiagnosticId::InvalidRustCrateName)
            .collect();
        assert_eq!(
            baml_runtime_errors.len(),
            2,
            "expected E0193 for both `rust \"baml_runtime\"` items: {rendered:#?}"
        );
        assert!(
            baml_runtime_errors
                .iter()
                .all(|d| d.message.contains("baml_runtime")),
            "{baml_runtime_errors:#?}"
        );

        // Parameter defaults on user `rust function` remain rejected with E0191.
        assert!(
            rendered
                .iter()
                .any(|d| d.id == DiagnosticId::RustFunctionDefault),
            "expected E0191 on defaulted rust function param: {rendered:#?}"
        );

        // Stdlib-only throws whitelist is lifted for user `rust function`s (`throws MyError`).
        assert!(
            !rendered
                .iter()
                .any(|d| d.id == DiagnosticId::ThrowsContractViolation),
            "user rust function should allow user error types in throws: {rendered:#?}"
        );
    }

    #[test]
    fn a_block_attribute_before_a_function_is_a_parse_error() {
        use baml_compiler2_hir::diagnostic::Hir2Diagnostic;

        // A `@@` attribute is written inside the body of the declaration it
        // describes; before a function it describes nothing, so the parser
        // reports it and HIR never sees an attribute to reject.
        let mut db = make_db();
        let file = db.file(
            "user_function_attr.baml",
            "@@internal.uses(vm)\nfunction helper(value: string) -> string {\n  value\n}",
        );

        let errors = baml_parser::typed_parse_errors(&db, file);
        assert!(
            errors.iter().any(|error| matches!(
                error,
                baml_parser::ParseError::InvalidSyntax { message, .. }
                    if message.contains("`@@` attribute is written inside the body")
            )),
            "{errors:?}"
        );
        let index = file_semantic_index(&db, file);
        assert!(
            index
                .diagnostics()
                .iter()
                .all(|diag| !matches!(diag, Hir2Diagnostic::UnknownAttribute { .. })),
            "the attribute never reaches HIR"
        );
    }

    #[test]
    fn builtin_http_file_has_no_phase1_contract_diagnostics() {
        let db = make_db();
        let builtin = baml_compiler2_hir::compiler2_all_files(&db)
            .into_iter()
            .find(|file| {
                db.file_location(*file) == std::path::Path::new("<builtin>/baml/http/http.baml")
            })
            .expect("expected builtin http file");

        let index = file_semantic_index(&db, builtin);
        assert!(
            index.diagnostics().is_empty(),
            "expected builtin http file to be phase1-clean, got: {:?}",
            index.diagnostics()
        );
    }

    // ── Namespace derivation from folders ────────────────────────────────

    #[test]
    fn file_package_is_named_by_the_folders() {
        use baml_compiler2_hir::file_package::file_package;

        for (path, namespace) in [
            ("main.baml", ""),
            ("llm/client.baml", "llm"),
            ("llm/openai/client.baml", "llm.openai"),
            ("_models/account.baml", ""),
            ("llm/_helpers/utils.baml", "llm"),
            ("_a/llm/_b/_c/openai/client.baml", "llm.openai"),
        ] {
            let mut db = make_db();
            let file = db.file(path, "class Foo {}");

            let pkg_info = file_package(&db, file);
            assert_eq!(
                baml_compiler2_hir_ty::render::Viewpoint::canonical(&db)
                    .display_package(pkg_info.root),
                "user"
            );
            assert_eq!(
                pkg_info
                    .namespace_path
                    .iter()
                    .map(Name::as_str)
                    .collect::<Vec<_>>()
                    .join("."),
                namespace,
                "{path}"
            );
        }
    }

    /// A folder is reported when no name can reach what is in it, and only
    /// then: `root.<folder>.Thing` has to resolve for every accepted name.
    #[test]
    fn a_folder_is_misnamed_exactly_when_its_path_does_not_resolve() {
        use baml_compiler2_hir::folder_names::misnamed_folders;

        // Every word the lexer knows, read from its own token table, so a new
        // keyword is tried without being listed here; and some that are none.
        let words = baml_syntax::token::TokenKind::ALL
            .iter()
            .map(|kind| kind.describe().trim_matches('`'))
            .filter(|text| text.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
            .chain(["oauth", "Upper", "v2", "2v", "my-prompts"]);
        let mut refused = Vec::new();
        for word in words {
            // `_` starts a folder that is no namespace.
            if word.starts_with('_') {
                continue;
            }
            let mut db = make_db();
            // Not directly in the package, where generated clients have
            // modules of their own.
            db.file(format!("outer/{word}/thing.baml"), "class Thing { x int }");
            db.file(
                "main.baml",
                &format!("function f(t: root.outer.{word}.Thing) -> int {{ t.x }}"),
            );
            let package = db.workspace_root().unwrap();
            let misnamed = !misnamed_folders(&db, package).is_empty();
            let source = format!("function f(t: root.outer.{word}.Thing) -> int {{ 1 }}");
            let parses = baml_parser::parse(&source).errors.is_empty();
            assert_eq!(misnamed, !parses || word == "root", "{word}");
            if misnamed {
                refused.push(word);
            } else {
                baml_db::assert_no_diagnostic_errors(&db);
            }
        }
        refused.sort_unstable();
        assert_eq!(
            refused.join(" "),
            "2v break catch catch_all continue defer else extends for generator if \
             implement implements in instanceof is let match my-prompts requires \
             retry_policy return template_string test testset throw throws while"
        );
    }

    /// Files in llm/ are in a separate namespace from root files.
    #[test]
    fn namespace_items_separate_for_ns_folder() {
        let mut db = make_db();
        let _root_file = db.file("main.baml", "class Config { key string }");
        let _ns_file = db.file("llm/models.baml", "class Response { text string }");

        let user_pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, user_pkg_id);

        // Root namespace should have Config but not Response
        let root_ns = items.namespaces.get(&vec![]).expect("root namespace");
        assert!(root_ns.types.contains_key(&Name::new("Config")));
        assert!(!root_ns.types.contains_key(&Name::new("Response")));

        // "llm" namespace should have Response but not Config
        let llm_ns = items
            .namespaces
            .get(&vec![Name::new("llm")])
            .expect("llm namespace");
        assert!(llm_ns.types.contains_key(&Name::new("Response")));
        assert!(!llm_ns.types.contains_key(&Name::new("Config")));
    }

    /// Same symbol name in different namespaces does NOT conflict.
    #[test]
    fn same_name_different_namespaces_no_conflict() {
        let mut db = make_db();
        let _f1 = db.file("llm/types.baml", "class Response { text string }");
        let _f2 = db.file("http/types.baml", "class Response { status int }");

        let user_pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, user_pkg_id);

        // No conflicts — different namespaces
        assert!(
            items.conflicts().is_empty(),
            "Same name in different namespaces should not conflict"
        );

        // Both namespaces have their own Response
        let llm_ns = items
            .namespaces
            .get(&vec![Name::new("llm")])
            .expect("llm namespace");
        assert!(llm_ns.types.contains_key(&Name::new("Response")));

        let http_ns = items
            .namespaces
            .get(&vec![Name::new("http")])
            .expect("http namespace");
        assert!(http_ns.types.contains_key(&Name::new("Response")));
    }

    /// Namespace name shadowing a root declaration is detected.
    #[test]
    fn namespace_shadows_root_declaration() {
        use baml_compiler2_hir::package::package_items;

        let mut db = make_db();
        let _root = db.file("main.baml", "class foo { x int }");
        db.file("foo/stuff.baml", "class Bar { y string }");
        db.file("foo/deeper/stuff.baml", "class Bar { y string }");
        // Its files belong to the root namespace, so there is no `foo` here.
        db.file("_foo/stuff.baml", "class Baz { y string }");

        let user_pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, user_pkg_id);

        assert_eq!(
            items.shadows().len(),
            1,
            "Expected 1 shadow, got: {:?}",
            items.shadows()
        );
        assert_eq!(items.shadows()[0].ns_name, Name::new("foo"));
        assert_eq!(
            items.shadows()[0].to_diagnostic(&db).message,
            "`foo` is both a root-level class and the namespace `foo/`"
        );
    }

    /// No shadow when namespace name doesn't collide with root declarations.
    #[test]
    fn no_shadow_when_names_distinct() {
        use baml_compiler2_hir::package::package_items;

        let mut db = make_db();
        let _root = db.file("main.baml", "class Config { x int }");
        let _ns = db.file("llm/stuff.baml", "class Model { y string }");

        let user_pkg_id = db.workspace_root().unwrap();
        let items = package_items(&db, user_pkg_id);

        assert!(
            items.shadows().is_empty(),
            "No shadow expected when names are distinct"
        );
    }

    // ── 9. Function signatures ──────────────────────────────────────────────

    #[test]
    fn function_signature_tracks_default_presence_not_default_expression() {
        let mut db = make_db();
        let file = db.file(
            "defaults.baml",
            "function f(required: string, optional: int = 41) -> string { return required; }",
        );

        let loc = find_function_loc(&db, file, "f");
        let sig_before = function_signature(&db, loc);
        assert!(!sig_before.params[0].has_default);
        assert!(sig_before.params[1].has_default);

        let defaults_before = function_parameter_defaults(&db, loc);
        assert!(defaults_before.param_default(0).is_none());
        let default_before = defaults_before
            .param_default(1)
            .expect("optional parameter default");
        assert_eq!(
            defaults_before
                .defaults
                .exprs
                .display_expr(default_before.expr.expr()),
            "41"
        );

        file.set_text(&mut db).to(
            "function f(required: string, optional: int = 42) -> string { return required; }"
                .to_string(),
        );

        let loc = find_function_loc(&db, file, "f");
        let sig_after = function_signature(&db, loc);
        assert_eq!(sig_before, sig_after);

        let defaults_after = function_parameter_defaults(&db, loc);
        let default_after = defaults_after
            .param_default(1)
            .expect("optional parameter default");
        assert_eq!(
            defaults_after
                .defaults
                .exprs
                .display_expr(default_after.expr.expr()),
            "42"
        );
    }

    // ── 10. Elaborated function signatures ──────────────────────────────────

    #[test]
    fn function_type_throws_immediate_callback_param_opens() {
        let mut db = make_db();
        let file = db.file(
            "callback.baml",
            "function direct(cb: (value: int) -> string) -> string { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(&db, find_function_loc(&db, file, "direct"));

        assert!(sig.user_generic_params.is_empty());
        assert_eq!(
            sig.synthetic_effect_params,
            vec![Name::new("__effect_param_0")]
        );
        assert_eq!(
            sig.params[0].ty.to_string(),
            "(value: int) -> string throws __effect_param_0"
        );
    }

    /// An optional callback parameter is a callback root too: the `?` is a
    /// call-site shape, not a nesting that hides the slot, so its omitted
    /// throws opens exactly like the immediate form.
    #[test]
    fn function_type_throws_optional_callback_param_opens() {
        let mut db = make_db();
        let file = db.file(
            "callback.baml",
            "function opt(cb: ((value: int) -> string)?) -> string { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(&db, find_function_loc(&db, file, "opt"));

        assert!(sig.user_generic_params.is_empty());
        assert_eq!(
            sig.synthetic_effect_params,
            vec![Name::new("__effect_param_0")]
        );
        assert_eq!(
            sig.params[0].ty.to_string(),
            "((value: int) -> string throws __effect_param_0)?"
        );
    }

    /// `T | null` denotes the same type as `T?`, so the longhand spelling of
    /// an optional callback opens identically.
    #[test]
    fn function_type_throws_null_union_callback_param_opens() {
        let mut db = make_db();
        let file = db.file(
            "callback.baml",
            "function opt(cb: ((value: int) -> string) | null) -> string { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(&db, find_function_loc(&db, file, "opt"));

        assert_eq!(
            sig.synthetic_effect_params,
            vec![Name::new("__effect_param_0")]
        );
        assert_eq!(
            sig.params[0].ty.to_string(),
            "((value: int) -> string throws __effect_param_0) | null"
        );
    }

    /// A class field is not a callback root — a stored callback has no single
    /// call site to instantiate an effect against, so `?` does not open it.
    #[test]
    fn function_type_throws_optional_class_field_stays_closed() {
        let mut db = make_db();
        let file = db.file(
            "holder.baml",
            "class Holder {\n  cb ((value: int) -> string)?\n}\nfunction take(h: Holder) -> string { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(&db, find_function_loc(&db, file, "take"));

        assert!(sig.synthetic_effect_params.is_empty());
    }

    #[test]
    fn function_type_throws_alias_hidden_callback_stays_closed() {
        let mut db = make_db();
        let file = db.file(
            "alias_hidden.baml",
            "type Handler = (value: int) -> string throws never\nfunction use_alias(cb: Handler) -> string { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(&db, find_function_loc(&db, file, "use_alias"));

        assert!(sig.synthetic_effect_params.is_empty());
        assert_eq!(sig.params[0].ty.to_string(), "Handler");
    }

    /// A nested callback position is NOT opened to an effect parameter — only the
    /// immediate parameter root is (rule 4). The nested omitted throws is left
    /// unfilled; TIR lowering rejects it (`FunctionTypeMissingThrows`, E0151).
    #[test]
    fn function_type_throws_nested_callback_position_left_unfilled() {
        let mut db = make_db();
        let file = db.file(
            "nested.baml",
            "function nested(cb: ((value: int) -> string) -> string) -> string { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(&db, find_function_loc(&db, file, "nested"));

        assert_eq!(
            sig.synthetic_effect_params,
            vec![Name::new("__effect_param_0")]
        );
        assert_eq!(
            sig.params[0].ty.to_string(),
            "((value: int) -> string) -> string throws __effect_param_0"
        );
    }

    /// Return position is not an argument position, so rule 4 does not apply: the
    /// omitted throws is left unfilled for TIR to reject (rule 5, E0151).
    #[test]
    fn function_type_throws_return_position_left_unfilled() {
        let mut db = make_db();
        let file = db.file(
            "returns_fn.baml",
            "function returns_handler() -> (value: int) -> string { return \"ok\"; }",
        );

        let sig =
            elaborated_function_signature(&db, find_function_loc(&db, file, "returns_handler"));

        assert!(sig.synthetic_effect_params.is_empty());
        assert_eq!(
            sig.return_type.as_ref().expect("return type").to_string(),
            "(value: int) -> string"
        );
    }

    /// A returned function type's callback parameters do not open effect
    /// parameters either — the whole return type passes through untouched.
    #[test]
    fn function_type_throws_return_position_callbacks_left_unfilled() {
        let mut db = make_db();
        let file = db.file(
            "returns_wrapper.baml",
            "function returns_wrapper() -> ((value: int) -> string) -> string { return \"ok\"; }",
        );

        let sig =
            elaborated_function_signature(&db, find_function_loc(&db, file, "returns_wrapper"));

        assert!(sig.synthetic_effect_params.is_empty());
        assert_eq!(
            sig.return_type.as_ref().expect("return type").to_string(),
            "((value: int) -> string) -> string"
        );
    }

    #[test]
    fn function_type_throws_return_position_preserves_explicit_throws() {
        let mut db = make_db();
        let file = db.file(
            "returns_explicit_wrapper.baml",
            "function returns_explicit_wrapper() -> ((value: int) -> string throws string) -> string throws never { return \"ok\"; }",
        );

        let sig = elaborated_function_signature(
            &db,
            find_function_loc(&db, file, "returns_explicit_wrapper"),
        );

        assert!(sig.synthetic_effect_params.is_empty());
        assert_eq!(
            sig.return_type.as_ref().expect("return type").to_string(),
            "((value: int) -> string throws string) -> string throws never"
        );
    }

    #[test]
    fn function_type_throws_method_immediate_callback_param_opens() {
        let mut db = make_db();
        let file = db.file(
            "method_callback.baml",
            "class Box<T> {\n  value T\n  function run(cb: (value: T) -> string) -> string { return \"ok\"; }\n}",
        );

        let sig = elaborated_function_signature(&db, find_method_loc(&db, file, "Box", "run"));

        assert!(sig.user_generic_params.is_empty());
        assert_eq!(
            sig.synthetic_effect_params,
            vec![Name::new("__effect_param_0")]
        );
        assert_eq!(
            sig.params[0].ty.to_string(),
            "(value: T) -> string throws __effect_param_0"
        );
    }

    // ── 10. Early-cutoff: comment-only change ─────────────────────────────────

    /// Changing a comment in a file re-runs `file_semantic_index` (no_eq) and
    /// `namespace_items` (since it depends on file data), but because
    /// `namespace_items` produces the same result (PartialEq), `package_items`
    /// should NOT re-run — that's the Salsa early-cutoff.
    ///
    /// Query chain:
    ///   file_semantic_index (no_eq, always re-runs)
    ///     → namespace_items (re-runs, same result → early cutoff fires)
    ///       → package_items (skipped — no change detected upstream)
    #[test]
    fn comment_change_early_cutoff_skips_package_items() {
        use std::sync::{Arc, Mutex};

        let events = Arc::new(Mutex::new(Vec::<salsa::Event>::new()));
        let mut db = {
            let events = events.clone();
            let mut db = ProjectDatabase::new_with_event_callback(Box::new(move |e| {
                events.lock().unwrap().push(e);
            }));
            db.workspace(std::path::Path::new("."));
            db
        };

        let file = db.file("comment.baml", "class Foo {}");

        // First run: prime all caches.
        {
            let pkg_id = db.workspace_root().unwrap();
            let _ = package_items(&db, pkg_id);
        }

        // Add a comment — semantic symbol content unchanged.
        file.set_text(&mut db)
            .to("// a comment\nclass Foo {}".to_string());

        // Second run: collect executed queries.
        events.lock().unwrap().clear();
        {
            let pkg_id = db.workspace_root().unwrap();
            let _ = package_items(&db, pkg_id);
        }

        let executed: Vec<String> = {
            let guard = events.lock().unwrap();
            guard
                .iter()
                .filter_map(|e| {
                    if let salsa::EventKind::WillExecute { database_key } = &e.kind {
                        let name = (&db as &dyn salsa::Database)
                            .ingredient_debug_name(database_key.ingredient_index());
                        Some(name.to_string())
                    } else {
                        None
                    }
                })
                .collect()
        };

        // file_semantic_index must re-run (it's no_eq — always re-runs on change)
        assert!(
            executed.iter().any(|s| s.contains("file_semantic_index")),
            "file_semantic_index should re-run after file change. Got: {:?}",
            executed
        );

        // namespace_items re-runs because it depends on file_semantic_index indirectly,
        // but it produces the same result → triggers early-cutoff for dependents.

        // package_items should NOT re-run — early-cutoff from namespace_items's PartialEq.
        assert!(
            !executed.iter().any(|s| s.contains("package_items")),
            "package_items should NOT re-run on comment-only change (early cutoff). Got: {:?}",
            executed
        );
    }

    /// A `//baml:` directive between an item's `///` doc and its declaration
    /// is part of the declaration, not a comment: the doc stays attached.
    /// Every documented native in the stdlib has this shape (`/// …`, then
    /// `//baml:mut_self`, then `function push(…)`). An ordinary `// …` line
    /// there is trivia, as in Rust: the doc lines on either side of it are
    /// one docstring.
    #[test]
    fn a_directive_between_doc_and_declaration_keeps_the_doc() {
        let mut db = make_db();
        let src = r##"/// Directed.
//baml:vm
function directed(x: int) -> int { x }

/// Before.
//baml:vm
/// After.
function spanning(x: int) -> int { x }

/// Not detached.
// an ordinary comment
function detached(x: int) -> int { x }

class Holder {
  n int

  /// The method's own doc.
  //baml:mut_self
  function method(self) -> int { 1 }
}
"##;
        let file = db.file("directives.baml", src);
        let doc = |loc| {
            baml_compiler2_hir::item_data::function_data(&db, loc)
                .docstring
                .clone()
        };

        assert_eq!(
            doc(find_function_loc(&db, file, "directed")).as_deref(),
            Some("Directed.")
        );
        assert_eq!(
            doc(find_function_loc(&db, file, "spanning")).as_deref(),
            Some("Before.\nAfter.")
        );
        assert_eq!(
            doc(find_function_loc(&db, file, "detached")).as_deref(),
            Some("Not detached.")
        );
        assert_eq!(
            doc(find_method_loc(&db, file, "Holder", "method")).as_deref(),
            Some("The method's own doc.")
        );
    }

    /// Every item kind's name span (and the config kinds' full spans) must
    /// slice to exactly the identifier written in source, and the docstrings
    /// added for type aliases and free `implements … for …` blocks must
    /// survive lowering. Locks the item-tree source-map plumbing end to end.
    #[test]
    fn item_source_maps_carry_name_spans_and_docstrings() {
        use baml_compiler2_hir::item_data;

        let mut db = make_db();
        let src = r##"/// Alias docs.
type MyAlias = string

class MyClass { name string }

enum MyEnum { A }

interface MyIface {
  function m(self) -> int
}

/// Impl docs.
implements MyIface for MyClass {
  function m(self) -> int { 1 }
}

function MyTemplate(x: string) -> string { `${x}` }

const MyClient = openai.ResponsesClient.new(model = "gpt-4o-mini");

function target() -> int { 1 }
"##;
        let file = db.file("spans.baml", src);
        let text = |range: text_size::TextRange| {
            &src[usize::from(range.start())..usize::from(range.end())]
        };

        // Select by name so the assertions don't depend on enumeration order.
        let alias = *item_data::file_type_aliases(&db, file)
            .iter()
            .find(|&&a| item_data::type_alias_data(&db, a).name.as_str() == "MyAlias")
            .unwrap();
        assert_eq!(
            text(item_data::type_alias_source_map(&db, alias).name_span),
            "MyAlias"
        );
        assert_eq!(
            item_data::type_alias_data(&db, alias).docstring.as_deref(),
            Some("Alias docs.")
        );

        let class = *item_data::file_classes(&db, file)
            .iter()
            .find(|&&c| item_data::class_data(&db, c).name.as_str() == "MyClass")
            .unwrap();
        assert_eq!(
            text(item_data::class_source_map(&db, class).name_span),
            "MyClass"
        );

        let enum_loc = *item_data::file_enums(&db, file)
            .iter()
            .find(|&&e| item_data::enum_data(&db, e).name.as_str() == "MyEnum")
            .unwrap();
        assert_eq!(
            text(item_data::enum_source_map(&db, enum_loc).name_span),
            "MyEnum"
        );

        let iface = *item_data::file_interfaces(&db, file)
            .iter()
            .find(|&&i| item_data::interface_data(&db, i).name.as_str() == "MyIface")
            .unwrap();
        assert_eq!(
            text(item_data::interface_source_map(&db, iface).name_span),
            "MyIface"
        );

        let template = *item_data::file_functions(&db, file)
            .iter()
            .find(|&&f| item_data::function_data(&db, f).name.as_str() == "MyTemplate")
            .unwrap();
        assert_eq!(
            text(item_data::function_source_map(&db, template).name_span),
            "MyTemplate"
        );

        // A global name span comes from the let source map.
        let find_let = |name: &str| {
            *item_data::file_lets(&db, file)
                .iter()
                .find(|&&l| item_data::let_data(&db, l).name.as_str() == name)
                .unwrap()
        };
        assert_eq!(
            text(item_data::let_source_map(&db, find_let("MyClient")).name_span),
            "MyClient"
        );

        // The `implements … for …` block is for same-file `MyClass`, so the
        // class finds it; written out-of-body, it keeps its docstring (the
        // old class-merging fold dropped it).
        let class_impl = *item_data::class_impls(&db, class)
            .first()
            .expect("MyClass has an impl");
        assert_eq!(
            item_data::impl_block_data(&db, class_impl)
                .docstring
                .as_deref(),
            Some("Impl docs.")
        );

        let file_b = db.file(
            "spans_b.baml",
            "/// Free impl docs.\nimplements MyIface for int {\n  function m(self) -> int { 2 }\n}\n",
        );
        let free_impl = *item_data::file_impls(&db, file_b).first().unwrap();
        assert_eq!(
            item_data::impl_block_data(&db, free_impl)
                .docstring
                .as_deref(),
            Some("Free impl docs.")
        );
    }

    #[test]
    fn rust_crate_inheritance_and_effective_crates() {
        use baml_base::{RustDirective, RustDirectives};
        use baml_compiler2_hir::item_data::{class_data, file_classes, function_data};

        let mut db = make_db();
        let file = db.file(
            "crates.baml",
            r#"
//rust:async
rust "http" function top_get(url: string) -> string

//rust:allow_object_writes
rust function top_bare() -> int

builtin function top_intrinsic() -> int

rust "http" class Response {
    rust function status(self) -> int
    //rust:async
    rust function new() -> Response
    rust "net" function dial() -> int
    rust "http" function explicit_match(self) -> int
    function baml_helper(self) -> int {
        1
    }
}

rust class BareClass {
    rust function bare_self(self) -> int
    rust "default" function explicit_default_self(self) -> int
    rust "other" function static_override() -> int
}

class PlainClass {
    rust "http" function plain_self(self) -> int
    rust function plain_bare(self) -> int
}
"#,
        );

        let find_class = |name: &str| {
            let loc = *file_classes(&db, file)
                .iter()
                .find(|&&loc| class_data(&db, loc).name.as_str() == name)
                .unwrap_or_else(|| panic!("missing class {name}"));
            class_data(&db, loc)
        };

        assert_eq!(find_class("Response").rust_crate.as_deref(), Some("http"));
        assert_eq!(find_class("BareClass").rust_crate, None);
        assert_eq!(find_class("PlainClass").rust_crate, None);

        let top_get = function_data(&db, find_function_loc(&db, file, "top_get"));
        assert_eq!(top_get.rust_crate.as_deref(), Some("http"));
        assert_eq!(
            top_get.directives,
            RustDirectives::NONE
                .with(RustDirective::Async)
                .with(RustDirective::ObjectWrites),
            "an async function may also write objects"
        );

        let top_bare = function_data(&db, find_function_loc(&db, file, "top_bare"));
        assert_eq!(top_bare.rust_crate, None);
        assert_eq!(
            top_bare.directives,
            RustDirectives::NONE.with(RustDirective::ObjectWrites)
        );

        let top_intrinsic = function_data(&db, find_function_loc(&db, file, "top_intrinsic"));
        assert_eq!(top_intrinsic.rust_crate, None);
        assert_eq!(top_intrinsic.directives, RustDirectives::NONE);

        // Class -> method inheritance on `rust "http" class Response`
        let status = function_data(&db, find_method_loc(&db, file, "Response", "status"));
        assert_eq!(status.rust_crate.as_deref(), Some("http"));

        let new_fn = function_data(&db, find_method_loc(&db, file, "Response", "new"));
        assert_eq!(new_fn.rust_crate.as_deref(), Some("http"));
        assert!(new_fn.directives.has(RustDirective::Async));

        let dial = function_data(&db, find_method_loc(&db, file, "Response", "dial"));
        assert_eq!(dial.rust_crate.as_deref(), Some("net"));

        let explicit_match = function_data(
            &db,
            find_method_loc(&db, file, "Response", "explicit_match"),
        );
        assert_eq!(explicit_match.rust_crate.as_deref(), Some("http"));

        // Plain BAML method inside a `rust "<crate>" class` must NOT inherit `rust_crate`.
        let baml_helper = function_data(&db, find_method_loc(&db, file, "Response", "baml_helper"));
        assert_eq!(baml_helper.rust_crate, None);

        // Bare `rust class` methods
        assert_eq!(
            function_data(&db, find_method_loc(&db, file, "BareClass", "bare_self")).rust_crate,
            None
        );
        assert_eq!(
            function_data(
                &db,
                find_method_loc(&db, file, "BareClass", "explicit_default_self")
            )
            .rust_crate
            .as_deref(),
            Some("default")
        );
        assert_eq!(
            function_data(
                &db,
                find_method_loc(&db, file, "BareClass", "static_override")
            )
            .rust_crate
            .as_deref(),
            Some("other")
        );

        // Plain class with `rust "<crate>"` methods
        assert_eq!(
            function_data(&db, find_method_loc(&db, file, "PlainClass", "plain_self"))
                .rust_crate
                .as_deref(),
            Some("http")
        );
        assert_eq!(
            function_data(&db, find_method_loc(&db, file, "PlainClass", "plain_bare")).rust_crate,
            None
        );

        // Ensure NONE of the valid crate names or allowed self/static combinations emitted
        // `InvalidRustCrateName` or `RustMethodCrateMismatch`.
        let file_id = file.file_id(&db);
        let index = file_semantic_index(&db, file);
        let crate_diags: Vec<_> = index
            .diagnostics()
            .iter()
            .map(|d| d.to_diagnostic(file_id))
            .filter(|d| {
                matches!(
                    d.id,
                    baml_compiler_diagnostics::DiagnosticId::InvalidRustCrateName
                        | baml_compiler_diagnostics::DiagnosticId::RustMethodCrateMismatch
                )
            })
            .collect();
        assert!(
            crate_diags.is_empty(),
            "unexpected crate diagnostics: {crate_diags:#?}"
        );
    }

    #[test]
    fn rust_crate_validation_and_self_method_override_errors() {
        use baml_compiler_diagnostics::DiagnosticId;

        let mut db = make_db();
        let file = db.file(
            "bad_crates.baml",
            r#"
rust "" function empty_crate() -> int
rust "Http" function upper_crate() -> int
rust "123abc" function digit_start() -> int
rust "my-crate" function hyphen_crate() -> int
rust "_leading" function underscore_start() -> int
rust "a_b_1" function valid_crate() -> int

rust "Bad-Class" class BadClass {}

rust "http" class HttpClient {
    rust "net" function bad_self(self) -> int
    rust "default" function bad_default_self(self) -> int
    rust "http" function matching_self(self) -> int
    rust "net" function ok_static() -> int
}

rust class DefaultClient {
    rust "http" function bad_override_on_bare(self) -> int
    rust "default" function ok_explicit_default(self) -> int
    rust "http" function ok_static_on_bare() -> int
}

class PlainHost {
    rust "http" function ok_self_on_plain(self) -> int
}
"#,
        );

        let file_id = file.file_id(&db);
        let index = file_semantic_index(&db, file);
        let diags: Vec<_> = index
            .diagnostics()
            .iter()
            .map(|d| d.to_diagnostic(file_id))
            .collect();

        let invalid_crate: Vec<_> = diags
            .iter()
            .filter(|d| d.id == DiagnosticId::InvalidRustCrateName)
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            invalid_crate.len(),
            6,
            "expected 6 InvalidRustCrateName diagnostics, got: {invalid_crate:#?}"
        );
        assert!(invalid_crate.iter().any(|m| m.contains("``")));
        assert!(invalid_crate.iter().any(|m| m.contains("`Http`")));
        assert!(invalid_crate.iter().any(|m| m.contains("`123abc`")));
        assert!(invalid_crate.iter().any(|m| m.contains("`my-crate`")));
        assert!(invalid_crate.iter().any(|m| m.contains("`_leading`")));
        assert!(invalid_crate.iter().any(|m| m.contains("`Bad-Class`")));
        assert!(!invalid_crate.iter().any(|m| m.contains("`a_b_1`")));

        let mismatches: Vec<_> = diags
            .iter()
            .filter(|d| d.id == DiagnosticId::RustMethodCrateMismatch)
            .map(|d| d.message.as_str())
            .collect();
        assert_eq!(
            mismatches.len(),
            3,
            "expected 3 RustMethodCrateMismatch diagnostics, got: {mismatches:#?}"
        );
        assert!(mismatches.iter().any(|m| {
            m.contains("HttpClient.bad_self") && m.contains("`net`") && m.contains("`http`")
        }));
        assert!(mismatches.iter().any(|m| {
            m.contains("HttpClient.bad_default_self")
                && m.contains("`default`")
                && m.contains("`http`")
        }));
        assert!(mismatches.iter().any(|m| {
            m.contains("DefaultClient.bad_override_on_bare")
                && m.contains("`http`")
                && m.contains("`default`")
        }));
    }
}

/// Package aggregation order, package-interface artifacts, and the body-owner
/// dispatch queries over the canonical item layer.
#[cfg(test)]
mod item_layer {
    use baml_artifact::ArtifactKind;
    use baml_base::Name;
    use baml_compiler2_hir_ty::package_interface::BcuMeta;
    use baml_db::ProjectDatabase;

    use crate::engine::TestDbExt;

    fn namespace_iteration_order(files: &[&str]) -> Vec<Vec<String>> {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("."));

        for (index, namespace) in files.iter().enumerate() {
            db.file(
                format!("{namespace}/marker_{index}.baml"),
                &format!("class Marker{index} {{}}"),
            );
        }

        let package = baml_compiler2_hir::package::package_items(&db, db.workspace_root().unwrap());
        package
            .namespaces
            .keys()
            .map(|path| path.iter().map(ToString::to_string).collect())
            .collect()
    }

    /// The distinct namespaces of `files`, sorted: a root holds its files in
    /// path order, and a namespace is first seen at its least file.
    fn path_namespace_order(files: &[&str]) -> Vec<Vec<String>> {
        let distinct: std::collections::BTreeSet<&str> = files.iter().copied().collect();
        distinct
            .into_iter()
            .map(|namespace| vec![namespace.to_string()])
            .collect()
    }

    /// The order a loader discovers files in is the file system's, so a
    /// package's namespaces must not follow it.
    #[test]
    fn package_namespace_iteration_follows_path_order_whatever_the_discovery_order() {
        let namespaces = [
            "zulu", "alpha", "quebec", "bravo", "papa", "charlie", "oscar", "delta", "november",
            "echo", "mike", "foxtrot", "lima", "golf", "kilo", "hotel", "juliet", "india", "alpha",
            "zulu", "golf",
        ];
        let expected = path_namespace_order(&namespaces);
        assert_eq!(
            expected.len(),
            18,
            "duplicate namespace paths must be removed"
        );
        assert_eq!(namespace_iteration_order(&namespaces), expected);

        let mut reversed = namespaces;
        reversed.reverse();
        assert_eq!(namespace_iteration_order(&reversed), expected);

        let mut rotated = namespaces;
        rotated.rotate_left(7);
        assert_eq!(namespace_iteration_order(&rotated), expected);
    }

    #[test]
    fn package_interface_artifacts_preserve_declaration_order_and_reject_v1() {
        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("."));
        db.file(
            "types.baml",
            "class Zulu {}\nclass Alpha {}\nclass Mike {}\n",
        );

        let package_id = db.workspace_root().unwrap();
        let interface = baml_compiler2_hir_ty::package_interface::export_interface(&db, package_id);
        let artifact = baml_artifact::encode(ArtifactKind::PackageInterface, &interface)
            .expect("package interface encodes");
        let decoded: BcuMeta = baml_artifact::decode(ArtifactKind::PackageInterface, &artifact)
            .expect("current package interface decodes");
        let declaration_order: Vec<_> = decoded.rows.types[&Vec::<Name>::new()]
            .keys()
            .map(Name::as_str)
            .collect();
        assert_eq!(declaration_order, ["Zulu", "Alpha", "Mike"]);

        let legacy = baml_artifact::encode_with_format_for_test(
            1,
            ArtifactKind::PackageInterface,
            &interface,
        )
        .expect("legacy package interface envelope encodes");
        assert!(matches!(
            baml_artifact::decode::<BcuMeta>(ArtifactKind::PackageInterface, &legacy),
            Err(baml_artifact::Error::Incompatible {
                artifact_format: 1,
                runtime_format: baml_artifact::FORMAT_VERSION,
                ..
            })
        ));
    }

    /// The unified body-owner queries (`body`/`body_source_map`/`body_scope`/
    /// `file_body_owners`) must agree with the per-kind queries they dispatch
    /// to.
    #[test]
    fn body_owner_queries_match_per_kind_queries() {
        use baml_compiler2_hir::body::{BodyOwnerId, FunctionBody, OwnerBody};

        let mut db = ProjectDatabase::new();
        db.workspace(std::path::Path::new("."));
        let file = db.file(
            "test.baml",
            "function f() -> int { 1 }\n\nfunction g() -> int { f() }\n",
        );

        let owners = baml_compiler2_hir::body::file_body_owners(&db, file);
        let functions = baml_compiler2_hir::item_data::file_functions(&db, file);
        assert_eq!(owners.len(), functions.len());

        for (&func_loc, &owner) in functions.iter().zip(owners.iter()) {
            assert_eq!(owner, BodyOwnerId::Function(func_loc));
            assert!(owner.file(&db) == file);

            let unified = baml_compiler2_hir::body::body(&db, owner);
            let direct = baml_compiler2_hir::body::function_body(&db, func_loc);
            assert!(matches!(direct.as_ref(), FunctionBody::Expr(_)));
            let OwnerBody::Function(unified_body) = &unified else {
                panic!("function owner must dispatch to the function body query");
            };
            assert_eq!(unified_body, &direct);
            assert_eq!(
                unified.expr_body(),
                match direct.as_ref() {
                    FunctionBody::Expr(body) => Some(body),
                    _ => None,
                }
            );

            assert_eq!(
                baml_compiler2_hir::body::body_source_map(&db, owner),
                baml_compiler2_hir::body::function_body_source_map(&db, func_loc)
            );
            assert!(
                baml_compiler2_hir::body::body_scope(&db, owner)
                    == baml_compiler2_hir::item_data::function_scope(&db, func_loc)
            );
        }
    }
}
