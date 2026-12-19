use super::completions::Completions;
use crate::resolve::CallPosition;

pub(crate) fn complete(call: &CallPosition, out: &mut Completions<'_>) {
    let baml_type::Ty::Function { params, .. } = &call.callee else {
        return;
    };
    for param in params {
        let Some(name) = &param.name else {
            continue;
        };
        if param.mode != baml_type::FunctionParamMode::Optional {
            continue;
        }
        if call.written.iter().any(|written| written == name) {
            continue;
        }
        out.add_argument_label(name, &param.ty);
    }
}
