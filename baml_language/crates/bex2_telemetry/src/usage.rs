//! Model accounting reads the turn's own calls independently of value capture.

use bex2_heap_types::{InstanceObject, ObjectLayout, Value};
use btel_records::ModelUsage;

use crate::value;

const MAX_MODELS: usize = 128;
const MAX_CALLS: usize = 4096;
const MAX_NAME: usize = 256;

unsafe fn field(value: Value, name: &str) -> Option<Value> {
    let object = value.as_ptr()?;
    if unsafe { object.as_ref().layout() } != ObjectLayout::Instance {
        return None;
    }
    let instance = unsafe { object.cast::<InstanceObject>().as_ref() };
    let class = unsafe { instance.class().as_ref() };
    let index = class
        .fields()
        .iter()
        .position(|field| &*field.name == name)?;
    Some(unsafe { instance.get_slot_unchecked(usize::from(*instance.type_args()) + index) }.get())
}

pub(super) unsafe fn read(turn: Value) -> Vec<ModelUsage> {
    let Some(calls) = (unsafe { field(turn, "calls") }) else {
        return Vec::new();
    };
    let Some((len, data)) = (unsafe { value::array(calls) }) else {
        return Vec::new();
    };
    (0..len.min(MAX_CALLS))
        .filter_map(|index| {
            let call = unsafe { (*data.add(index)).get() };
            let usage = unsafe { field(call, "usage") }?;
            if usage.is_null() {
                return None;
            }
            let key = unsafe { field(call, "resolved_model") }?;
            let count = |name| u64::try_from(unsafe { field(usage, name) }?.as_int()?).ok();
            let text = |name| {
                let value = unsafe { field(key, name) }?;
                let text = unsafe { bex2_heap::read_string_str(value) }?;
                (text.len() <= MAX_NAME).then(|| Box::<str>::from(text))
            };
            Some(ModelUsage {
                provider: text("provider")?,
                model: text("model"),
                calls: 1,
                input_tokens: count("uncached_input_tokens").or_else(|| count("input_tokens")),
                output_tokens: count("output_tokens"),
                cache_read_tokens: count("cached_input_tokens"),
                cache_write_tokens: count("cache_write_input_tokens"),
                reasoning_tokens: count("reasoning_tokens"),
            })
        })
        .collect()
}

pub(super) fn add(entries: &mut Vec<ModelUsage>, added: Vec<ModelUsage>) {
    fn add_count(target: &mut Option<u64>, value: Option<u64>) {
        if let Some(value) = value {
            *target = Some(target.unwrap_or_default().saturating_add(value));
        }
    }
    for value in added {
        if let Some(entry) = entries
            .iter_mut()
            .find(|entry| entry.provider == value.provider && entry.model == value.model)
        {
            entry.calls = entry.calls.saturating_add(value.calls);
            add_count(&mut entry.input_tokens, value.input_tokens);
            add_count(&mut entry.output_tokens, value.output_tokens);
            add_count(&mut entry.cache_read_tokens, value.cache_read_tokens);
            add_count(&mut entry.cache_write_tokens, value.cache_write_tokens);
            add_count(&mut entry.reasoning_tokens, value.reasoning_tokens);
        } else if entries.len() < MAX_MODELS {
            entries.push(value);
        }
    }
}
