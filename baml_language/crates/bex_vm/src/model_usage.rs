use bex_vm_types::Value;
use btel_records::ModelUsage;

use crate::BexVm;

impl BexVm {
    #[cold]
    pub(crate) fn charge_model_usage(&mut self, turn: Value) {
        if self.telemetry.is_none() {
            return;
        }
        let entries = self.turn_usage(turn);
        if let Some(telemetry) = &mut self.telemetry
            && !entries.is_empty()
        {
            telemetry.charge_model_usage(entries);
        }
    }

    fn turn_usage(&self, turn: Value) -> Vec<ModelUsage> {
        let Some(calls) = self.field(turn, "calls") else {
            return Vec::new();
        };
        let Ok(calls) = self.as_array(&calls) else {
            return Vec::new();
        };
        let calls: Vec<Value> = calls.iter().copied().collect();
        calls
            .into_iter()
            .filter_map(|call| {
                let usage = self.field(call, "usage").filter(|usage| !usage.is_null())?;
                let count = |name: &str| {
                    self.field(usage, name)
                        .and_then(|value| u64::try_from(value.as_int()?).ok())
                };
                let key = self.field(call, "resolved_model")?;
                let text = |name: &str| {
                    self.field(key, name).and_then(|value| {
                        self.as_string(&value).ok().map(|s| Box::from(s.as_str()))
                    })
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

    fn field(&self, value: Value, name: &str) -> Option<Value> {
        let instance = self.as_instance(&value).ok()?;
        let class = instance.class_object();
        let index = class
            .instance_fields()
            .iter()
            .position(|field| field.name == name)?;
        Some(instance.load_value(index))
    }
}
