use std::fmt::Write;

use bex_vm_types::types::Value;

use super::{BamlClassErrorsContext, BamlClassErrorsStackTrace, PackageBamlImpl, view};
use crate::{BexVm, errors::VmRustFnError};

fn render_error_value(vm: &BexVm, value: Value) -> String {
    if let Ok(message) = vm.as_string(&value) {
        return message.to_string();
    }
    super::root::render_value_structural(vm, value, false)
}

const CHAIN_SEPARATOR: &str = "\n\nDuring handling of the above error, another error occurred:\n\n";

impl BamlClassErrorsContext for PackageBamlImpl {
    #[allow(clippy::used_underscore_items)]
    fn _to_string_impl(vm: &mut BexVm, ctx: &Value) -> Result<bex_str::BexStr, VmRustFnError> {
        let instance = vm.as_instance(ctx)?;
        let ctx = view::errors::Context {
            instance: &instance,
        };
        let mut links: Vec<(Value, Value)> = vec![(ctx.error(), ctx.stack_trace())];
        let mut cause = ctx.cause(vm);
        while let Some(cause_value) = cause {
            let instance = vm
                .as_instance(&cause_value)
                .expect("baml.errors.Context.cause: expected Instance");
            let link = view::errors::Context {
                instance: &instance,
            };
            links.push((link.error(), link.stack_trace()));
            cause = link.cause(vm);
        }

        let mut out = String::new();
        for (i, (error, stack_trace)) in links.iter().rev().enumerate() {
            if i > 0 {
                out.push_str(CHAIN_SEPARATOR);
            }

            let trace =
                <PackageBamlImpl as BamlClassErrorsStackTrace>::_to_string_impl(vm, stack_trace)?;
            let _ = write!(out, "{trace}");

            let _ = write!(out, "\n{}", render_error_value(vm, *error));
        }

        Ok(bex_str::BexStr::from(out.trim_end().to_string()))
    }
}
