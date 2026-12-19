use std::{collections::HashMap, sync::Arc};

use indexmap::IndexMap;

use crate::{BexCallArg, BexEngine, BexExternalValue, EngineError, FunctionCallContext, RuntimeTy};

#[derive(Debug, thiserror::Error)]
pub enum JsonArgumentsError {
    #[error("arguments are not valid JSON: {0}")]
    Syntax(serde_json::Error),
    #[error("arguments must be a JSON object keyed by parameter name")]
    NotAnObject,
    #[error("missing required argument `{name}` (type: {ty})")]
    Missing { name: String, ty: RuntimeTy },
    #[error("argument `{name}` has the generic type {ty}; JSON arguments need a concrete type")]
    Generic { name: String, ty: RuntimeTy },
    #[error("unknown argument(s): {}{}", shown.iter().map(bex_external_types::Bounded::as_str).collect::<Vec<_>>().join(", "), if *more == 0 { String::new() } else { format!(" (and {more} more)") })]
    Unknown {
        shown: Vec<bex_external_types::Bounded>,
        more: usize,
    },
    #[error("argument `{name}`: {source}")]
    Parameter {
        name: String,
        #[source]
        source: EngineError,
    },
    #[error(transparent)]
    Engine(EngineError),
}

impl BexEngine {
    pub async fn deserialize_json(
        self: &Arc<Self>,
        json_text: &str,
        ty: &baml_type::RealizedTy<baml_type::TypeName>,
        call_ctx: impl FnOnce(IndexMap<String, bex_external_types::WireTy>) -> FunctionCallContext,
    ) -> Result<BexExternalValue, EngineError> {
        self.call_function_bound_args(
            "baml.json.decode",
            vec![
                BexCallArg::Provided(Box::new(BexExternalValue::String(json_text.into()))),
                BexCallArg::OmittedDefault,
            ],
            call_ctx(IndexMap::from([("T".to_string(), ty.clone().into_wire())])),
            true,
        )
        .await
        .map(BexExternalValue::into_host_value)
    }

    pub async fn json_arguments(
        self: &Arc<Self>,
        function_name: &str,
        json: &str,
        call_ctx: impl Fn(IndexMap<String, bex_external_types::WireTy>) -> FunctionCallContext,
    ) -> Result<HashMap<String, BexExternalValue>, Box<JsonArgumentsError>> {
        let parsed =
            serde_json::from_str(json).map_err(|e| Box::new(JsonArgumentsError::Syntax(e)))?;
        let serde_json::Value::Object(mut fields) = parsed else {
            return Err(Box::new(JsonArgumentsError::NotAnObject));
        };
        let params: Vec<(String, RuntimeTy, bool)> = self
            .function_params(function_name)
            .map_err(|e| Box::new(JsonArgumentsError::Engine(e)))?
            .into_iter()
            .map(|(name, ty, has_default)| (name.to_string(), ty, has_default))
            .collect();
        let mut arguments = HashMap::with_capacity(params.len());
        for (name, ty, has_default) in params {
            match fields.remove(&name) {
                Some(value) => {
                    let Ok(realized) = <&baml_type::RealizedTy<baml_type::TypeName>>::try_from(&ty)
                    else {
                        return Err(Box::new(JsonArgumentsError::Generic { name, ty }));
                    };
                    let value = self
                        .deserialize_json(&value.to_string(), realized, &call_ctx)
                        .await
                        .map_err(|source| {
                            Box::new(JsonArgumentsError::Parameter {
                                name: name.clone(),
                                source,
                            })
                        })?;
                    arguments.insert(name, value);
                }
                None if has_default => {}
                None => return Err(Box::new(JsonArgumentsError::Missing { name, ty })),
            }
        }
        if !fields.is_empty() {
            const SHOWN: usize = 8;
            let more = fields.len().saturating_sub(SHOWN);
            return Err(Box::new(JsonArgumentsError::Unknown {
                shown: fields
                    .keys()
                    .take(SHOWN)
                    .map(bex_external_types::Bounded::text)
                    .collect(),
                more,
            }));
        }
        Ok(arguments)
    }
}
