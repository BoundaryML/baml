use std::fmt::Write;

use baml_compiler2_hir_ty::render::Viewpoint;

use crate::engine::TestDbExt;

fn lower_type_expr_hir_in(
    db: &baml_db::ProjectDatabase,
    file: baml_base::SourceFile,
    expr: &baml_compiler2_ast::TypeExpr,
) -> (
    baml_type::Ty,
    Vec<baml_compiler2_hir_ty::lower::LoweringDiag>,
) {
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let id = builder.lower(expr);
    let (store, _spans) = builder.finish();
    let ctx = baml_compiler2_hir_ty::lower::lower_ctx_for_file(db, file);
    let (ty, diagnostics) = ctx.lower_type_ref_at_with_diagnostics(
        &store,
        id,
        baml_compiler2_hir_ty::lower::TypePosition::Existential,
    );
    (baml_compiler2_hir_ty::lower::reject_holes(&ty), diagnostics)
}

use baml_base::Name;
use baml_compiler2_hir::{contributions::Definition, package::package_items};
use baml_db::ProjectDatabase;

fn make_db() -> ProjectDatabase {
    let mut db = ProjectDatabase::new();
    db.workspace(std::path::Path::new("."));
    db
}

fn generic_param_names(params: &[baml_compiler2_hir::item_data::GenericParamData]) -> Vec<Name> {
    params.iter().map(|param| param.name.clone()).collect()
}

fn render_baml_package_items(db: &ProjectDatabase) -> String {
    let baml_pkg = baml_compiler2_hir::package::lang_roots(db)
        .get(baml_base::LangPackage::Baml)
        .unwrap();
    let items = package_items(db, baml_pkg);

    let mut output = String::new();

    let mut ns_paths: Vec<_> = items.namespaces.keys().cloned().collect();
    ns_paths.sort();

    for ns_path in &ns_paths {
        let ns_items = &items.namespaces[ns_path];
        let ns_str = if ns_path.is_empty() {
            "baml".to_string()
        } else {
            format!(
                "baml.{}",
                ns_path
                    .iter()
                    .map(|n| n.as_str())
                    .collect::<Vec<_>>()
                    .join(".")
            )
        };

        writeln!(output, "namespace {ns_str}:").ok();

        let mut type_names: Vec<_> = ns_items.types.keys().cloned().collect();
        type_names.sort();
        for name in &type_names {
            let def = &ns_items.types[name];
            match def {
                Definition::Class(class_loc) => {
                    let class_data = baml_compiler2_hir::item_data::class_data(db, *class_loc);
                    let gp_str = if class_data.generic_params.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "<{}>",
                            class_data
                                .generic_params
                                .iter()
                                .map(|param| param.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    let method_names: Vec<String> = class_data
                        .methods
                        .iter()
                        .map(|mid| {
                            baml_compiler2_hir::item_data::function_data(db, *mid)
                                .name
                                .to_string()
                        })
                        .collect();
                    writeln!(
                        output,
                        "  class {name}{gp_str} {{ methods: [{}] }}",
                        method_names.join(", ")
                    )
                    .ok();
                }
                Definition::Enum(_) => {
                    writeln!(output, "  enum {name}").ok();
                }
                _ => {
                    writeln!(output, "  type {name}").ok();
                }
            }
        }

        let mut value_names: Vec<_> = ns_items.values.keys().cloned().collect();
        value_names.sort();
        for name in &value_names {
            let def = &ns_items.values[name];
            match def {
                Definition::Function(func_loc) => {
                    let func_data = baml_compiler2_hir::item_data::function_data(db, *func_loc);
                    let gp_str = if func_data.generic_params.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "<{}>",
                            func_data
                                .generic_params
                                .iter()
                                .map(|param| param.name.as_str())
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    writeln!(output, "  function {name}{gp_str}").ok();
                }
                _ => {
                    writeln!(output, "  value {name}").ok();
                }
            }
        }
    }

    output
}

// These checks share one stdlib inventory so nextest does not rebuild it in
// nine separate processes. Keep the assertions on names and HIR structure here.
#[test]
fn baml_package_inventory() {
    let db = make_db();
    let baml_pkg = baml_compiler2_hir::package::lang_roots(&db)
        .get(baml_base::LangPackage::Baml)
        .unwrap();
    let items = package_items(&db, baml_pkg);

    let root_ns = items.namespaces.get(&vec![]);
    assert!(root_ns.is_some(), "baml root namespace should exist");
    let root_ns = root_ns.unwrap();

    assert!(
        root_ns.types.contains_key(&Name::new("Array")),
        "Array should be in baml root namespace"
    );
    assert!(
        root_ns.types.contains_key(&Name::new("Map")),
        "Map should be in baml root namespace"
    );
    assert!(
        root_ns.types.contains_key(&Name::new("String")),
        "String should be in baml root namespace"
    );

    let media_ns_path = vec![Name::new("media")];
    let media_ns = items.namespaces.get(&media_ns_path);
    assert!(media_ns.is_some(), "baml.media namespace should exist");
    let media_ns = media_ns.unwrap();
    for name in &["Image", "Audio", "Video", "Pdf"] {
        assert!(
            media_ns.types.contains_key(&Name::new(name)),
            "{name} should be in baml.media namespace"
        );
    }

    let http_ns_path = vec![Name::new("http")];
    let http_ns = items.namespaces.get(&http_ns_path);
    assert!(http_ns.is_some(), "baml.http namespace should exist");
    let http_ns = http_ns.unwrap();

    assert!(
        http_ns.types.contains_key(&Name::new("Request")),
        "Request should be in baml.http namespace"
    );
    assert!(
        http_ns.types.contains_key(&Name::new("Response")),
        "Response should be in baml.http namespace"
    );

    let env_ns_path = vec![Name::new("env")];
    let env_ns = items.namespaces.get(&env_ns_path);
    assert!(env_ns.is_some(), "baml.env namespace should exist");
    let env_ns = env_ns.unwrap();
    assert!(
        env_ns.values.contains_key(&Name::new("get")),
        "baml.env.get (low-level) should be in baml.env namespace"
    );
    assert!(
        env_ns.values.contains_key(&Name::new("get_or_panic")),
        "baml.env.get_or_panic should be in baml.env namespace"
    );

    // B-712 removed the `baml.math` namespace entirely: its aggregates moved to
    // `float[]` methods (`sum`/`mean`/`median`) and `trunc` became the private
    // root helper `_trunc_to_int`.
    let math_ns_path = vec![Name::new("math")];
    assert!(
        !items.namespaces.contains_key(&math_ns_path),
        "baml.math namespace should no longer exist"
    );

    let sys_ns_path = vec![Name::new("sys")];
    assert!(
        items.namespaces.contains_key(&sys_ns_path),
        "baml.sys namespace should exist"
    );

    let sys_ns = &items.namespaces[&sys_ns_path];
    assert!(
        sys_ns.values.contains_key(&Name::new("shell")),
        "baml.sys.shell should exist"
    );
    assert!(
        sys_ns.values.contains_key(&Name::new("sleep")),
        "baml.sys.sleep should exist"
    );
    assert!(
        sys_ns.values.contains_key(&Name::new("panic")),
        "baml.sys.panic should exist"
    );

    let array_def = root_ns.types.get(&Name::new("Array")).unwrap();
    let Definition::Class(class_loc) = array_def else {
        panic!("Array should be a class");
    };

    let class_data = baml_compiler2_hir::item_data::class_data(&db, *class_loc);

    assert_eq!(
        generic_param_names(&class_data.generic_params),
        vec![Name::new("T")],
        "Array should have generic_params [T]"
    );

    let method_names: Vec<String> = class_data
        .methods
        .iter()
        .map(|mid| {
            baml_compiler2_hir::item_data::function_data(&db, *mid)
                .name
                .to_string()
        })
        .collect();

    let expected = ["length", "at", "push", "pop", "join"];
    for m in &expected {
        assert!(
            method_names.iter().any(|n| n == m),
            "Array should have method {m}, got: {method_names:?}"
        );
    }

    // Clone-bounded array methods (`concat`, `reverse`, `slice`) live on
    // `baml.ArrayCloneOps` under BEP-110 ownership.
    let array_clone_def = root_ns.types.get(&Name::new("ArrayCloneOps")).unwrap();
    let Definition::Interface(iface_loc) = array_clone_def else {
        panic!("ArrayCloneOps should be an interface");
    };
    let array_clone_methods: Vec<String> =
        baml_compiler2_hir::item_data::interface_data(&db, *iface_loc)
            .methods
            .iter()
            .map(|mid| {
                baml_compiler2_hir::item_data::function_data(&db, *mid)
                    .name
                    .to_string()
            })
            .collect();
    for m in &["concat", "reverse", "slice"] {
        assert!(
            array_clone_methods.iter().any(|n| n == m),
            "ArrayCloneOps should have method {m}, got: {array_clone_methods:?}"
        );
    }

    let map_def = root_ns.types.get(&Name::new("Map")).unwrap();
    let Definition::Class(class_loc) = map_def else {
        panic!("Map should be a class");
    };

    let class_data = baml_compiler2_hir::item_data::class_data(&db, *class_loc);

    assert_eq!(
        generic_param_names(&class_data.generic_params),
        vec![Name::new("K"), Name::new("V")],
        "Map should have generic_params [K, V]"
    );

    let method_names: Vec<String> = class_data
        .methods
        .iter()
        .map(|mid| {
            baml_compiler2_hir::item_data::function_data(&db, *mid)
                .name
                .to_string()
        })
        .collect();

    let expected = ["length", "has", "set", "get"];
    for m in &expected {
        assert!(
            method_names.iter().any(|n| n == m),
            "Map should have method {m}, got: {method_names:?}"
        );
    }

    // Clone-bounded map iteration (`keys`, `values`) lives on
    // `baml.MapKeyCloneOps` and `baml.MapValueCloneOps` under BEP-110.
    for (iface_name, method_name) in [("MapKeyCloneOps", "keys"), ("MapValueCloneOps", "values")] {
        let def = root_ns.types.get(&Name::new(iface_name)).unwrap();
        let Definition::Interface(iface_loc) = def else {
            panic!("{iface_name} should be an interface");
        };
        let iface_methods: Vec<String> =
            baml_compiler2_hir::item_data::interface_data(&db, *iface_loc)
                .methods
                .iter()
                .map(|mid| {
                    baml_compiler2_hir::item_data::function_data(&db, *mid)
                        .name
                        .to_string()
                })
                .collect();
        assert!(
            iface_methods.iter().any(|n| n == method_name),
            "{iface_name} should have method {method_name}, got: {iface_methods:?}"
        );
    }

    let string_def = root_ns.types.get(&Name::new("String")).unwrap();
    let Definition::Class(class_loc) = string_def else {
        panic!("String should be a class");
    };

    let class_data = baml_compiler2_hir::item_data::class_data(&db, *class_loc);

    assert!(
        class_data.generic_params.is_empty(),
        "String should have no generic params"
    );
}

#[test]
fn snapshot_baml_package_items() {
    let db = make_db();
    let output = render_baml_package_items(&db);
    insta::assert_snapshot!(output);
}

#[test]
fn file_package_derives_correct_namespaces() {
    use baml_compiler2_hir::file_package::file_package;

    let db = make_db();

    // The stdlib lives in its own `Stdlib` roots, not the workspace root:
    // `compiler2_all_files()` is the combined, table-ordered view.
    let files = baml_compiler2_hir::compiler2_all_files(&db);

    let mut found_containers = false;
    let mut found_env = false;
    let mut found_http = false;
    let mut found_sys = false;

    for file in &files {
        let path_str = db.file_location(*file).to_string_lossy().to_string();
        if path_str == "<builtin>/baml/containers.baml" {
            let pkg_info = file_package(&db, *file);
            assert_eq!(
                baml_compiler2_hir_ty::render::Viewpoint::canonical(&db)
                    .display_package(pkg_info.root),
                "baml"
            );
            assert!(
                pkg_info.namespace_path.is_empty(),
                "containers.baml should be in root baml namespace, got {:?}",
                pkg_info.namespace_path
            );
            found_containers = true;
        }
        if path_str == "<builtin>/baml/env/env.baml" {
            let pkg_info = file_package(&db, *file);
            assert_eq!(
                baml_compiler2_hir_ty::render::Viewpoint::canonical(&db)
                    .display_package(pkg_info.root),
                "baml"
            );
            assert_eq!(
                pkg_info.namespace_path,
                vec![Name::new("env")],
                "env/env.baml should be in baml.env namespace"
            );
            found_env = true;
        }
        if path_str == "<builtin>/baml/http/http.baml" {
            let pkg_info = file_package(&db, *file);
            assert_eq!(
                baml_compiler2_hir_ty::render::Viewpoint::canonical(&db)
                    .display_package(pkg_info.root),
                "baml"
            );
            assert_eq!(
                pkg_info.namespace_path,
                vec![Name::new("http")],
                "http/http.baml should be in baml.http namespace"
            );
            found_http = true;
        }
        if path_str == "<builtin>/baml/sys/sys.baml" {
            let pkg_info = file_package(&db, *file);
            assert_eq!(
                baml_compiler2_hir_ty::render::Viewpoint::canonical(&db)
                    .display_package(pkg_info.root),
                "baml"
            );
            assert_eq!(
                pkg_info.namespace_path,
                vec![Name::new("sys")],
                "sys/sys.baml should be in baml.sys namespace"
            );
            found_sys = true;
        }
    }

    assert!(
        found_containers,
        "containers.baml not found in compiler2 files"
    );
    assert!(found_env, "env.baml not found in compiler2 files");
    assert!(found_http, "http.baml not found in compiler2 files");
    assert!(found_sys, "sys.baml not found in compiler2 files");
}

#[test]
fn user_package_unaffected_by_builtins() {
    use super::support::{make_db as make_tir_db, render_tir};

    let mut db = make_tir_db();
    let file = db.file("test.baml", "class Foo { name: string }");

    let output = render_tir(&db, file);
    assert!(output.contains("user.Foo"), "user.Foo should appear");
    assert!(
        !output.contains("baml.Array"),
        "baml.Array should not appear in user file TIR"
    );
}

#[test]
fn cross_namespace_type_resolution_via_root() {
    let mut db = make_db();

    let _root_file = db.file("main.baml", "class Config { key: string }");

    let ns_file = db.file("llm/models.baml", "class Response { text: string }");

    let segments = vec![Name::new("root"), Name::new("llm"), Name::new("Response")];
    let (ty, diags) = lower_type_expr_hir_in(
        &db,
        _root_file,
        &baml_compiler2_ast::TypeExprKind::Path {
            path: baml_base::Path::new(segments),
            generic_args: vec![],
            associated_type_bindings: vec![],
        }
        .at(Default::default()),
    );
    assert!(
        diags.is_empty(),
        "root.llm.Response should resolve without errors, got: {:?}",
        diags
    );
    assert!(
        !matches!(ty, baml_type::Ty::Error),
        "root.llm.Response should not resolve to an error sentinel"
    );

    let segments = vec![Name::new("root"), Name::new("Config")];
    let (ty, diags) = lower_type_expr_hir_in(
        &db,
        ns_file,
        &baml_compiler2_ast::TypeExprKind::Path {
            path: baml_base::Path::new(segments),
            generic_args: vec![],
            associated_type_bindings: vec![],
        }
        .at(Default::default()),
    );
    assert!(
        diags.is_empty(),
        "root.Config should resolve from llm namespace without errors, got: {:?}",
        diags
    );
    assert!(
        !matches!(ty, baml_type::Ty::Error),
        "root.Config should not resolve to an error sentinel from llm namespace"
    );
}

#[test]
fn same_namespace_resolution_no_prefix() {
    let mut db = make_db();

    let _f1 = db.file("llm/types.baml", "class LLMConfig { model: string }");
    let _f2 = db.file("llm/client.baml", "class LLMClient { name: string }");

    let segments = vec![Name::new("LLMConfig")];
    let (ty, diags) = lower_type_expr_hir_in(
        &db,
        _f1,
        &baml_compiler2_ast::TypeExprKind::Path {
            path: baml_base::Path::new(segments),
            generic_args: vec![],
            associated_type_bindings: vec![],
        }
        .at(Default::default()),
    );
    let _ = diags;
    assert!(
        diags.is_empty(),
        "LLMConfig should resolve within same namespace, got: {:?}",
        diags
    );
    assert!(
        !matches!(ty, baml_type::Ty::Error),
        "LLMConfig should not resolve to an error sentinel within same namespace"
    );
}

#[test]
fn nested_namespace_resolution() {
    let mut db = make_db();

    let _root_file = db.file("main.baml", "class Config { key: string }");
    let _nested_file = db.file(
        "llm/openai/client.baml",
        "class ResponsesClient { model: string }",
    );

    let pkg_id = db.workspace_root().unwrap();
    let pkg_items = package_items(&db, pkg_id);

    assert!(
        pkg_items
            .namespaces
            .contains_key(&vec![Name::new("llm"), Name::new("openai")]),
        "Nested namespace ['llm', 'openai'] should exist"
    );

    let segments = vec![
        Name::new("root"),
        Name::new("llm"),
        Name::new("openai"),
        Name::new("ResponsesClient"),
    ];
    let (ty, diags) = lower_type_expr_hir_in(
        &db,
        _root_file,
        &baml_compiler2_ast::TypeExprKind::Path {
            path: baml_base::Path::new(segments),
            generic_args: vec![],
            associated_type_bindings: vec![],
        }
        .at(Default::default()),
    );
    assert!(
        diags.is_empty(),
        "root.llm.openai.ResponsesClient should resolve, got: {:?}",
        diags
    );
    assert!(
        !matches!(ty, baml_type::Ty::Error),
        "root.llm.openai.ResponsesClient should not resolve to an error sentinel"
    );
}

#[test]
fn bare_name_cross_namespace_rejected() {
    let mut db = make_db();
    let _root_file = db.file("main.baml", "class Config { key: string }");
    let _ns_file = db.file("llm/models.baml", "class Response { text: string }");

    let segments = vec![Name::new("Config")];
    let (ty, diags) = lower_type_expr_hir_in(
        &db,
        _ns_file,
        &baml_compiler2_ast::TypeExprKind::Path {
            path: baml_base::Path::new(segments),
            generic_args: vec![],
            associated_type_bindings: vec![],
        }
        .at(Default::default()),
    );
    assert!(
        matches!(ty, baml_type::Ty::Error),
        "bare Config from llm should not resolve (an unresolved name is the diagnosed \
         `!error` sentinel, never `unknown`)"
    );
    assert!(
        diags.len() == 1,
        "should emit exactly one diagnostic, got: {:?}",
        diags
    );
    let msg = diags[0].error.render(&Viewpoint::canonical(&db));
    assert!(
        msg.contains("root.Config"),
        "diagnostic should suggest `root.Config`, got: {msg}"
    );
}

#[test]
fn multi_segment_bare_path_rejected() {
    let mut db = make_db();
    let _f1 = db.file("ns1/a.baml", "class Foo { x: int }");
    let _f2 = db.file("ns2/b.baml", "class MyClass { y: string }");

    let segments = vec![Name::new("ns2"), Name::new("MyClass")];
    let (ty, diags) = lower_type_expr_hir_in(
        &db,
        _f1,
        &baml_compiler2_ast::TypeExprKind::Path {
            path: baml_base::Path::new(segments),
            generic_args: vec![],
            associated_type_bindings: vec![],
        }
        .at(Default::default()),
    );
    assert!(
        matches!(ty, baml_type::Ty::Error),
        "ns2.MyClass from ns1 should not resolve without root. prefix (an unresolved name \
         is the diagnosed `!error` sentinel, never `unknown`)"
    );
    assert!(!diags.is_empty(), "should emit UnresolvedType diagnostic");
    let msg = diags[0].error.render(&Viewpoint::canonical(&db));
    assert!(
        msg.contains("unresolved type: ns2.MyClass"),
        "diagnostic should mention ns2.MyClass, got: {msg}"
    );
}
