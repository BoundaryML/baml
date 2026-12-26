#![allow(non_snake_case, non_camel_case_types)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;
pub mod jsonish;

use crate::bindings::{
    Gc, Panic, Root, Str,
    sap::{_JsonishKind, _JsonishValue},
};

pub struct Natives;

/// Strips diacritics and expands common European ligatures for fuzzy matching.
pub fn remove_accents(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;

    let s = s
        .replace('ß', "ss")
        .replace('æ', "ae")
        .replace('Æ', "AE")
        .replace('ø', "o")
        .replace('Ø', "O")
        .replace('œ', "oe")
        .replace('Œ', "OE");

    s.nfkd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect()
}

fn convert_jsonish_value<'s>(
    gc: &mut Gc<'s>,
    val: &jsonish::Value<'_>,
    next_id: &mut i64,
) -> Root<'s, _JsonishValue::Instance> {
    let id = *next_id;
    *next_id += 1;

    match val {
        jsonish::Value::String(s, c) => {
            let text = gc.alloc_str(s);
            let keys = gc.array_builder::<Str>(0).finish();
            let items = gc.array_builder::<_JsonishValue::Instance>(0).finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::String,
                *c == jsonish::CompletionState::Complete,
                text,
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::Number(n, c) => {
            let num_text = n.to_string();
            let text = gc.alloc_str(&num_text);
            let keys = gc.array_builder::<Str>(0).finish();
            let items = gc.array_builder::<_JsonishValue::Instance>(0).finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::Number,
                *c == jsonish::CompletionState::Complete,
                text,
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::Boolean(b) => {
            let text = gc.alloc_str("");
            let keys = gc.array_builder::<Str>(0).finish();
            let items = gc.array_builder::<_JsonishValue::Instance>(0).finish();
            _JsonishValue::alloc(gc, id, _JsonishKind::Bool, true, text, *b, 0, keys, items)
        }
        jsonish::Value::Null => {
            let text = gc.alloc_str("");
            let keys = gc.array_builder::<Str>(0).finish();
            let items = gc.array_builder::<_JsonishValue::Instance>(0).finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::Null,
                true,
                text,
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::Object(entries, c) => {
            let text = gc.alloc_str("");
            let mut keys = gc.array_builder::<Str>(entries.len());
            let mut items = gc.array_builder::<_JsonishValue::Instance>(entries.len());
            for (k, v) in entries {
                let _ = gc.try_scoped_unit::<core::convert::Infallible>(|gc| {
                    let key_root = gc.alloc_str(k.as_ref());
                    keys.push(gc, key_root);
                    let val_root = convert_jsonish_value(gc, v, next_id);
                    items.push(gc, val_root);
                    Ok(())
                });
            }
            let keys = keys.finish();
            let items = items.finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::Object,
                *c == jsonish::CompletionState::Complete,
                text,
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::Array(elems, c) => {
            let text = gc.alloc_str("");
            let keys = gc.array_builder::<Str>(0).finish();
            let mut items = gc.array_builder::<_JsonishValue::Instance>(elems.len());
            for v in elems {
                let _ = gc.try_scoped_unit::<core::convert::Infallible>(|gc| {
                    let val_root = convert_jsonish_value(gc, v, next_id);
                    items.push(gc, val_root);
                    Ok(())
                });
            }
            let items = items.finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::Array,
                *c == jsonish::CompletionState::Complete,
                text,
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::Markdown(tag, inner, c) => {
            let text = gc.alloc_str(tag);
            let keys = gc.array_builder::<Str>(0).finish();
            let mut items = gc.array_builder::<_JsonishValue::Instance>(1);
            let _ = gc.try_scoped_unit::<core::convert::Infallible>(|gc| {
                let child = convert_jsonish_value(gc, inner, next_id);
                items.push(gc, child);
                Ok(())
            });
            let items = items.finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::Markdown,
                *c == jsonish::CompletionState::Complete,
                text,
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::FixedJson(inner, fixes) => {
            let text = gc.alloc_str("");
            let keys = gc.array_builder::<Str>(0).finish();
            let mut items = gc.array_builder::<_JsonishValue::Instance>(1);
            let _ = gc.try_scoped_unit::<core::convert::Infallible>(|gc| {
                let child = convert_jsonish_value(gc, inner, next_id);
                items.push(gc, child);
                Ok(())
            });
            let items = items.finish();
            #[allow(clippy::cast_possible_wrap)]
            let fix_count = fixes.len() as i64;
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::FixedJson,
                *inner.completion_state() == jsonish::CompletionState::Complete,
                text,
                false,
                fix_count,
                keys,
                items,
            )
        }
        jsonish::Value::AnyOf(choices, raw) => {
            let text = gc.alloc_str(raw);
            let keys = gc.array_builder::<Str>(0).finish();
            let mut items = gc.array_builder::<_JsonishValue::Instance>(choices.len());
            for v in choices {
                let _ = gc.try_scoped_unit::<core::convert::Infallible>(|gc| {
                    let val_root = convert_jsonish_value(gc, v, next_id);
                    items.push(gc, val_root);
                    Ok(())
                });
            }
            let items = items.finish();
            _JsonishValue::alloc(
                gc,
                id,
                _JsonishKind::AnyOf,
                *val.completion_state() == jsonish::CompletionState::Complete,
                text,
                false,
                0,
                keys,
                items,
            )
        }
    }
}

impl crate::bindings::sap::Rust for Natives {
    fn _jsonish_parse<'s>(
        gc: &mut Gc<'s>,
        text: Root<'s, Str>,
        is_done: bool,
    ) -> Result<Root<'s, _JsonishValue::Instance>, Panic<'s>> {
        let input = gc.str(&text).to_owned();
        let mut next_id = 0i64;
        match jsonish::parse(&input, jsonish::ParseOptions::default(), is_done) {
            Ok(val) => Ok(convert_jsonish_value(gc, &val, &mut next_id)),
            Err(err) => {
                let msg = err.to_string();
                let text = gc.alloc_str(&msg);
                let keys = gc.array_builder::<Str>(0).finish();
                let items = gc.array_builder::<_JsonishValue::Instance>(0).finish();
                Ok(_JsonishValue::alloc(
                    gc,
                    0,
                    _JsonishKind::Error,
                    true,
                    text,
                    false,
                    0,
                    keys,
                    items,
                ))
            }
        }
    }

    fn _remove_accents(s: &str) -> String {
        remove_accents(s)
    }
}
