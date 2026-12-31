use std::num::NonZeroUsize;

use baml_compiler2_hir::body::BodyOwnerId;
use baml_type::interned::Ty;
use rustc_hash::FxHashMap;

use super::{Diverges, ExprId, FileScopeId, InferenceContext, UnitSite, flow::LoopFrame};
use crate::diagnostics::{LoopControlBarrier, ReturnContext, TirTypeError};

pub(super) struct ControlFrame {
    pub kind: FrameKind,
    pub diverges: Diverges,
    pub loops: Vec<LoopFrame>,
}

impl ControlFrame {
    pub(super) fn owner(
        return_ty: Option<Ty>,
        lends_mut: bool,
        scope: Option<FileScopeId>,
    ) -> ControlFrame {
        ControlFrame::open(FrameKind::Callable {
            returns: ReturnFrame {
                expected: return_ty,
                lends_mut,
                candidates: Vec::new(),
                scoped_bindings_floor: 0,
            },
            scope,
        })
    }

    fn open(kind: FrameKind) -> ControlFrame {
        ControlFrame {
            kind,
            diverges: Diverges::Maybe,
            loops: Vec::new(),
        }
    }
}

pub(super) enum FrameKind {
    /// The body owner (the bottom frame) or a lambda body: what a `return`
    /// leaves. `scope` is the metadata scope the frame's expressions key
    /// under: the owner's for the bottom frame, and for a lambda the one the
    /// semantic index registered for it, since it keys a lambda body's
    /// expressions under the lambda's own scope even though they share the
    /// owner's arena (`builder.rs::walk_lambda_expr`). A frame without one
    /// keys under the enclosing frame's.
    Callable {
        returns: ReturnFrame,
        scope: Option<FileScopeId>,
    },
    Defer,
    /// A tagged template's flatten block, with the tag's body-lambda
    /// parameters (`prompt`'s `role`/`ctx`), which are name-visible inside
    /// it and shadow package items like locals. The semantic index cannot
    /// register them as bindings (the tag is a cross-file item; resolving it
    /// during the index walk would cycle), so path resolution consults the
    /// frame instead. The block is a deferred closure, so its divergence and
    /// loops are its own (a `break` inside it binds to a loop inside it
    /// only, and a `return` is rejected: it would leave the closure when
    /// the template is rendered, not the enclosing function), but it keys
    /// its expressions under the enclosing scope.
    Template {
        params: FxHashMap<baml_type::Name, Ty>,
    },
}

#[derive(Debug, Clone, Default)]
pub(super) struct ReturnFrame {
    pub expected: Option<Ty>,
    /// Whether the result is `lends mut`.
    pub lends_mut: bool,
    pub candidates: Vec<Returned>,
    /// Depth of the scoped-binding stack when the frame opened. A binding at
    /// or past it belongs to this frame and closes before the frame's value
    /// is published, so a `return` typed by one is an escape.
    pub scoped_bindings_floor: usize,
}

#[derive(Debug, Clone)]
pub(super) struct Returned {
    /// The expression that gives the value; a bare `return;` has none.
    pub value: Option<ExprId>,
    pub ty: Ty,
    pub units: Vec<UnitSite>,
}

impl InferenceContext<'_> {
    pub(super) fn control_frame(&self) -> &ControlFrame {
        self.frames.last()
    }

    pub(super) fn control_frame_mut(&mut self) -> &mut ControlFrame {
        self.frames.last_mut()
    }

    pub(super) fn enter_frame(&mut self, kind: FrameKind) {
        self.frames.push(ControlFrame::open(kind));
    }

    pub(super) fn leave_frame(&mut self) {
        let outer = NonZeroUsize::new(self.frames.len() - 1).unwrap_or_else(|| {
            unreachable!("`leave_frame` pairs with `enter_frame`; the owner frame is never left")
        });
        self.frames.truncate(outer);
    }

    pub(super) fn diverges(&self) -> Diverges {
        self.control_frame().diverges
    }

    pub(super) fn set_diverges(&mut self, diverges: Diverges) {
        self.control_frame_mut().diverges = diverges;
    }

    /// The metadata scope expression lookups key under right now: the
    /// innermost callable frame's that has one, down to the owner's.
    pub(super) fn current_scope(&self) -> Option<FileScopeId> {
        self.frames.iter().rev().find_map(|frame| match frame.kind {
            FrameKind::Callable { scope, .. } => scope,
            FrameKind::Defer | FrameKind::Template { .. } => None,
        })
    }

    pub(super) fn return_frame(&self) -> &ReturnFrame {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| match &frame.kind {
                FrameKind::Callable { returns, .. } => Some(returns),
                FrameKind::Defer | FrameKind::Template { .. } => None,
            })
            .unwrap_or_else(|| unreachable!("the owner frame is a callable"))
    }

    pub(super) fn return_frame_mut(&mut self) -> &mut ReturnFrame {
        self.frames
            .iter_mut()
            .rev()
            .find_map(|frame| match &mut frame.kind {
                FrameKind::Callable { returns, .. } => Some(returns),
                FrameKind::Defer | FrameKind::Template { .. } => None,
            })
            .unwrap_or_else(|| unreachable!("the owner frame is a callable"))
    }

    /// Why a `return` here is rejected, if it is: it would leave a
    /// construct that is not a function body.
    ///
    /// The innermost frame decides: a `defer` body or template interpolation
    /// is left before any callable around it, a lambda's `return` is its
    /// own, and with no frame nested in the owner's the owner itself may be
    /// an expression (a global's initializer, a parameter default), whose
    /// value is its last expression.
    pub(super) fn return_escape(&self) -> Option<TirTypeError> {
        let (_, nested) = self.frames.split_first();
        let context = match nested.last().map(|frame| &frame.kind) {
            Some(FrameKind::Callable { .. }) => return None,
            Some(FrameKind::Defer) => {
                return Some(TirTypeError::DeferControlFlowEscape { keyword: "return" });
            }
            Some(FrameKind::Template { .. }) => ReturnContext::TemplateInterpolation,
            None => match self.owner {
                BodyOwnerId::Function(_) => return None,
                BodyOwnerId::ParameterDefaults(_) => ReturnContext::ParameterDefault,
                BodyOwnerId::ClassTags(_)
                | BodyOwnerId::EnumTags(_)
                | BodyOwnerId::FunctionTags(_) => ReturnContext::TagArgument,
                BodyOwnerId::Global(_) => ReturnContext::GlobalInitializer {
                    name: self.global_initializer()?,
                },
            },
        };
        Some(TirTypeError::ReturnOutsideFunctionBody { context })
    }

    /// Why a `break`/`continue` here is rejected, if it is. It binds to
    /// the innermost loop of its own frame, and leaves it from the body only:
    /// one in a header slot is refused. With no loop open
    /// in any frame there is simply none; otherwise the innermost frame's
    /// construct is what stands between the statement and the loop around it.
    pub(super) fn loop_control_escape(&self, keyword: &'static str) -> Option<TirTypeError> {
        let frame = self.control_frame();
        if !frame.loops.is_empty() {
            return self
                .loop_header()
                .map(|slot| TirTypeError::LoopControlInLoopHeader { keyword, slot });
        }
        let barrier = if self.frames.iter().all(|frame| frame.loops.is_empty()) {
            LoopControlBarrier::NoLoop
        } else {
            match &frame.kind {
                FrameKind::Defer => {
                    return Some(TirTypeError::DeferControlFlowEscape { keyword });
                }
                FrameKind::Template { .. } => LoopControlBarrier::Template,
                FrameKind::Callable { .. } => LoopControlBarrier::Lambda,
            }
        };
        Some(TirTypeError::LoopControlOutsideLoop { keyword, barrier })
    }

    pub(super) fn template_param_ty(&self, name: &baml_type::Name) -> Option<Ty> {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| match &frame.kind {
                FrameKind::Template { params } => params.get(name),
                FrameKind::Callable { .. } | FrameKind::Defer => None,
            })
            .cloned()
    }
}
