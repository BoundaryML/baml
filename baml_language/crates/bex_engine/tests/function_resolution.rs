#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::sync::Arc;

use baml_test_support::compile_multi_file;
use bex_engine::{BexEngine, CallId, EngineError, FunctionCallContextBuilder};
use bex_heap::BexExternalValue;
use sys_native::SysOpsExt;

fn engine(files: &[(&str, &str)]) -> Arc<BexEngine> {
    Arc::new(
        BexEngine::new(
            compile_multi_file(files),
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("BexEngine::new should succeed"),
    )
}

#[test]
fn find_user_function_resolves_namespaced_via_suffix_scan() {
    let eng = engine(&[("lorem/foo.baml", "function Bar() -> int { 42 }")]);

    let info = eng
        .find_user_function("Bar")
        .expect("bare-name suffix scan should resolve user.lorem.Bar");
    assert_eq!(info.qualified_name, "user.lorem.Bar");
    assert_eq!(info.display_name, "lorem.Bar");

    let info_qualified = eng
        .find_user_function("user.lorem.Bar")
        .expect("qualified name should resolve");
    assert_eq!(info_qualified.qualified_name, "user.lorem.Bar");

    let info_display = eng
        .find_user_function("lorem.Bar")
        .expect("display-name lookup should resolve via suffix scan");
    assert_eq!(info_display.qualified_name, "user.lorem.Bar");
}

#[tokio::test]
async fn call_function_ambiguous_bare_name_errors() {
    let eng = engine(&[
        ("a/x.baml", "function Func() -> int { 1 }"),
        ("b/x.baml", "function Func() -> int { 2 }"),
    ]);

    let result = eng
        .call_function(
            "Func",
            vec![],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(EngineError::FunctionNotFound { name }) => assert_eq!(name, "Func"),
        other => panic!("expected FunctionNotFound, got {other:?}"),
    }

    let ok = eng
        .call_function(
            "user.a.Func",
            vec![],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await;
    assert!(ok.is_ok(), "qualified name should still resolve: {ok:?}");
}

#[test]
fn find_user_function_does_not_expose_stdlib() {
    let eng = engine(&[("main.baml", "function main() -> int { 1 }")]);

    assert!(
        eng.find_user_function("stringify").is_none(),
        "bare suffix scan must not match stdlib baml.json.stringify"
    );
    assert!(
        eng.find_user_function("baml.json.stringify").is_none(),
        "qualified stdlib name must not be reachable via find_user_function"
    );
    assert!(
        eng.find_user_function("baml.sys.exit").is_none(),
        "stdlib sys functions must not be reachable via find_user_function"
    );

    let main_info = eng
        .find_user_function("main")
        .expect("user.main should resolve via display name");
    assert_eq!(main_info.qualified_name, "user.main");
}

#[tokio::test]
async fn sysop_fs_exists_callable_as_entry_point() {
    let eng = engine(&[("main.baml", "function main() -> int { 1 }")]);

    let result = eng
        .call_function(
            "baml.fs.exists",
            vec![BexExternalValue::String(".".into())],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Ok(BexExternalValue::Bool(exists)) => assert!(exists, "'.' should exist"),
        other => panic!("expected Ok(Bool(true)) from baml.fs.exists as entry, got {other:?}"),
    }

    let ok = eng
        .call_function(
            "user.main",
            vec![],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await;
    assert!(ok.is_ok(), "bytecode entry must still resolve: {ok:?}");
}

#[tokio::test]
async fn native_argv_callable_as_entry_point() {
    let eng = engine(&[("main.baml", "function main() -> int { 1 }")]);

    let result = eng
        .call_function(
            "baml.sys.argv",
            vec![],
            FunctionCallContextBuilder::new(CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Ok(BexExternalValue::Array { .. }) => {}
        other => panic!("expected Ok(Array {{ .. }}) from baml.sys.argv as entry, got {other:?}"),
    }
}

#[tokio::test]
async fn generic_native_json_from_string_callable_as_entry_point() {
    let eng = engine(&[("main.baml", "function main() -> int { 1 }")]);

    let result = eng
        .call_function(
            "baml.json._decode",
            vec![
                BexExternalValue::String("7".into()),
                BexExternalValue::Bool(false),
            ],
            FunctionCallContextBuilder::new(CallId::next())
                .with_type_args(indexmap::IndexMap::from([(
                    "T".to_string(),
                    bex_engine::WireTy::Int,
                )]))
                .build(),
            true,
        )
        .await;

    match result {
        Ok(BexExternalValue::Int(value)) => assert_eq!(value, 7),
        other => {
            panic!("expected Ok(Int(7)) from baml.json._decode<int>, got {other:?}")
        }
    }
}
