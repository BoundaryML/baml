#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::{collections::HashMap, sync::Arc};

use anyhow::{Context, Result, anyhow};
use bex_engine::{
    BexCallArg, BexEngine, BexExternalValue, EngineError, FunctionCallContext, RuntimeTy,
};

use crate::{
    HelperCallContext,
    output::{OutputFormat, write_output_with_context},
};

pub enum DispatchResult {
    Ok,
    TargetError,
    Exit(i64),
    Interrupted,
}

pub fn validate_help_param(engine: &BexEngine, function_name: &str) -> Result<()> {
    let params = engine
        .function_params(function_name)
        .with_context(|| format!("failed to resolve target `{function_name}`"))?;
    validate_help_param_names(function_name, params.iter().map(|(name, _, _)| *name))
}

pub fn validate_help_param_names<'a>(
    function_name: &str,
    param_names: impl IntoIterator<Item = &'a str>,
) -> Result<()> {
    if param_names.into_iter().any(|name| name == "help") {
        anyhow::bail!(
            "Target `{function_name}` declares a parameter named `help`, \
             which collides with the auto-derived `--help` flag. \
             Rename this parameter to be used as an entry point."
        );
    }
    Ok(())
}

pub fn clamp_exit_code(code: i64) -> i32 {
    i32::try_from(code).unwrap_or(if code < 0 { i32::MIN } else { i32::MAX })
}

pub async fn dispatch_target_with_context(
    engine: Arc<BexEngine>,
    target_name: &str,
    cli_values: HashMap<String, BexExternalValue>,
    json_args: Option<serde_json::Value>,
    output_format: OutputFormat,
    call_context: FunctionCallContext,
    after_call: impl Fn(),
) -> Result<DispatchResult> {
    let func_info = engine
        .find_user_function(target_name)
        .ok_or_else(|| anyhow!("function `{target_name}` not found"))?;

    validate_help_param(&engine, &func_info.qualified_name)?;

    let helper_context = HelperCallContext::from_call_context(&call_context);
    let args = build_args_from_signature_with_context(
        &engine,
        cli_values,
        json_args.as_ref(),
        &func_info.param_names,
        &func_info.param_types,
        &func_info.param_has_default,
        &helper_context,
    )
    .await?;

    let host_cancel = call_context.cancel.clone();
    let result = engine
        .call_function_bound_args(target_name, args, call_context, true)
        .await;
    after_call();

    match result {
        Ok(value) => {
            let elide = match output_format {
                OutputFormat::Text => func_info.return_type.is_unit(),
                OutputFormat::Json => false,
            };
            if !elide {
                write_output_with_context(
                    &engine,
                    value,
                    output_format,
                    &helper_context,
                    after_call,
                )
                .await?;
            }
            Ok(DispatchResult::Ok)
        }
        Err(EngineError::Exit { code }) => Ok(DispatchResult::Exit(code)),
        Err(e) if host_cancel.is_cancelled() && bex_engine::is_cancelled_engine_error(&e) => {
            Ok(DispatchResult::Interrupted)
        }
        #[cfg(not(target_arch = "wasm32"))]
        Err(error @ EngineError::CloudAuthorization(_)) => Err(error.into()),
        Err(e) => {
            crate::print_error(format_args!("{e:#}"));
            Ok(DispatchResult::TargetError)
        }
    }
}

enum RawArg {
    Primitive(Box<BexExternalValue>),
    JsonText(String),
}

pub async fn build_args_from_signature(
    engine: &Arc<BexEngine>,
    cli_values: HashMap<String, BexExternalValue>,
    json_args: Option<&serde_json::Value>,
    param_names: &[String],
    param_types: &[RuntimeTy],
    param_has_default: &[bool],
) -> Result<Vec<BexCallArg>> {
    build_args_from_signature_with_context(
        engine,
        cli_values,
        json_args,
        param_names,
        param_types,
        param_has_default,
        &HelperCallContext::disabled(),
    )
    .await
}

async fn build_args_from_signature_with_context(
    engine: &Arc<BexEngine>,
    cli_values: HashMap<String, BexExternalValue>,
    json_args: Option<&serde_json::Value>,
    param_names: &[String],
    param_types: &[RuntimeTy],
    param_has_default: &[bool],
    helper_context: &HelperCallContext,
) -> Result<Vec<BexCallArg>> {
    let _ = param_types;
    let mut merged: HashMap<String, RawArg> = HashMap::new();

    if let Some(json) = json_args {
        let obj = json
            .as_object()
            .ok_or_else(|| anyhow!("--json-args must be a JSON object, got: {json}"))?;
        for (key, value) in obj {
            merged.insert(key.clone(), RawArg::JsonText(value.to_string()));
        }
    }

    for (key, value) in cli_values {
        merged.insert(key, RawArg::Primitive(Box::new(value)));
    }

    let mut ordered = Vec::with_capacity(param_names.len());
    for (i, name) in param_names.iter().enumerate() {
        let ty = &param_types[i];
        let has_default = param_has_default.get(i).copied().unwrap_or(false);
        match merged.remove(name.as_str()) {
            Some(RawArg::Primitive(v)) => ordered.push(BexCallArg::Provided(Box::new(*v))),
            Some(RawArg::JsonText(s)) => {
                let value = deserialize_via_baml_json(engine, &s, ty, helper_context)
                    .await
                    .with_context(|| format!("parameter `--{name}`"))?;
                ordered.push(BexCallArg::Provided(Box::new(value)));
            }
            None if has_default => ordered.push(BexCallArg::OmittedDefault),
            None => {
                if crate::is_auto_cli_primitive(ty) {
                    anyhow::bail!(
                        "missing required argument `--{name}` (type: {ty}).\n\
                         pass it after `--`: `... -- --{name} <value>`"
                    );
                }
                anyhow::bail!(
                    "missing required argument `{name}` (type: {ty}).\n\
                     pass it via `--json-args '{{\"{name}\": ...}}'` \
                     (or `--json-args @file` / `--json-args -` for stdin)."
                );
            }
        }
    }

    if !merged.is_empty() {
        let unknown: Vec<&str> = merged.keys().map(String::as_str).collect();
        crate::print_warning(format_args!(
            "unknown argument(s) ignored: {}",
            unknown.join(", ")
        ));
    }

    Ok(ordered)
}

async fn deserialize_via_baml_json(
    engine: &Arc<BexEngine>,
    json_text: &str,
    ty: &RuntimeTy,
    helper_context: &HelperCallContext,
) -> Result<BexExternalValue> {
    let realized = <&baml_type::RealizedTy<baml_type::TypeName>>::try_from(ty).map_err(|_| {
        anyhow!("the parameter has the generic type {ty}; JSON arguments need a concrete type")
    })?;
    engine
        .deserialize_json(json_text, realized, |type_args| {
            helper_context.call_context(type_args)
        })
        .await
        .map_err(|e| anyhow!("baml.json.decode failed: {e:?}"))
}

#[cfg(test)]
mod tests {
    use bex_engine::BexEngine;
    use sys_native::SysOpsExt;

    use super::*;

    fn engine(source: &str) -> Arc<BexEngine> {
        let snapshot = baml_tests::engine::compile_source(source);
        Arc::new(
            BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
                .expect("BexEngine::new should succeed"),
        )
    }

    fn ty_string() -> RuntimeTy {
        RuntimeTy::String
    }
    fn ty_int() -> RuntimeTy {
        RuntimeTy::Int
    }

    #[test]
    fn clamp_exit_code_in_range_is_lossless() {
        assert_eq!(clamp_exit_code(0), 0);
        assert_eq!(clamp_exit_code(1), 1);
        assert_eq!(clamp_exit_code(7), 7);
        assert_eq!(clamp_exit_code(255), 255);
    }

    #[test]
    fn clamp_exit_code_saturates_on_overflow() {
        assert_eq!(clamp_exit_code(i64::MAX), i32::MAX);
        assert_eq!(clamp_exit_code(i64::MIN), i32::MIN);
    }

    #[tokio::test]
    async fn validate_help_param_rejects_help_named_param() {
        let eng = engine(r#"function Entry(help: string) -> string { help }"#);
        let err = validate_help_param(&eng, "user.Entry").unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("`help`"), "got: {msg}");
        assert!(msg.to_lowercase().contains("rename"), "got: {msg}");
    }

    #[tokio::test]
    async fn validate_help_param_allows_other_names() {
        let eng = engine(r#"function Entry(text: string) -> string { text }"#);
        validate_help_param(&eng, "user.Entry").unwrap();
    }

    #[tokio::test]
    async fn validate_help_param_parameterless_passes() {
        let eng = engine("function main() -> int { 1 }");
        validate_help_param(&eng, "user.main").unwrap();
    }

    #[tokio::test]
    async fn validate_help_param_propagates_lookup_failure() {
        let eng = engine("function main() -> int { 1 }");
        let err = validate_help_param(&eng, "DoesNotExist").unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("DoesNotExist"), "got: {msg}");
    }

    fn cli_values(pairs: &[(&str, BexExternalValue)]) -> HashMap<String, BexExternalValue> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[tokio::test]
    async fn build_args_primitive_via_cli() {
        let eng = engine(r#"function main(text: string) -> string { text }"#);
        let args = build_args_from_signature(
            &eng,
            cli_values(&[("text", BexExternalValue::String("hi".into()))]),
            None,
            &["text".to_string()],
            &[ty_string()],
            &[false],
        )
        .await
        .unwrap();
        assert_eq!(args.len(), 1);
    }

    #[tokio::test]
    async fn build_args_missing_required_errors_with_hint() {
        let eng = engine(r#"function main(text: string) -> string { text }"#);
        let err = build_args_from_signature(
            &eng,
            HashMap::new(),
            None,
            &["text".to_string()],
            &[ty_string()],
            &[false],
        )
        .await
        .unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("missing required argument"), "got: {msg}");
        assert!(msg.contains("--"), "got: {msg}");
    }

    #[tokio::test]
    async fn json_arguments_hydrate_each_parameter_against_its_type() {
        let eng = engine(
            r#"class Point { x int  y int }
function main(p: Point, tag: string, count: int = 10) -> string { tag }"#,
        );
        let name = eng.find_user_function("main").unwrap().qualified_name;
        let helper = HelperCallContext::disabled();
        let hydrate = |json: &'static str| {
            let eng = Arc::clone(&eng);
            let helper = helper.clone();
            let name = name.clone();
            async move {
                eng.json_arguments(&name, json, |type_args| helper.call_context(type_args))
                    .await
            }
        };

        let args = hydrate(r#"{"p": {"x": 1, "y": 2}, "tag": "t"}"#)
            .await
            .unwrap();
        assert_eq!(args.len(), 2);
        assert!(matches!(args["tag"], BexExternalValue::String(_)));
        assert!(matches!(args["p"], BexExternalValue::Instance { .. }));

        let missing = hydrate(r#"{"tag": "t"}"#).await.unwrap_err().to_string();
        assert!(
            missing.contains("missing required argument `p`"),
            "got: {missing}"
        );
        let unknown = hydrate(r#"{"p": {"x": 1, "y": 2}, "tag": "t", "zzz": 1}"#)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            unknown.contains("unknown argument(s): zzz"),
            "got: {unknown}"
        );
        let wrong = hydrate(r#"{"p": 5, "tag": "t"}"#)
            .await
            .unwrap_err()
            .to_string();
        assert!(wrong.starts_with("argument `p`:"), "got: {wrong}");
        let not_object = hydrate("[1]").await.unwrap_err().to_string();
        assert!(not_object.contains("JSON object"), "got: {not_object}");
    }

    #[tokio::test]
    async fn build_args_defaulted_param_yields_omitted() {
        let eng = engine(r#"function main(text: string, count: int = 10) -> string { text }"#);
        let args = build_args_from_signature(
            &eng,
            cli_values(&[("text", BexExternalValue::String("hi".into()))]),
            None,
            &["text".to_string(), "count".to_string()],
            &[ty_string(), ty_int()],
            &[false, true],
        )
        .await
        .unwrap();
        assert_eq!(args.len(), 2);
        match &args[1] {
            BexCallArg::OmittedDefault => {}
            BexCallArg::Provided(_) => {
                panic!("expected OmittedDefault for `count`, got Provided")
            }
        }
    }

    #[tokio::test]
    async fn build_args_cli_overrides_json() {
        let eng = engine(r#"function main(text: string) -> string { text }"#);
        let json: serde_json::Value = serde_json::json!({"text": "from-json"});
        let args = build_args_from_signature(
            &eng,
            cli_values(&[("text", BexExternalValue::String("from-cli".into()))]),
            Some(&json),
            &["text".to_string()],
            &[ty_string()],
            &[false],
        )
        .await
        .unwrap();
        match &args[0] {
            BexCallArg::Provided(v) => match v.as_ref() {
                BexExternalValue::String(s) => assert_eq!(s, "from-cli"),
                other => panic!("got {other:?}"),
            },
            BexCallArg::OmittedDefault => panic!("expected Provided, got OmittedDefault"),
        }
    }

    #[tokio::test]
    async fn build_args_json_args_must_be_object() {
        let eng = engine(r#"function main(text: string) -> string { text }"#);
        let json: serde_json::Value = serde_json::json!("just a string");
        let err = build_args_from_signature(
            &eng,
            HashMap::new(),
            Some(&json),
            &["text".to_string()],
            &[ty_string()],
            &[false],
        )
        .await
        .unwrap_err();
        assert!(format!("{err}").contains("must be a JSON object"));
    }
}
