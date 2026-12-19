#![allow(dead_code)]

use std::{io::Write, sync::Arc};

use baml_test_support::compile_source;
use bex_engine::{BexEngine, BexExternalValue, FunctionCallContextBuilder};
use bex_external_types::BexExternalAdt;
use bex_vm_types::{Program, PromptAst as BuiltinPromptAst, PromptAstSimple};
use indexmap::IndexMap;
use sys_native::SysOpsExt;
use tempfile::TempDir;

pub(crate) struct EngineProgram {
    pub fs: IndexMap<&'static str, &'static str>,
    pub source: &'static str,
    pub entry: &'static str,
    pub inputs: Vec<BexExternalValue>,
    pub expected: Result<BexExternalValue, &'static str>,
}

impl Default for EngineProgram {
    fn default() -> Self {
        Self {
            fs: IndexMap::new(),
            source: "",
            entry: "main",
            inputs: Vec::new(),
            expected: Ok(BexExternalValue::Null),
        }
    }
}

pub(crate) fn compile_for_engine(source: &str) -> Program {
    compile_source(source)
}

fn setup_virtual_fs(fs: &IndexMap<&'static str, &'static str>) -> anyhow::Result<TempDir> {
    let temp_dir = TempDir::new()?;
    let root = temp_dir.path();

    for (path, contents) in fs {
        let full_path = root.join(path);
        if let Some(parent) = full_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(&full_path)?;
        file.write_all(contents.as_bytes())?;
    }

    Ok(temp_dir)
}

pub(crate) async fn assert_engine_executes(input: EngineProgram) -> anyhow::Result<()> {
    let temp_dir = setup_virtual_fs(&input.fs)?;
    let root_path = temp_dir.path().display().to_string();
    let source = input.source.replace("{ROOT}", &root_path);

    let snapshot = compile_for_engine(&source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            input.entry,
            input.inputs,
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match (result, input.expected) {
        (Ok(value), Ok(expected)) => {
            assert_eq!(
                value, expected,
                "Value mismatch for function '{}'",
                input.entry
            );
        }
        (Err(e), Err(expected_msg)) => {
            let error_msg = e.to_string();
            assert!(
                error_msg.contains(expected_msg),
                "Expected error containing '{expected_msg}', got: {error_msg}"
            );
        }
        (Ok(value), Err(expected_msg)) => {
            panic!("Expected error containing '{expected_msg}', but got success: {value:?}");
        }
        (Err(e), Ok(expected)) => {
            panic!("Expected success with {expected:?}, but got error: {e}");
        }
    }

    Ok(())
}

pub(crate) fn prompt_ast_to_string(value: &BexExternalValue) -> String {
    match value {
        BexExternalValue::Instance {
            class_name, fields, ..
        } if class_name == "ai.Prompt" => {
            let data = fields
                .get("_data")
                .expect("PromptAst instance should contain _data");
            prompt_ast_to_string(data)
        }
        BexExternalValue::Adt(BexExternalAdt::PromptAst(ast)) => match ast.as_ref() {
            BuiltinPromptAst::Simple(s) => match s.as_ref() {
                PromptAstSimple::String(s) => s.clone(),
                _ => panic!("Expected string content in PromptAst"),
            },
            BuiltinPromptAst::Vec(messages) => {
                let mut parts = Vec::new();
                for msg in messages {
                    match msg.as_ref() {
                        BuiltinPromptAst::Message { content, .. } => match content.as_ref() {
                            PromptAstSimple::String(s) => parts.push(s.clone()),
                            _ => parts.push("<non-string>".to_string()),
                        },
                        _ => parts.push("<non-message>".to_string()),
                    }
                }
                parts.join("\n")
            }
            other @ BuiltinPromptAst::Message { .. } => {
                let BuiltinPromptAst::Message { content, .. } = other else {
                    unreachable!()
                };
                match content.as_ref() {
                    PromptAstSimple::String(s) => s.clone(),
                    _ => panic!("Expected string content in PromptAst message"),
                }
            }
        },
        other => panic!("Expected Adt(PromptAst), got {other:?}"),
    }
}
