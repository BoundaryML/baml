use std::sync::Arc;

use bex_heap::TlabHolder;
use bex_str::BexStr;
use bex_vm_types::{
    RealizedTy,
    types::{Object, Value},
};
use indexmap::IndexMap;
use sys_regex::{BuildError, Program, RawMatch, SearchAborted};

use super::{BamlClassRegexRegex, BamlNamespaceRegex, PackageBamlImpl, copy, view};
use crate::{
    BexVm,
    errors::{VmInternalError, VmPanic, VmRustFnError},
};

const ERROR_KIND: baml_base::LangItem = crate::lang_items::BAML_REGEX_ERROR_KIND;

#[expect(
    clippy::cast_possible_wrap,
    reason = "a codepoint offset is bounded by the haystack's byte length"
)]
const fn offset_int(chars: usize) -> i64 {
    chars as i64
}

fn group_value(vm: &mut BexVm, hay: &BexStr, span: (usize, usize), chars: (usize, usize)) -> Value {
    let text = Value::object(vm.alloc_string(hay.byte_slice(span.0..span.1)));
    copy::regex::Group {
        text,
        start: offset_int(chars.0),
        end: offset_int(chars.1),
    }
    .to_value(vm)
}

fn match_values(
    vm: &mut BexVm,
    hay: &BexStr,
    matches: &[RawMatch],
    names: &[Option<String>],
) -> Vec<Value> {
    let spans: Vec<usize> = matches
        .iter()
        .flat_map(|raw| &raw.groups)
        .flatten()
        .flat_map(|&(start, end)| [start, end])
        .collect();
    let chars = sys_regex::char_offsets(hay.as_str(), &spans);
    let mut remaining = chars.as_slice();
    matches
        .iter()
        .map(|raw| {
            let count = raw.groups.iter().flatten().count() * 2;
            let (offsets, rest) = remaining.split_at(count);
            remaining = rest;
            match_value(vm, hay, raw, names, offsets)
        })
        .collect()
}

fn match_value(
    vm: &mut BexVm,
    hay: &BexStr,
    raw: &RawMatch,
    names: &[Option<String>],
    chars: &[usize],
) -> Value {
    let mut cursor = 0usize;
    let mut groups: Vec<Value> = Vec::with_capacity(raw.groups.len());
    for span in &raw.groups {
        match *span {
            Some(span) => {
                let offsets = (chars[cursor], chars[cursor + 1]);
                cursor += 2;
                groups.push(group_value(vm, hay, span, offsets));
            }
            None => groups.push(Value::NULL),
        }
    }

    let mut named: IndexMap<BexStr, Value> = IndexMap::new();
    for (index, name) in names.iter().enumerate() {
        if let Some(name) = name {
            let group = groups.get(index).copied().unwrap_or(Value::NULL);
            named.insert(BexStr::from(name.as_str()), group);
        }
    }

    let (start_byte, end_byte) = raw.span();
    let text = Value::object(vm.alloc_string(hay.byte_slice(start_byte..end_byte)));
    let (start, end) = if raw.groups.first().is_some_and(Option::is_some) {
        (chars[0], chars[1])
    } else {
        (0, 0)
    };

    let groups_value = Value::object(vm.alloc_array(RealizedTy::unknown(), groups));
    let named_value =
        Value::object(vm.alloc_map(RealizedTy::string(), RealizedTy::unknown(), named));

    copy::regex::Match {
        text,
        start: offset_int(start),
        end: offset_int(end),
        groups: groups_value,
        named: named_value,
    }
    .to_value(vm)
}

fn error_value(vm: &mut BexVm, pattern: &str, err: &BuildError) -> Result<Value, VmRustFnError> {
    let enum_ptr = vm.lang_object(ERROR_KIND);
    let variant = match vm.get_object(enum_ptr) {
        Object::Enum(en) => en
            .variants
            .iter()
            .position(|v| v.name == err.kind.variant_name()),
        _ => None,
    }
    .ok_or_else(|| VmInternalError::MissingNativeFunction {
        name: format!("{ERROR_KIND}.{}", err.kind.variant_name()),
    })?;

    let (span_start, span_end) = match err.span {
        Some((start, end)) => {
            let chars = sys_regex::char_offsets(pattern, &[start, end]);
            (
                vm.int_value(offset_int(chars[0])),
                vm.int_value(offset_int(chars[1])),
            )
        }
        None => (Value::NULL, Value::NULL),
    };

    let kind = Value::object(vm.alloc_variant(enum_ptr, variant));
    let message = Value::object(vm.alloc_string(err.message.clone()));
    let pattern = Value::object(vm.alloc_string(pattern.to_owned()));
    Ok(copy::regex::Error {
        kind,
        message,
        pattern,
        span_start,
        span_end,
    }
    .to_value(vm))
}

fn throw_build_error(vm: &mut BexVm, pattern: &str, err: &BuildError) -> VmRustFnError {
    match error_value(vm, pattern, err) {
        Ok(value) => VmRustFnError::thrown_fresh(value),
        Err(fatal) => fatal,
    }
}

fn regex_value(vm: &mut BexVm, prog: Program) -> Value {
    copy::regex::Regex {
        payload: Arc::new(prog),
    }
    .to_value(vm)
}

fn program_of(vm: &BexVm, regex: Value) -> Result<Arc<Program>, VmRustFnError> {
    let instance = vm.as_rust_instance(&regex)?;
    Ok(Arc::clone(view::regex::Regex { instance }.payload()))
}

fn aborted(prog: &Program, abort: SearchAborted) -> VmRustFnError {
    VmPanic::UserPanic {
        message: format!(
            "baml.regex: {} while matching /{}/ — this pattern was compiled with \
             `backtracking = true`, whose matching time is not bounded",
            abort.reason,
            prog.pattern()
        ),
    }
    .into()
}

impl BamlClassRegexRegex for PackageBamlImpl {
    fn has_match(vm: &mut BexVm, regex: &Value, haystack: &BexStr) -> Result<bool, VmRustFnError> {
        let prog = program_of(vm, *regex)?;
        prog.is_match(haystack.as_str())
            .map_err(|abort| aborted(&prog, abort))
    }

    fn match_once(
        vm: &mut BexVm,
        regex: &Value,
        haystack: &BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        let prog = program_of(vm, *regex)?;
        let found = prog
            .find_first(haystack.as_str())
            .map_err(|abort| aborted(&prog, abort))?;
        Ok(match_values(vm, haystack, found.as_slice(), prog.names()).pop())
    }

    fn match_all(
        vm: &mut BexVm,
        regex: &Value,
        haystack: &BexStr,
    ) -> Result<Vec<Value>, VmRustFnError> {
        let prog = program_of(vm, *regex)?;
        let found = prog
            .find_all(haystack.as_str())
            .map_err(|abort| aborted(&prog, abort))?;
        Ok(match_values(vm, haystack, &found, prog.names()))
    }

    fn match_full(
        vm: &mut BexVm,
        regex: &Value,
        haystack: &BexStr,
    ) -> Result<Option<Value>, VmRustFnError> {
        let prog = program_of(vm, *regex)?;
        let found = prog
            .find_exact(haystack.as_str())
            .map_err(|abort| aborted(&prog, abort))?;
        Ok(match_values(vm, haystack, found.as_slice(), prog.names()).pop())
    }

    fn split(
        vm: &mut BexVm,
        regex: &Value,
        haystack: &BexStr,
    ) -> Result<Vec<BexStr>, VmRustFnError> {
        let prog = program_of(vm, *regex)?;
        let pieces = prog
            .split(haystack.as_str())
            .map_err(|abort| aborted(&prog, abort))?;
        Ok(pieces
            .into_iter()
            .map(|(start, end)| haystack.byte_slice(start..end))
            .collect())
    }

    fn _replace_template(
        vm: &mut BexVm,
        regex: &Value,
        haystack: &BexStr,
        template: &BexStr,
    ) -> Result<BexStr, VmRustFnError> {
        replace_template(vm, *regex, haystack, template, 1)
    }

    fn _replace_all_template(
        vm: &mut BexVm,
        regex: &Value,
        haystack: &BexStr,
        template: &BexStr,
    ) -> Result<BexStr, VmRustFnError> {
        replace_template(vm, *regex, haystack, template, 0)
    }
}

fn replace_template(
    vm: &mut BexVm,
    regex: Value,
    haystack: &BexStr,
    template: &BexStr,
    limit: usize,
) -> Result<BexStr, VmRustFnError> {
    let prog = program_of(vm, regex)?;
    let replaced = prog
        .replacen(haystack.as_str(), limit, template.as_str())
        .map_err(|abort| aborted(&prog, abort))?;
    Ok(match replaced {
        std::borrow::Cow::Borrowed(_) => haystack.clone(),
        std::borrow::Cow::Owned(s) => BexStr::from(s),
    })
}

impl BamlNamespaceRegex for PackageBamlImpl {
    #[expect(clippy::cast_possible_wrap)]
    fn _index_of_from(haystack: &BexStr, search: &BexStr, start: i64) -> Option<i64> {
        let start = usize::try_from(start).ok()?;
        haystack
            .char_find_from(search.as_str(), start)
            .map(|i| i as i64)
    }

    fn _compile(
        vm: &mut BexVm,
        pattern: &BexStr,
        backtracking: bool,
    ) -> Result<Value, VmRustFnError> {
        match Program::compile(pattern.as_str(), backtracking) {
            Ok(prog) => Ok(regex_value(vm, prog)),
            Err(err) => Err(throw_build_error(vm, pattern.as_str(), &err)),
        }
    }

    fn escape(literal: &BexStr) -> BexStr {
        BexStr::from(sys_regex::escape(literal.as_str()))
    }
}
