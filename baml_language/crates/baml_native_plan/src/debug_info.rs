//! Shared compile-time builder for source-location and inline-scope debug tables
//! consumed by `bex2_abi::OSWorker::build_error_context` on both Cranelift and WASM.

use baml_base::without_variable_marks;
use baml_bcu::{
    BcuSpan,
    mir::{InlineCallee, InlineScope, InlineScopeId, SyntheticKind},
};
use baml_mir_linker::LinkedMirProgram;
use bex2_abi::{DebugFrameChain, DebugFrameEntry, NativeDebugInfo, NativeFnDebug, WasmDebugInfo};
use rustc_hash::FxHashMap;

use crate::reach::{CompiledFuncSpec, format_func_display_name, func_display_name_includes_pkg};

/// Formats a dotted package-qualified BAML function display name matching VM
/// `StackFrame::function_name` (e.g. `user.unknown_error.ue_origin`).
pub fn format_dotted_fn_name(
    pkg_name: &str,
    display_name: &str,
    already_qualified: bool,
) -> String {
    if !pkg_name.is_empty() && !already_qualified {
        format!("{pkg_name}.{display_name}")
    } else {
        display_name.to_owned()
    }
}

fn format_inline_callee_name(program: &LinkedMirProgram, callee: &InlineCallee) -> String {
    match callee {
        InlineCallee::Func(fid) => {
            let (pkg_idx, lf) = program.func(*fid);
            let pkg_name = program.package(*pkg_idx).display_name.as_str();
            let disp = format_func_display_name(program, *pkg_idx, &lf.key);
            format_dotted_fn_name(pkg_name, &disp, func_display_name_includes_pkg(&lf.key))
        }
        InlineCallee::Inline { name, .. } => name.clone(),
        InlineCallee::Synthetic {
            parent,
            kind,
            ordinal,
        } => {
            let parent_name = format_inline_callee_name(program, parent);
            match kind {
                SyntheticKind::Lambda => format!("{parent_name}#lambda_{ordinal}"),
                SyntheticKind::Tagged => format!("{parent_name}#tagged_{ordinal}"),
            }
        }
    }
}

/// Converts a [`BcuSpan`] into a 1-based line number using `program.files`'s
/// line-start table (matching `baml_compiler2_emit`'s `span_to_line`).
pub fn span_to_line(program: &LinkedMirProgram, span: BcuSpan) -> u32 {
    let Some(file) = program.files.get(span.file.as_usize()) else {
        return 0;
    };
    let line_starts = file.line_starts.as_slice();
    let start = if line_starts
        .binary_search(&span.start.saturating_add(1))
        .is_ok()
    {
        span.start.saturating_add(1)
    } else {
        span.start
    };
    let line = match line_starts.binary_search(&start) {
        Ok(idx) => idx + 1,
        Err(idx) => idx,
    };
    u32::try_from(line).unwrap_or(u32::MAX)
}

/// Deduplicated builder for [`NativeDebugInfo`] and [`WasmDebugInfo`] tables.
#[derive(Default)]
pub struct DebugTableBuilder {
    strings: Vec<String>,
    string_map: FxHashMap<String, u32>,
    frames: Vec<DebugFrameEntry>,
    chains: Vec<DebugFrameChain>,
    chain_map: FxHashMap<Vec<DebugFrameEntry>, u32>,
}

impl DebugTableBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.chains.is_empty()
    }

    fn intern_string(&mut self, s: &str) -> u32 {
        if let Some(&idx) = self.string_map.get(s) {
            return idx;
        }
        let idx = u32::try_from(self.strings.len()).expect("debug string table fits u32");
        self.strings.push(s.to_owned());
        self.string_map.insert(s.to_owned(), idx);
        idx
    }

    fn intern_chain(&mut self, entries: Vec<DebugFrameEntry>) -> u32 {
        if let Some(&idx) = self.chain_map.get(&entries) {
            return idx;
        }
        let start = u32::try_from(self.frames.len()).expect("debug frame table fits u32");
        let len = u32::try_from(entries.len()).expect("debug frame chain fits u32");
        self.frames.extend(entries.iter().cloned());
        let idx = u32::try_from(self.chains.len()).expect("debug chain table fits u32");
        self.chains.push(DebugFrameChain { start, len });
        self.chain_map.insert(entries, idx);
        idx
    }

    /// Interns the outermost-first frame chain for one site inside `spec`
    /// (expanding `inline` through `inline_scopes`, mirroring VM `inline_stack`).
    pub fn intern_site_chain(
        &mut self,
        program: &LinkedMirProgram,
        spec: &CompiledFuncSpec,
        inline_scopes: &[InlineScope],
        inline: Option<InlineScopeId>,
        span: Option<BcuSpan>,
    ) -> u32 {
        let root_fid = spec.key.root();
        let (pkg_idx, lf) = program.func(root_fid);
        let pkg_name = program.package(*pkg_idx).display_name.as_str();
        let fn_name = format_dotted_fn_name(
            pkg_name,
            &spec.display_name,
            func_display_name_includes_pkg(&lf.key),
        );
        let fn_file = lf.file.map_or("", |fid| program.file(fid).path.as_str());
        let fn_fallback_span = spec.key.resolve(program).span;

        let mut cur_line = match span {
            Some(s) => span_to_line(program, s),
            None => {
                // For `InlineCallee::Inline`, never fall back to `sc.call_span`
                // (which lives in the caller's file, not the inline callee's
                // definition file); use line 0 when no definition span exists.
                let fallback = match inline.and_then(|sid| inline_scopes.get(sid.as_usize())) {
                    Some(sc) => match &sc.callee {
                        InlineCallee::Inline { .. } => None,
                        _ => sc
                            .callee
                            .root_func()
                            .and_then(|fid| program.func(fid).1.body.span)
                            .or(sc.call_span)
                            .or(fn_fallback_span),
                    },
                    None => fn_fallback_span,
                };
                fallback.map_or(0, |s| span_to_line(program, s))
            }
        };

        let mut stack = Vec::new();
        let mut next = inline;
        for _ in 0..inline_scopes.len() {
            let Some(scope) = next.and_then(|sid| inline_scopes.get(sid.as_usize())) else {
                break;
            };
            let callee_file = match &scope.callee {
                InlineCallee::Inline { file, .. } => {
                    file.map_or("", |fid| program.file(fid).path.as_str())
                }
                other => other
                    .root_func()
                    .and_then(|fid| program.func(fid).1.file)
                    .map_or("", |fid| program.file(fid).path.as_str()),
            };
            let callee_name = format_inline_callee_name(program, &scope.callee);
            let file_idx = self.intern_string(callee_file);
            let name_idx = self.intern_string(&without_variable_marks(&callee_name));
            stack.push(DebugFrameEntry {
                file: file_idx,
                line: cur_line,
                function_name: name_idx,
            });
            cur_line = scope.call_span.map_or(0, |s| span_to_line(program, s));
            next = scope.parent;
        }

        let fn_file_idx = self.intern_string(fn_file);
        // A copy of a function with `comptime` code is shown as the function that
        // the user wrote.
        let fn_name_idx = self.intern_string(&without_variable_marks(&fn_name));
        stack.push(DebugFrameEntry {
            file: fn_file_idx,
            line: cur_line,
            function_name: fn_name_idx,
        });
        stack.reverse();
        self.intern_chain(stack)
    }

    pub fn into_native(self, funcs: Vec<NativeFnDebug>) -> NativeDebugInfo {
        NativeDebugInfo {
            strings: self.strings,
            frames: self.frames,
            chains: self.chains,
            funcs,
        }
    }

    pub fn into_wasm(self, site_chains: Vec<u32>) -> WasmDebugInfo {
        WasmDebugInfo {
            strings: self.strings,
            frames: self.frames,
            chains: self.chains,
            site_chains,
        }
    }
}
