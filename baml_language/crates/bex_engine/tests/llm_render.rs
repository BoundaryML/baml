//! Integration tests for LLM prompt values crossing the host boundary.
//!
//! Prompt rendering through `Fn@spec(...).prompt()` is tested in the BAML
//! corpus (`baml_tests/baml_src/prompt_tag_runtime`); only a host-built
//! `ai.Prompt` argument needs Rust.

use bex_engine::FunctionCallContextBuilder;
use bex_external_types::BexExternalAdt;
use bex_heap::BexExternalValue;

mod common;

#[tokio::test]
async fn portable_prompt_ast_reconstructs_a_reusable_prompt_wrapper() {
    use std::sync::Arc;

    use bex_engine::BexEngine;
    use bex_vm_types::{PromptAst, PromptAstSimple};
    use sys_native::SysOpsExt;

    let snapshot = common::compile_for_engine(
        r#"
function ReadPrompt(value: ai.Prompt) -> string {
    value.text()
}
"#,
    );
    let engine = Arc::new(
        BexEngine::new(snapshot, sys_native::SysOps::native().into(), Vec::new())
            .expect("engine should initialize"),
    );
    let prompt = BexExternalValue::Adt(BexExternalAdt::PromptAst(Arc::new(PromptAst::Message {
        role: "user".to_string(),
        content: Arc::new(PromptAstSimple::String("hello".to_string())),
        metadata: serde_json::Value::Null,
    })));

    for _ in 0..2 {
        let result = engine
            .call_function(
                "ReadPrompt",
                vec![prompt.clone()],
                FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                true,
            )
            .await
            .expect("portable prompt should reconstruct as ai.Prompt");
        assert_eq!(result, BexExternalValue::from("[user]\nhello"));
    }
}
