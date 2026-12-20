use std::sync::Arc;

use bex_heap::TlabHolder;
use bex_str::BexStr;
use bex_vm_types::{InstanceRef, Object, PromptAst, PromptAstSimple, RealizedTy, types::Value};

use crate::{
    BexVm,
    package_ai::{BamlNamespaceInternal, BamlPackageAi, PackageAiImpl},
    package_load::StdlibClass,
};

/// The `args` of an `ai.CacheDelimiter` instance, which is what `${cache(args)}`
/// interpolates. `None` for any other value.
fn cache_delimiter_args(vm: &BexVm, value: Value) -> Option<Value> {
    let instance = vm.get_instance(value.as_object_ptr()?)?;
    if !vm.stdlib_heads().is_class(
        StdlibClass::CacheDelimiter,
        instance.class_object().type_tag,
    ) {
        return None;
    }
    Some(instance.load_value(0))
}

fn read_instance_field(instance: InstanceRef, name: &str) -> Option<Value> {
    let slot = instance
        .class_object()
        .instance_fields()
        .iter()
        .position(|field| field.name == name)?;
    Some(instance.load_value(slot))
}

/// Allocate a plain `ai.Prompt` instance from a portable [`PromptAst`].
pub fn alloc_prompt(vm: &mut BexVm, prompt: &PromptAst) -> Value {
    let messages = prompt.to_structured_messages();
    let prompt_class = vm.lang_object(crate::lang_items::AI_PROMPT);
    let message_class = vm.lang_object(crate::lang_items::AI_PROMPT_MESSAGE);
    let part_ty = match vm.get_object(message_class) {
        Object::Class(cls) => cls
            .instance_fields()
            .iter()
            .find(|field| field.name == "parts")
            .and_then(|field| RealizedTy::try_from(&field.field_type).ok())
            .and_then(|ty| match ty {
                RealizedTy::List(elem) => Some(*elem),
                _ => None,
            })
            .unwrap_or_else(RealizedTy::unknown),
        _ => RealizedTy::unknown(),
    };
    let msg_values: Vec<Value> = messages
        .into_iter()
        .map(|(role, content, metadata)| {
            let role = Value::object(vm.alloc_string(role));
            let readable = Value::object(vm.alloc_string(content.to_text()));
            let parts = prompt_content_values(vm, content.as_ref());
            let parts = Value::object(vm.alloc_array(part_ty.clone(), parts));
            let metadata = prompt_metadata_value(vm, metadata);
            Value::object(vm.alloc_instance(message_class, vec![role, readable, parts, metadata]))
        })
        .collect();
    let msg_ty = vm
        .lang_head(crate::lang_items::AI_PROMPT_MESSAGE)
        .map_or_else(RealizedTy::unknown, |head| {
            RealizedTy::Class(head, Box::new([]))
        });
    let messages_array = Value::object(vm.alloc_array(msg_ty, msg_values));
    Value::object(vm.alloc_instance(prompt_class, vec![messages_array]))
}

/// Reconstruct a portable [`PromptAst`] from a plain `ai.Prompt` instance.
pub fn read_prompt(vm: &BexVm, instance: InstanceRef) -> Option<Arc<PromptAst>> {
    let messages_val = read_instance_field(instance, "_messages")?;
    let messages = match vm.get_object(messages_val.as_object_ptr()?) {
        Object::Array(values) => values.to_vec(),
        _ => return None,
    };

    let mut nodes: Vec<Arc<PromptAst>> = Vec::with_capacity(messages.len());
    for msg_val in messages {
        let msg = vm.get_instance(msg_val.as_object_ptr()?)?;
        let role_val = read_instance_field(msg, "role")?;
        let role = vm.as_string(&role_val).ok()?.as_str().to_string();
        let parts_val = read_instance_field(msg, "parts")?;
        let parts_raw = match vm.get_object(parts_val.as_object_ptr()?) {
            Object::Array(values) => values.to_vec(),
            _ => return None,
        };
        let mut parts: Vec<Arc<PromptAstSimple>> = Vec::with_capacity(parts_raw.len());
        for part_val in parts_raw {
            if let Ok(text) = vm.as_string(&part_val) {
                parts.push(Arc::new(PromptAstSimple::String(text.as_str().to_string())));
            } else if let Some(media) = super::json::read_media_value(vm, part_val) {
                parts.push(Arc::new(PromptAstSimple::Media(media)));
            } else {
                let args_val = cache_delimiter_args(vm, part_val)?;
                let args = super::json::json_value_to_serde(vm, args_val).ok()?;
                parts.push(Arc::new(PromptAstSimple::CacheDelimiter(args)));
            }
        }
        let content = match parts.len() {
            0 => Arc::new(PromptAstSimple::String(String::new())),
            1 => parts.pop().expect("checked length == 1"),
            _ => Arc::new(PromptAstSimple::Multiple(parts)),
        };
        let metadata_val = read_instance_field(msg, "metadata")?;
        let metadata = super::json::json_value_to_serde(vm, metadata_val).ok()?;
        let is_empty_metadata = match &metadata {
            serde_json::Value::Null => true,
            serde_json::Value::Object(map) => map.is_empty(),
            _ => false,
        };
        if role.is_empty() && is_empty_metadata {
            nodes.push(Arc::new(PromptAst::Simple(content)));
        } else {
            nodes.push(Arc::new(PromptAst::Message {
                role,
                content,
                metadata,
            }));
        }
    }

    if nodes.len() == 1 {
        Some(nodes.pop().expect("checked length == 1"))
    } else {
        Some(Arc::new(PromptAst::Vec(nodes)))
    }
}

/// A message's per-message metadata as the `map<string, json>` the stdlib
/// declares. A node that carried none holds `Value::Null` in the AST, so
/// anything that is not a JSON object materializes as an empty map rather than
/// breaking the declared field type.
fn prompt_metadata_value(vm: &mut BexVm, metadata: serde_json::Value) -> Value {
    let metadata = match metadata {
        serde_json::Value::Object(_) => metadata,
        _ => serde_json::Value::Object(serde_json::Map::new()),
    };
    super::json::serde_to_value(vm, &metadata)
}

fn prompt_content_values(vm: &mut BexVm, content: &PromptAstSimple) -> Vec<Value> {
    match content {
        PromptAstSimple::String(text) => vec![Value::object(vm.alloc_string(text.clone()))],
        PromptAstSimple::Media(media) => vec![vm.alloc_media(media)],
        PromptAstSimple::CacheDelimiter(args) => {
            let class = vm.lang_object(crate::lang_items::AI_CACHE_DELIMITER);
            let args = super::json::serde_to_value(vm, args);
            vec![Value::object(vm.alloc_instance(class, vec![args]))]
        }
        PromptAstSimple::Multiple(parts) => parts
            .iter()
            .flat_map(|part| prompt_content_values(vm, part.as_ref()))
            .collect(),
    }
}

/// `ai.internal._describe_unreadable_credential_file`, by the classification
/// `GOOGLE_APPLICATION_CREDENTIALS` errors use.
#[cfg(not(target_arch = "wasm32"))]
fn describe_unreadable_credential_file(
    setting: &str,
    value: &str,
    read_error: &str,
    document_option: &str,
) -> String {
    use google_cloud_auth::PathSetting;
    let held = PathSetting::classify(value);
    let described = held.describe_unreadable(setting);
    match held {
        PathSetting::Path(_) => format!("{described}: {read_error}"),
        PathSetting::Document { .. } => {
            format!("{described}; pass the document through {document_option} instead")
        }
        PathSetting::Empty
        | PathSetting::QuotedPath(_)
        | PathSetting::PaddedPath(_)
        | PathSetting::Unrecognized { .. } => described,
    }
}

/// `ai.internal._describe_unreadable_credential_file` where the classifier is
/// not built: Google auth is native-only, so a credential file can name
/// nothing usable here, and the value is described by its length alone.
#[cfg(target_arch = "wasm32")]
fn describe_unreadable_credential_file(
    setting: &str,
    value: &str,
    _read_error: &str,
    _document_option: &str,
) -> String {
    format!(
        "{setting} names no readable file (the value, {} characters, is not shown)",
        value.chars().count()
    )
}

impl BamlNamespaceInternal for PackageAiImpl {
    fn _sanitize_text(text: &BexStr) -> BexStr {
        BexStr::from(btel_settings::network::sanitize_text(
            text.as_str(),
            btel_settings::network::Scrub::Log,
        ))
    }

    fn _describe_unreadable_credential_file(
        setting: &BexStr,
        value: &BexStr,
        read_error: &BexStr,
        document_option: &BexStr,
    ) -> BexStr {
        BexStr::from(describe_unreadable_credential_file(
            setting.as_str(),
            value.as_str(),
            read_error.as_str(),
            document_option.as_str(),
        ))
    }

    fn _sanitize_request_header(name: &BexStr, value: &BexStr) -> BexStr {
        BexStr::from(btel_settings::network::sanitize_request_header(
            name.as_str(),
            value.as_str(),
            btel_settings::network::Scrub::Log,
        ))
    }
}

impl BamlPackageAi for PackageAiImpl {}
