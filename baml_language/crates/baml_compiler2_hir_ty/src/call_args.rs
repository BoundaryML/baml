//! Shared call-argument matching and argument-form validation.
//!
//! Both normal function/method calls ([`crate::infer`]) and typed declaration
//! tag calls ([`crate::tags`]) bind written [`CallArg`]s to callee parameters
//! through this single matcher so every call site in BAML enforces the exact
//! same positional, named, defaulted (by-name-only), duplicate, and arity rules.

use baml_base::Name;
use baml_compiler2_ast::{CallArg, ExprId};
use baml_type::FunctionParamMode;

/// Minimal callee parameter description needed to match written call arguments.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallParamSpec<'a> {
    pub(crate) name: Option<&'a Name>,
    pub(crate) mode: FunctionParamMode,
}

/// One arity or argument-form issue detected while matching call arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CallArgIssue {
    /// Too many arguments, or too few positional arguments (or an unnamed
    /// required parameter left unfilled).
    ArgCountMismatch { expected: usize, got: usize },
    /// A named call left a required parameter unfilled.
    MissingNamedArg { name: Name },
    /// The same parameter was supplied more than once (repeated label, or both
    /// positionally and by name).
    DuplicateNamedArg {
        arg_index: usize,
        expr: ExprId,
        name: Name,
    },
    /// A positional argument appeared after a named argument.
    PositionalAfterNamed { arg_index: usize, expr: ExprId },
    /// A defaulted (by-name-only) parameter was supplied positionally.
    PositionalDefaultedArg {
        arg_index: usize,
        expr: ExprId,
        name: Name,
    },
    /// A named argument did not match any parameter name on the callee.
    UnknownNamedArg {
        arg_index: usize,
        expr: ExprId,
        name: Name,
    },
}

/// Result of matching a slice of written [`CallArg`]s against callee parameters.
#[derive(Debug, Clone)]
pub(crate) struct MatchedCallArgs {
    /// For each written argument, the parameter index it matched for type
    /// checking (unknown labels fall back to their positional slot for type
    /// checking only).
    pub(crate) matched: Vec<Option<usize>>,
    /// Parameter-ordered slots: `Some(expr)` for the first valid argument
    /// filling that parameter, `None` when omitted.
    pub(crate) slots: Vec<Option<ExprId>>,
    /// Arity diagnostics (`ArgCountMismatch`, `MissingNamedArg`).
    pub(crate) arity_issues: Vec<CallArgIssue>,
    /// Argument-form diagnostics (`DuplicateNamedArg`, `PositionalAfterNamed`,
    /// `PositionalDefaultedArg`, `UnknownNamedArg`).
    pub(crate) form_issues: Vec<CallArgIssue>,
}

/// Match written call arguments against `params` using BAML's unified call
/// semantics.
pub(crate) fn match_call_args(args: &[CallArg], params: &[CallParamSpec<'_>]) -> MatchedCallArgs {
    // Labels select parameters by name; unlabeled arguments fill positionally.
    // An unknown label falls back to its position for type checking only.
    let matched: Vec<Option<usize>> = args
        .iter()
        .enumerate()
        .map(|(index, arg)| match &arg.label {
            Some(label) => params
                .iter()
                .position(|param| param.name == Some(label))
                .or_else(|| params.get(index).map(|_| index)),
            None => params.get(index).map(|_| index),
        })
        .collect();

    // An UNKNOWN label's positional fallback types the value but never FILLS
    // the parameter: `search(q = "cats")` still owes `query`, so both the
    // unknown-label and missing-required diagnostics report.
    let label_fallback: Vec<bool> = args
        .iter()
        .map(|arg| {
            arg.label
                .as_ref()
                .is_some_and(|label| !params.iter().any(|param| param.name == Some(label)))
        })
        .collect();

    // Parameter-ordered bindings: first valid argument fills each slot.
    let mut slots: Vec<Option<ExprId>> = vec![None; params.len()];
    for (index, arg) in args.iter().enumerate() {
        if let Some(param_index) = matched[index]
            && slots[param_index].is_none()
            && !label_fallback[index]
        {
            slots[param_index] = Some(arg.expr);
        }
    }

    let mut arity_issues = Vec::new();
    let provided = args.len();
    let required = params
        .iter()
        .filter(|param| param.mode == FunctionParamMode::Required)
        .count();
    if provided > params.len() {
        arity_issues.push(CallArgIssue::ArgCountMismatch {
            expected: params.len(),
            got: provided,
        });
    } else {
        let saw_named = args.iter().any(|arg| arg.label.is_some());
        let unfilled: Vec<usize> = (0..params.len())
            .filter(|&param_index| {
                params[param_index].mode == FunctionParamMode::Required
                    && slots[param_index].is_none()
            })
            .collect();
        if !unfilled.is_empty() {
            if saw_named {
                // A named call reports each missing parameter BY NAME
                // (the count would misread as positional).
                for param_index in unfilled {
                    if let Some(name) = params[param_index].name {
                        arity_issues.push(CallArgIssue::MissingNamedArg { name: name.clone() });
                    } else {
                        arity_issues.push(CallArgIssue::ArgCountMismatch {
                            expected: required,
                            got: provided,
                        });
                        break;
                    }
                }
            } else {
                arity_issues.push(CallArgIssue::ArgCountMismatch {
                    expected: required,
                    got: provided,
                });
            }
        }
    }

    // Argument-form rules: a positional argument after a named one; a
    // DEFAULTED parameter supplied positionally (by-name only); a repeated
    // name; an unknown label.
    let mut form_issues = Vec::new();
    let mut seen_named = false;
    let mut seen_labels: Vec<&Name> = Vec::new();
    for (index, arg) in args.iter().enumerate() {
        match &arg.label {
            Some(label) => {
                // A named argument can also duplicate a parameter already
                // supplied positionally. Report it once, including when the
                // label itself was repeated.
                let duplicates_binding = !label_fallback[index]
                    && matched[index].is_some_and(|param_index| {
                        slots[param_index].is_some_and(|first| first != arg.expr)
                    });
                if seen_labels.contains(&label) || duplicates_binding {
                    form_issues.push(CallArgIssue::DuplicateNamedArg {
                        arg_index: index,
                        expr: arg.expr,
                        name: label.clone(),
                    });
                }
                seen_labels.push(label);
                seen_named = true;
            }
            None if seen_named => {
                form_issues.push(CallArgIssue::PositionalAfterNamed {
                    arg_index: index,
                    expr: arg.expr,
                });
            }
            None => {
                if let Some(param_index) = matched[index]
                    && params[param_index].mode == FunctionParamMode::Optional
                    && let Some(name) = params[param_index].name
                {
                    form_issues.push(CallArgIssue::PositionalDefaultedArg {
                        arg_index: index,
                        expr: arg.expr,
                        name: name.clone(),
                    });
                }
            }
        }
    }
    for (index, arg) in args.iter().enumerate() {
        if let Some(label) = &arg.label
            && !params.iter().any(|param| param.name == Some(label))
        {
            form_issues.push(CallArgIssue::UnknownNamedArg {
                arg_index: index,
                expr: arg.expr,
                name: label.clone(),
            });
        }
    }

    MatchedCallArgs {
        matched,
        slots,
        arity_issues,
        form_issues,
    }
}
