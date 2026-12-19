#![allow(clippy::print_stdout)]

use std::sync::Arc;

use anyhow::{Result, anyhow};
use bex_engine::{BexCallArg, BexEngine, BexExternalValue};

use crate::HelperCallContext;

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

pub async fn write_output_with_context(
    engine: &Arc<BexEngine>,
    value: BexExternalValue,
    format: OutputFormat,
    helper_context: &HelperCallContext,
    before_print: impl FnOnce(),
) -> Result<()> {
    match format {
        OutputFormat::Text => {
            before_print();
            println!("{}", format_value(&value));
            Ok(())
        }
        OutputFormat::Json => {
            let text = serialize_via_baml_json(engine, value, helper_context).await?;
            before_print();
            println!("{text}");
            Ok(())
        }
    }
}

async fn serialize_via_baml_json(
    engine: &Arc<BexEngine>,
    value: BexExternalValue,
    helper_context: &HelperCallContext,
) -> Result<String> {
    let result = engine
        .call_function_bound_args(
            "baml.json.stringify",
            vec![
                BexCallArg::Provided(Box::new(value.into_host_value())),
                BexCallArg::OmittedDefault,
                BexCallArg::OmittedDefault,
                BexCallArg::OmittedDefault,
            ],
            helper_context.call_context(indexmap::IndexMap::new()),
            true,
        )
        .await
        .map_err(|e| anyhow!("baml.json.stringify failed: {e:?}"))?;
    match result {
        BexExternalValue::String(s) => Ok(s.to_string()),
        other => Err(anyhow!(
            "baml.json.stringify returned non-string value: {other:?}"
        )),
    }
}

pub fn format_value(value: &BexExternalValue) -> String {
    value.render_readable()
}
