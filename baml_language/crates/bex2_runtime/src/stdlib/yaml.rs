//! Native BEP-092 C-ABI implementation of `baml.yaml.parse`.
//!
//! YAML is parsed into the existing `baml.json.json` value algebra. Values that
//! cannot be represented there are rejected with `baml.yaml.ParseError` rather
//! than converted lossily.

use baml_heap2_types::Value;
use bex2_heap::OSWorker;
use serde::Deserialize;

use super::{
    alloc_string_keyed_map, alloc_value_array, arg, read_str_owned, throw_baml_error, write_out,
};

#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_yaml_5_parse")]
pub unsafe extern "C" fn baml_yaml_parse(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let input = unsafe { read_str_owned(arg(argv, 0)) };

    match parse_yaml(w, &input) {
        Ok(val) => unsafe { write_out(out, val) },
        Err(msg) => {
            throw_baml_error(w, "yaml.ParseError", &msg);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

fn parse_yaml(w: &mut OSWorker, s: &str) -> Result<Value, String> {
    let mut docs = serde_yaml::Deserializer::from_str(s);
    let Some(first_doc) = docs.next() else {
        return Ok(Value::NULL);
    };

    let parsed = serde_yaml::Value::deserialize(first_doc).map_err(|e| e.to_string())?;

    if docs.next().is_some() {
        return Err(
            "YAML stream contains multiple documents; baml.yaml.parse accepts exactly one document"
                .to_string(),
        );
    }

    convert_yaml_value(w, parsed)
}

fn convert_yaml_value(w: &mut OSWorker, value: serde_yaml::Value) -> Result<Value, String> {
    match value {
        serde_yaml::Value::Null => Ok(Value::NULL),
        serde_yaml::Value::Bool(b) => Ok(Value::bool(b)),
        serde_yaml::Value::Number(n) => convert_yaml_number(&n),
        serde_yaml::Value::String(s) => Ok(w.alloc_string(&s)),
        serde_yaml::Value::Sequence(values) => {
            let mark = w.root_mark();
            let mut roots = Vec::with_capacity(values.len());
            for item in values {
                match convert_yaml_value(w, item) {
                    Ok(v) => roots.push(w.push_root(v)),
                    Err(msg) => {
                        w.pop_roots_to(mark);
                        return Err(msg);
                    }
                }
            }
            let elems: Vec<Value> = roots.into_iter().map(|r| w.get_root(r)).collect();
            let arr = alloc_value_array(w, &elems);
            w.pop_roots_to(mark);
            Ok(arr)
        }
        serde_yaml::Value::Mapping(map) => {
            let mark = w.root_mark();
            let mut entries: Vec<(String, usize)> = Vec::with_capacity(map.len());
            for (k, v) in map {
                let serde_yaml::Value::String(key) = k else {
                    w.pop_roots_to(mark);
                    return Err(
                        "YAML mappings must use string keys to fit baml.json.json".to_string()
                    );
                };
                match convert_yaml_value(w, v) {
                    Ok(val) => {
                        let r = w.push_root(val);
                        entries.push((key, r));
                    }
                    Err(msg) => {
                        w.pop_roots_to(mark);
                        return Err(msg);
                    }
                }
            }
            let pairs: Vec<(String, Value)> = entries
                .into_iter()
                .map(|(k, r)| (k, w.get_root(r)))
                .collect();
            let map_val = alloc_string_keyed_map(w, pairs);
            w.pop_roots_to(mark);
            Ok(map_val)
        }
        serde_yaml::Value::Tagged(_) => {
            Err("YAML tags are not supported by baml.yaml.parse".to_string())
        }
    }
}

fn convert_yaml_number(n: &serde_yaml::Number) -> Result<Value, String> {
    if let Some(i) = n.as_i64() {
        return Ok(Value::int(i));
    }

    if n.is_u64() {
        return Err("YAML integer is outside BAML int range".to_string());
    }

    let Some(f) = n.as_f64() else {
        return Err("YAML number cannot be represented as a BAML int or float".to_string());
    };

    if !f.is_finite() {
        return Err("YAML non-finite floats are not supported by baml.yaml.parse".to_string());
    }

    Ok(Value::float(f))
}
