#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
mod glue;

use baml_native_rt::RawVal;
use serde::Deserialize as _;

use crate::bindings::{Any, GcThrow, Root, Scope, Str, yaml::ParseError};

pub struct Natives;

impl crate::bindings::yaml::Rust for Natives {
    fn parse<'s>(
        cx: &mut Scope<'s>,
        s: Root<'s, Str>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, ParseError::Instance>>> {
        let input = cx.str_as_str(&s).to_owned();
        parse_yaml(cx, &input)
            .map_err(|message| GcThrow::Error(cx.root_owned(ParseError::Owned { message })))
    }
}

fn parse_yaml<'s>(cx: &mut Scope<'s>, s: &str) -> Result<Root<'s, Any>, String> {
    let mut docs = serde_yaml::Deserializer::from_str(s);
    let Some(first_doc) = docs.next() else {
        return Ok(cx.root_value(RawVal::NULL));
    };

    let parsed = serde_yaml::Value::deserialize(first_doc).map_err(|e| e.to_string())?;

    if docs.next().is_some() {
        return Err(
            "YAML stream contains multiple documents; baml.yaml.parse accepts exactly one document"
                .to_owned(),
        );
    }

    convert_yaml_value(cx, parsed)
}

fn convert_yaml_value<'s>(
    cx: &mut Scope<'s>,
    value: serde_yaml::Value,
) -> Result<Root<'s, Any>, String> {
    match value {
        serde_yaml::Value::Null => Ok(cx.root_value(RawVal::NULL)),
        serde_yaml::Value::Bool(b) => Ok(cx.root_value(RawVal::boolean(b))),
        serde_yaml::Value::Number(n) => Ok(cx.root_value(convert_yaml_number(&n)?)),
        serde_yaml::Value::String(s) => {
            let rooted = cx.alloc_str(&s);
            let raw = cx.raw_value(&rooted);
            Ok(cx.root_value(raw))
        }
        serde_yaml::Value::Sequence(values) => {
            let mut roots = Vec::with_capacity(values.len());
            for item in values {
                roots.push(convert_yaml_value(cx, item)?);
            }
            let elems: Vec<RawVal> = roots.iter().map(|r| cx.raw_value(r)).collect();
            let arr = cx.alloc_array::<Any>(&elems);
            let raw = cx.raw_value(&arr);
            Ok(cx.root_value(raw))
        }
        serde_yaml::Value::Mapping(map) => {
            let mut key_roots = Vec::with_capacity(map.len());
            let mut val_roots = Vec::with_capacity(map.len());
            for (k, v) in map {
                let serde_yaml::Value::String(key) = k else {
                    return Err(
                        "YAML mappings must use string keys to fit baml.json.json".to_owned()
                    );
                };
                key_roots.push(cx.alloc_str(&key));
                val_roots.push(convert_yaml_value(cx, v)?);
            }
            let keys: Vec<RawVal> = key_roots.iter().map(|r| cx.raw_value(r)).collect();
            let vals: Vec<RawVal> = val_roots.iter().map(|r| cx.raw_value(r)).collect();
            let map_root = cx.alloc_map::<Str, Any>(&keys, &vals);
            let raw = cx.raw_value(&map_root);
            Ok(cx.root_value(raw))
        }
        serde_yaml::Value::Tagged(_) => {
            Err("YAML tags are not supported by baml.yaml.parse".to_owned())
        }
    }
}

fn convert_yaml_number(n: &serde_yaml::Number) -> Result<RawVal, String> {
    if let Some(i) = n.as_i64() {
        return Ok(RawVal::int(i));
    }

    if n.is_u64() {
        return Err("YAML integer is outside BAML int range".to_owned());
    }

    let Some(f) = n.as_f64() else {
        return Err("YAML number cannot be represented as a BAML int or float".to_owned());
    };

    if !f.is_finite() {
        return Err("YAML non-finite floats are not supported by baml.yaml.parse".to_owned());
    }

    Ok(RawVal::float(f))
}
