use bex2_abi::telemetry::{TraceContext, TraceContextPatch, TraceScalar};
use btel_types::context::{Context, ContextPatch, ContextValue};

pub(super) fn apply(context: &Context, patch: &TraceContextPatch) -> Context {
    context.with_patch(&ContextPatch {
        distinct_id: patch.distinct_id.clone(),
        metadata: patch
            .metadata
            .iter()
            .map(|(key, value)| {
                let value = value.as_ref().map(|value| match value {
                    TraceScalar::Text(value) => ContextValue::String(value.clone()),
                    TraceScalar::Int(value) => ContextValue::Int(*value),
                    TraceScalar::Float(value) => ContextValue::Float(*value),
                    TraceScalar::Bool(value) => ContextValue::Bool(*value),
                });
                (key.clone(), value)
            })
            .collect(),
    })
}

pub fn export(context: &Context) -> TraceContext {
    TraceContext {
        distinct_id: context.distinct_id().map(str::to_owned),
        metadata: context
            .metadata()
            .iter()
            .map(|(key, value)| {
                let value = match value {
                    ContextValue::String(value) => TraceScalar::Text(value.clone()),
                    ContextValue::Int(value) => TraceScalar::Int(*value),
                    ContextValue::Float(value) => TraceScalar::Float(*value),
                    ContextValue::Bool(value) => TraceScalar::Bool(*value),
                };
                (key.clone(), value)
            })
            .collect(),
    }
}

/// Accept the same inline JSON as source CLI execution. Packed binaries can
/// also read the source from a file, before the program changes directories.
pub fn launch_context(
    app_version: Option<&str>,
    context_json: Option<&str>,
) -> std::io::Result<Context> {
    use std::io::{self, Read};

    let parse = |json: &str| {
        let parsed = serde_json::from_str(json).map_err(io::Error::other)?;
        btel_types::context::parse_launch_context(&parsed).map_err(io::Error::other)
    };
    let caller = if let Some(json) = context_json {
        parse(json)?
    } else {
        match std::env::var("BAML_CONTEXT") {
            Ok(value) => {
                let json = if value == "-" {
                    let mut json = String::new();
                    io::stdin().read_to_string(&mut json)?;
                    json
                } else if let Some(path) = value.strip_prefix('@') {
                    std::fs::read_to_string(path)?
                } else {
                    value
                };
                parse(&json)?
            }
            Err(std::env::VarError::NotPresent) => Context::default(),
            Err(error) => return Err(io::Error::other(error)),
        }
    };
    let mut patch = ContextPatch::default();
    for (key, value) in [
        ("baml.ctx.baml_version", baml_version::CANONICAL_VERSION),
        ("baml.ctx.os", std::env::consts::OS),
        ("baml.ctx.architecture", std::env::consts::ARCH),
    ] {
        patch
            .metadata
            .insert(key.into(), Some(ContextValue::String(value.into())));
    }
    let ci = std::env::var("CI").is_ok_and(|value| {
        !matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "no" | "off"
        )
    });
    patch
        .metadata
        .insert("baml.ctx.is_ci".into(), Some(ContextValue::Bool(ci)));
    if let Some(version) = app_version {
        patch.metadata.insert(
            "baml.ctx.app_version".into(),
            Some(ContextValue::String(version.into())),
        );
    }
    Ok(caller.with_patch(&patch))
}
