#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

use serde::Deserialize as _;

use crate::bindings::{Any, Gc, GcThrow, Root, Str, yaml::ParseError};

pub struct Natives;

impl crate::bindings::yaml::Rust for Natives {
    fn parse<'s>(
        gc: &mut Gc<'s>,
        s: Root<'s, Str>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, ParseError::Instance>>> {
        let input = gc.str(&s).to_owned();
        parse_yaml(gc, &input)
            .map_err(|message| GcThrow::Error(gc.alloc_owned(ParseError::Owned { message })))
    }
}

fn parse_yaml<'s>(gc: &mut Gc<'s>, s: &str) -> Result<Root<'s, Any>, String> {
    let mut docs = serde_yaml::Deserializer::from_str(s);
    let Some(first_doc) = docs.next() else {
        return Ok(gc.alloc_null());
    };

    let parsed = serde_yaml::Value::deserialize(first_doc).map_err(|e| e.to_string())?;

    if docs.next().is_some() {
        return Err(
            "YAML stream contains multiple documents; baml.yaml.parse accepts exactly one document"
                .to_owned(),
        );
    }

    convert_yaml_value(gc, parsed)
}

fn convert_yaml_value<'s>(
    gc: &mut Gc<'s>,
    value: serde_yaml::Value,
) -> Result<Root<'s, Any>, String> {
    match value {
        serde_yaml::Value::Null => Ok(gc.alloc_null()),
        serde_yaml::Value::Bool(b) => Ok(gc.alloc_bool(b)),
        serde_yaml::Value::Number(n) => convert_yaml_number(gc, &n),
        serde_yaml::Value::String(s) => Ok(gc.alloc_str(&s).into_any()),
        serde_yaml::Value::Sequence(values) => {
            let mut builder = gc.array_builder::<Any>(values.len());
            for item in values {
                gc.try_scoped_unit::<String>(|sub| {
                    let elem = convert_yaml_value(sub, item)?;
                    builder.push(sub, elem);
                    Ok(())
                })?;
            }
            Ok(builder.finish().into_any())
        }
        serde_yaml::Value::Mapping(map) => {
            let mut builder = gc.map_builder::<Str, Any>(map.len());
            for (k, v) in map {
                let serde_yaml::Value::String(key) = k else {
                    return Err(
                        "YAML mappings must use string keys to fit baml.json.json".to_owned()
                    );
                };
                gc.try_scoped_unit::<String>(|sub| {
                    let k_root = sub.alloc_str(&key);
                    let v_root = convert_yaml_value(sub, v)?;
                    builder.insert(sub, k_root, v_root);
                    Ok(())
                })?;
            }
            Ok(builder.finish().into_any())
        }
        serde_yaml::Value::Tagged(_) => {
            Err("YAML tags are not supported by baml.yaml.parse".to_owned())
        }
    }
}

fn convert_yaml_number<'s>(
    gc: &mut Gc<'s>,
    n: &serde_yaml::Number,
) -> Result<Root<'s, Any>, String> {
    if let Some(i) = n.as_i64() {
        return Ok(gc.alloc_int(i));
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

    Ok(gc.alloc_float(f))
}
