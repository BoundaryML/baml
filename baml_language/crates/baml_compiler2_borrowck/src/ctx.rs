//! Pure MIR-level query context trait ([`BorrowCheckCtx`]) supplied by the caller.
//!
//! Zero AST body or Salsa database access occurs inside `baml_compiler2_borrowck`.

use baml_base::Name;
use baml_bcu::mir::{
    AllocHeapOp, CallHeapOp, ClosureKind, FallibleHeapOp, InPlaceMutAllocHeapOp, InlineHeapOp,
    Local, ParamOwnership, Place,
};

use crate::pre_mir::PreOperand;

/// Metadata for a projected class/struct/tuple field along a [`Place::Field`] chain.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "orthogonal per-field ownership metadata flags"
)]
pub struct FieldMeta {
    pub name: Name,
    pub is_mut: bool,
    pub is_copy: bool,
    pub may_drop: bool,
    pub is_drop_class: bool,
}

/// Metadata for an indexed container element (`Place::Index`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElemMeta {
    pub is_copy: bool,
    pub may_drop: bool,
}

/// One place listed in a function's `lends { ... }` clause, resolved to its parameter [`Local`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LendsPlaceInfo {
    pub param_local: Local,
    pub fields: Vec<usize>,
    pub is_mut: bool,
}

/// Resolved `lends` clause metadata for a function signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LendsClauseInfo {
    pub ret_mut: bool,
    pub places: Vec<LendsPlaceInfo>,
}

/// Callee signature metadata needed during borrow checking of call terminators.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallSigInfo {
    pub callee_name: String,
    pub param_ownership: Vec<ParamOwnership>,
    pub closure_kind: Option<ClosureKind>,
    pub lends: Option<LendsClauseInfo>,
    pub is_non_escaping_once_param: Vec<bool>,
    pub is_any_function: bool,
    pub ret_is_copy: bool,
}

/// Default check for whether a [`CallHeapOp`] consumes (moves) argument `arg_idx`.
pub(crate) const fn default_call_heap_op_consumes_arg(op: CallHeapOp, arg_idx: usize) -> bool {
    matches!(
        (op, arg_idx),
        (
            CallHeapOp::Fallible(
                FallibleHeapOp::ArrayFilled
                    | FallibleHeapOp::ArrayInsert
                    | FallibleHeapOp::SlotRefStore,
            ),
            1,
        ) | (
            CallHeapOp::Fallible(FallibleHeapOp::MapSet | FallibleHeapOp::MapGetOrInsert),
            2
        )
    )
}

/// Default check for whether an [`InlineHeapOp`] consumes (moves) argument `arg_idx`.
pub(crate) const fn default_inline_heap_op_consumes_arg(op: InlineHeapOp, arg_idx: usize) -> bool {
    matches!(
        (op, arg_idx),
        (
            InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
            1,
        ) | (InlineHeapOp::Alloc(AllocHeapOp::MutexNew), 0)
    )
}

/// Pure MIR-level context queried by [`crate::check_and_close_borrows`].
pub trait BorrowCheckCtx {
    /// The enclosing function's `lends` clause, if any.
    fn fn_lends(&self) -> Option<&LendsClauseInfo>;

    /// Whether this body is handwritten inline MIR (`//baml:trust_me_bro`).
    fn is_inline_mir(&self) -> bool {
        false
    }

    /// Metadata for a [`Place::Field`] projection (including after any [`Place::Index`] steps).
    fn field_meta(&self, place: &Place) -> FieldMeta;

    /// Metadata for a [`Place::Index`] element projection.
    fn elem_meta(&self, place: &Place) -> ElemMeta;

    /// True if `local` is a class implementing `baml.Drop` (forbids destructuring move).
    fn local_is_drop_class(&self, local: Local) -> bool {
        let _ = local;
        false
    }

    /// Exact-type invariance check between `target` local and projected `place`.
    fn place_exact_type_matches_local(&self, target: Local, place: &Place) -> bool {
        let _ = (target, place);
        true
    }

    /// Call signature metadata for a direct/indirect callee operand, if known.
    fn call_sig(&self, callee: &PreOperand) -> Option<CallSigInfo> {
        let _ = callee;
        None
    }

    /// Call signature metadata for an interface virtual call, if known.
    fn virtual_call_sig(&self, method: &str, self_arg: usize) -> Option<CallSigInfo> {
        let _ = (method, self_arg);
        None
    }

    /// Whether `Terminator::HeapCall` consumes (moves) argument `arg_idx`.
    fn heap_op_consumes_arg(&self, op: &CallHeapOp, arg_idx: usize) -> bool {
        default_call_heap_op_consumes_arg(*op, arg_idx)
    }

    /// Whether `Rvalue::Heap` consumes (moves) argument `arg_idx`.
    fn inline_heap_op_consumes_arg(&self, op: &InlineHeapOp, arg_idx: usize) -> bool {
        default_inline_heap_op_consumes_arg(*op, arg_idx)
    }

    /// Whether the function's return type is `Copy`.
    fn fn_ret_is_copy(&self) -> bool;

    /// Whether the function signature carries a `lends` clause.
    fn fn_ret_is_lends(&self) -> bool {
        self.fn_lends().is_some()
    }

    /// Human-readable function name for diagnostics.
    fn fn_name(&self) -> &str;

    /// Borrow-check context for nested closure `lambda_idx`, if available.
    fn child_closure_ctx(&self, lambda_idx: usize) -> Option<&dyn BorrowCheckCtx> {
        let _ = lambda_idx;
        None
    }

    /// Shadow local inside a closure body corresponding to `Capture(cap_idx)`.
    fn capture_local(&self, cap_idx: usize) -> Option<Local> {
        let _ = cap_idx;
        None
    }
}
