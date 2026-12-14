use bex_vm_types::Value;

use super::{BamlClassErrorsStackTrace, BamlNamespaceErrors, PackageBamlImpl, view};
use crate::{
    BexVm,
    errors::{VmRustFnError, format_traceback},
};

impl BamlNamespaceErrors for PackageBamlImpl {}

impl BamlClassErrorsStackTrace for PackageBamlImpl {
    #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
    fn _to_string_impl(
        vm: &mut BexVm,
        stacktrace: &Value,
    ) -> Result<bex_str::BexStr, VmRustFnError> {
        let instance = vm.as_instance(stacktrace)?;
        let stacktrace = view::errors::StackTrace {
            instance: &instance,
        };
        let frames = stacktrace.frames(vm);

        let frame_instances: Vec<_> = frames
            .iter()
            .map(|frame_value| {
                vm.as_instance(frame_value)
                    .expect("StackFrame: expected Instance")
            })
            .collect();
        let frame_views: Vec<_> = frame_instances
            .iter()
            .map(|instance| view::errors::StackFrame { instance })
            .collect();

        let out = format_traceback(frame_views.iter().map(|frame| {
            (
                frame.file(vm),
                frame.line() as usize,
                frame.function_name(vm),
            )
        }));

        Ok(bex_str::BexStr::from(out.trim_end().to_string()))
    }
}
