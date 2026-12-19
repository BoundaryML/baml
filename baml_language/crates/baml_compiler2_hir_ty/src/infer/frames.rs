use std::num::NonZeroUsize;

use baml_compiler2_hir::body::BodyOwnerId;
use baml_type::interned::Ty;
use rustc_hash::FxHashMap;

use super::{Diverges, FileScopeId, InferenceContext, UnitSite, flow::LoopFrame};
use crate::diagnostics::{LoopControlBarrier, ReturnContext};

pub(super) struct ControlFrame {
    pub kind: FrameKind,
    pub diverges: Diverges,
    pub loops: Vec<LoopFrame>,
}

impl ControlFrame {
    pub(super) fn owner(return_ty: Option<Ty>, scope: Option<FileScopeId>) -> ControlFrame {
        ControlFrame::open(FrameKind::Callable {
            returns: ReturnFrame {
                expected: return_ty,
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
    Callable {
        returns: ReturnFrame,
        scope: Option<FileScopeId>,
    },
    Defer,
    Template {
        params: FxHashMap<baml_type::Name, Ty>,
    },
}

#[derive(Debug, Clone, Default)]
pub(super) struct ReturnFrame {
    pub expected: Option<Ty>,
    pub candidates: Vec<Returned>,
    pub scoped_bindings_floor: usize,
}

pub(super) enum LoopControlEscape {
    Defer,
    OutsideLoop(LoopControlBarrier),
}

pub(super) enum ReturnEscape {
    Defer,
    Outside(ReturnContext),
}

#[derive(Debug, Clone)]
pub(super) struct Returned {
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

    pub(super) fn current_scope(&self) -> Option<FileScopeId> {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| match &frame.kind {
                FrameKind::Callable {
                    scope: Some(scope), ..
                } => Some(*scope),
                FrameKind::Callable { scope: None, .. }
                | FrameKind::Defer
                | FrameKind::Template { .. } => None,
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

    pub(super) fn return_escape(&self) -> Option<ReturnEscape> {
        let (_, nested) = self.frames.split_first();
        match nested.last().map(|frame| &frame.kind) {
            Some(FrameKind::Callable { .. }) => None,
            Some(FrameKind::Defer) => Some(ReturnEscape::Defer),
            Some(FrameKind::Template { .. }) => {
                Some(ReturnEscape::Outside(ReturnContext::TemplateInterpolation))
            }
            None => match self.owner {
                BodyOwnerId::Function(_) => None,
                BodyOwnerId::ParameterDefaults(_) => {
                    Some(ReturnEscape::Outside(ReturnContext::ParameterDefault))
                }
                BodyOwnerId::Let(_) => self
                    .global_initializer()
                    .map(|name| ReturnEscape::Outside(ReturnContext::GlobalInitializer { name })),
            },
        }
    }

    pub(super) fn loop_control_escape(&self) -> Option<LoopControlEscape> {
        let frame = self.control_frame();
        if !frame.loops.is_empty() {
            return None;
        }
        if self.frames.iter().all(|frame| frame.loops.is_empty()) {
            return Some(LoopControlEscape::OutsideLoop(LoopControlBarrier::NoLoop));
        }
        Some(match &frame.kind {
            FrameKind::Defer => LoopControlEscape::Defer,
            FrameKind::Template { .. } => {
                LoopControlEscape::OutsideLoop(LoopControlBarrier::Template)
            }
            FrameKind::Callable { .. } => {
                LoopControlEscape::OutsideLoop(LoopControlBarrier::Lambda)
            }
        })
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
