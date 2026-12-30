//! Shared call-argument matching and argument-form validation.
//!
//! Both normal function/method calls ([`crate::infer`]) and typed declaration
//! tag calls ([`crate::tags`]) bind written [`CallArg`]s to callee parameters
//! through this single matcher so every call site in BAML enforces the exact
//! same positional, named, defaulted (by-name-only), duplicate, and arity rules.

use baml_base::Name;
use baml_compiler2_ast::{CallArg, ExprId};
use baml_type::FunctionParamMode;

use crate::diagnostics::TirTypeError;

/// Minimal callee parameter description needed to match written call arguments.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CallParamSpec<'a> {
    pub(crate) name: Option<&'a Name>,
    pub(crate) mode: FunctionParamMode,
}

/// One arity or argument-form issue detected while matching call arguments.
#[derive(Debug)]
pub(crate) enum CallArgIssue {
    /// Too many arguments, or too few positional arguments (or an unnamed
    /// required parameter left unfilled).
    ArgCountMismatch { expected: usize, got: usize },
    /// A named call left a required parameter unfilled.
    MissingNamedArg { name: Name },
    /// The same parameter was supplied more than once (repeated label, or both
    /// positionally and by name).
    DuplicateNamedArg { expr: ExprId, name: Name },
    /// A positional argument appeared after a named argument.
    PositionalAfterNamed { expr: ExprId },
    /// A defaulted (by-name-only) parameter was supplied positionally.
    PositionalDefaultedArg { expr: ExprId, name: Name },
    /// A named argument did not match any parameter name on the callee.
    UnknownNamedArg { expr: ExprId, name: Name },
}

impl CallArgIssue {
    /// The error to report, and the argument it is about when it is about one.
    pub(crate) fn into_error(self) -> (Option<ExprId>, TirTypeError) {
        match self {
            Self::ArgCountMismatch { expected, got } => {
                (None, TirTypeError::ArgumentCountMismatch { expected, got })
            }
            Self::MissingNamedArg { name } => {
                (None, TirTypeError::MissingRequiredArgument { name })
            }
            Self::DuplicateNamedArg { expr, name } => {
                (Some(expr), TirTypeError::DuplicateNamedArgument { name })
            }
            Self::PositionalAfterNamed { expr } => {
                (Some(expr), TirTypeError::PositionalArgumentAfterNamed)
            }
            Self::PositionalDefaultedArg { expr, name } => (
                Some(expr),
                TirTypeError::DefaultedParamPassedPositionally { name },
            ),
            Self::UnknownNamedArg { expr, name } => {
                (Some(expr), TirTypeError::UnknownNamedArgument { name })
            }
        }
    }
}

/// Result of matching a slice of written [`CallArg`]s against callee parameters.
#[derive(Debug)]
pub(crate) struct MatchedCallArgs {
    /// For each written argument, the index of the parameter whose type it is
    /// checked against; `None` for an extra argument.
    pub(crate) checked_against: Vec<Option<usize>>,
    /// Parameter-ordered slots: `Some(expr)` for the first argument filling
    /// that parameter, `None` when omitted.
    pub(crate) slots: Vec<Option<ExprId>>,
    /// Issues with how many arguments were written, or which are missing.
    /// They report before `form_issues`.
    pub(crate) arity_issues: Vec<CallArgIssue>,
    /// Issues with how individual arguments were written.
    pub(crate) form_issues: Vec<CallArgIssue>,
}

/// Match written call arguments against `params` using BAML's unified call
/// semantics.
pub(crate) fn match_call_args(args: &[CallArg], params: &[CallParamSpec<'_>]) -> MatchedCallArgs {
    let mut checked_against = Vec::with_capacity(args.len());
    let mut slots = vec![None; params.len()];
    let mut form_issues = Vec::new();
    // Unknown labels report after every other form issue.
    let mut unknown_labels = Vec::new();
    let mut seen_named = false;
    for (index, arg) in args.iter().enumerate() {
        let expr = arg.expr;
        let positional = (index < params.len()).then_some(index);
        let fills = match &arg.label {
            Some(label) => {
                seen_named = true;
                let named = params.iter().position(|param| param.name == Some(label));
                let duplicate = match named {
                    // Filled by an earlier positional argument or by the same
                    // label.
                    Some(param_index) => slots[param_index].is_some(),
                    None => args[..index]
                        .iter()
                        .any(|earlier| earlier.label == arg.label),
                };
                if duplicate {
                    let name = label.clone();
                    form_issues.push(CallArgIssue::DuplicateNamedArg { expr, name });
                }
                if named.is_none() {
                    let name = label.clone();
                    unknown_labels.push(CallArgIssue::UnknownNamedArg { expr, name });
                }
                named
            }
            None => {
                if seen_named {
                    form_issues.push(CallArgIssue::PositionalAfterNamed { expr });
                } else if let Some(param) = params.get(index)
                    && param.mode == FunctionParamMode::Optional
                    && let Some(name) = param.name.cloned()
                {
                    form_issues.push(CallArgIssue::PositionalDefaultedArg { expr, name });
                }
                positional
            }
        };
        // An unknown label's value is typed against the parameter at its
        // position but never fills it: `search(q = "cats")` still owes
        // `query`, so both the unknown label and the missing parameter report.
        checked_against.push(fills.or(positional));
        if let Some(param_index) = fills {
            slots[param_index].get_or_insert(expr);
        }
    }
    form_issues.append(&mut unknown_labels);

    let is_required = |param: &CallParamSpec<'_>| param.mode == FunctionParamMode::Required;
    let mut arity_issues = Vec::new();
    if args.len() > params.len() {
        arity_issues.push(CallArgIssue::ArgCountMismatch {
            expected: params.len(),
            got: args.len(),
        });
    } else {
        for (param, slot) in params.iter().zip(&slots) {
            if slot.is_some() || !is_required(param) {
                continue;
            }
            // A named call reports each missing parameter BY NAME (the count
            // would misread as positional); otherwise one count covers all.
            if seen_named && let Some(name) = param.name.cloned() {
                arity_issues.push(CallArgIssue::MissingNamedArg { name });
            } else {
                arity_issues.push(CallArgIssue::ArgCountMismatch {
                    expected: params.iter().filter(|param| is_required(param)).count(),
                    got: args.len(),
                });
                break;
            }
        }
    }

    MatchedCallArgs {
        checked_against,
        slots,
        arity_issues,
        form_issues,
    }
}
