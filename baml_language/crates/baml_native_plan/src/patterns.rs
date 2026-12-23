//! Shared MIR pattern matchers (`match_plain_spawn`, `plan_layout`,
//! `is_tail_position_call`, `resolve_interface_method_index`).

use std::{convert::Infallible, ops::ControlFlow};

use baml_base::LangPackage;
use baml_bcu::{
    FuncId, FuncKey, LocalTypeDecl, TypeDefId,
    mir::{
        AggregateKind, BlockId, Constant, Local, LocalUse, MirFunctionBody, MirVisitor, Operand,
        Place, PlaceUse, RuntimeTy, Rvalue, StatementKind, Terminator, TyTemplate,
    },
};
use baml_mir_linker::{LinkedMirProgram, PackageKind};

use crate::reach::{CompiledFuncSpec, NamedType, ReachableSet};

/// A plain `spawn { body }` found by [`match_plain_spawn`].
#[derive(Debug, Clone)]
pub struct PlainSpawnMatch {
    /// The body closure operand stored into the `Plan`.
    pub body_operand: Operand,
    /// `Future<T, E>` template from the `Plan` type arguments, when present.
    pub future_ty_template: Option<TyTemplate>,
    /// Statement indices in the matched block that construct the `Plan` and
    /// its empty modifier arrays. The backend skips them.
    pub skip_stmts: Vec<usize>,
}

/// Resolves `baml.spawn.Plan`'s `(TypeDefId, generic_param_count, [body, semaphores, cancel_tokens, root, os_thread, name])`.
pub fn plan_layout(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
) -> Option<(TypeDefId, usize, [usize; 6])> {
    let plan_tid = reach.lang.named(NamedType::Plan)?;
    let (_, td) = program.type_def(plan_tid);
    let LocalTypeDecl::Class(cls) = &td.decl else {
        return None;
    };
    let field = |name: &str| cls.fields.iter().position(|f| f.name.as_str() == name);
    Some((
        plan_tid,
        cls.generic_param_count as usize,
        [
            field("body")?,
            field("semaphores")?,
            field("cancel_tokens")?,
            field("root")?,
            field("os_thread")?,
            field("name")?,
        ],
    ))
}

/// Packs the six 10-bit `baml.spawn.Plan` field slot indices
/// `[body, semaphores, cancel_tokens, root, os_thread, name]` into 60 bits of a `u64`
/// for `baml_rt_spawn_plan_direct`.
pub fn pack_plan_slots(generics: usize, fields: [usize; 6]) -> u64 {
    fields.iter().enumerate().fold(0u64, |acc, (k, &i)| {
        let slot = generics + i;
        debug_assert!(
            slot <= 0x3FF,
            "Plan field slot {slot} exceeds 10-bit packing"
        );
        acc | ((u64::try_from(slot).expect("slot index fits u64") & 0x3FF) << (10 * k))
    })
}

/// Detects a modifier-free `spawn { body }` where `Plan.new` was inlined in
/// `bb_idx` as `AggregateKind::Class(Plan, [body, _, [], [], false])` and
/// immediately consumed by `Terminator::Spawn { plan, .. }` with no other
/// non-drop references to the `Plan` local (or its empty `[]` array locals).
pub fn match_plain_spawn(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    body: &MirFunctionBody,
    bb_idx: usize,
) -> Option<PlainSpawnMatch> {
    if !matches!(
        body.blocks[bb_idx].terminator,
        Some(Terminator::Spawn { .. })
    ) {
        return None;
    }
    let counts = count_all_local_non_drop_mentions(body);
    match_plain_spawn_with_counts(program, reach, body, bb_idx, &counts)
}

/// Like [`match_plain_spawn`], reusing precomputed per-local mention counts
/// from [`count_all_local_non_drop_mentions`] so functions with many spawns
/// stay O(N) instead of O(N^2).
pub fn match_plain_spawn_with_counts(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    body: &MirFunctionBody,
    bb_idx: usize,
    mention_counts: &[usize],
) -> Option<PlainSpawnMatch> {
    let mir_bb = &body.blocks[bb_idx];
    let Some(Terminator::Spawn { plan, .. }) = &mir_bb.terminator else {
        return None;
    };
    let plan_local = match plan {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
        _ => return None,
    };

    let (
        plan_tid,
        _,
        [
            body_idx,
            sem_idx,
            tok_idx,
            root_idx,
            os_thread_idx,
            name_idx,
        ],
    ) = plan_layout(program, reach)?;

    let mut plan_stmt_idx = None;
    for (i, stmt) in mir_bb.statements.iter().enumerate().rev() {
        match &stmt.kind {
            StatementKind::Nop | StatementKind::Drop(_) => {}
            StatementKind::Assign {
                destination: Place::Local(l),
                value:
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class { class, .. },
                        fields,
                    },
            } if *l == plan_local
                && *class == plan_tid
                && fields.len()
                    > body_idx
                        .max(sem_idx)
                        .max(tok_idx)
                        .max(root_idx)
                        .max(os_thread_idx)
                        .max(name_idx) =>
            {
                plan_stmt_idx = Some(i);
                break;
            }
            _ => return None,
        }
    }
    let plan_stmt_idx = plan_stmt_idx?;
    let StatementKind::Assign {
        value:
            Rvalue::Aggregate {
                kind:
                    AggregateKind::Class {
                        type_arg_templates, ..
                    },
                fields,
            },
        ..
    } = &mir_bb.statements[plan_stmt_idx].kind
    else {
        return None;
    };
    let future_ty_template = (type_arg_templates.len() >= 2).then(|| {
        TyTemplate::Future(
            Box::new(type_arg_templates[0].clone()),
            Box::new(type_arg_templates[1].clone()),
        )
    });

    if mention_counts.get(plan_local.0).copied().unwrap_or(0) != 2 {
        return None;
    }

    let single_use_def = |op: &Operand, pred: fn(&Rvalue) -> bool| {
        let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = op else {
            return None;
        };
        if mention_counts.get(l.0).copied().unwrap_or(0) != 2 {
            return None;
        }
        mir_bb.statements[..plan_stmt_idx].iter().rposition(|st| {
            matches!(&st.kind, StatementKind::Assign { destination: Place::Local(dst), value }
                if *dst == *l && pred(value))
        })
    };

    let mut skip_stmts = vec![plan_stmt_idx];
    match &fields[root_idx] {
        Operand::Constant(Constant::Bool(false)) => {}
        op => skip_stmts.push(single_use_def(op, |v| {
            matches!(v, Rvalue::Use(Operand::Constant(Constant::Bool(false))))
        })?),
    }
    match &fields[os_thread_idx] {
        Operand::Constant(Constant::Null) => {}
        op => skip_stmts.push(single_use_def(op, |v| {
            matches!(v, Rvalue::Use(Operand::Constant(Constant::Null)))
        })?),
    }
    // Named spawns (`spawn "foo" { ... }`) must flow through `spawn_plan_direct`
    // so `Plan.name` is forwarded onto the spawned `BexTask`.
    match &fields[name_idx] {
        Operand::Constant(Constant::Null) => {}
        op => skip_stmts.push(single_use_def(op, |v| {
            matches!(v, Rvalue::Use(Operand::Constant(Constant::Null)))
        })?),
    }

    for arr_op in [&fields[sem_idx], &fields[tok_idx]] {
        skip_stmts.push(single_use_def(arr_op, |v| match v {
            Rvalue::Aggregate {
                kind: AggregateKind::Array,
                fields,
            } => fields.is_empty(),
            Rvalue::Array(_, elems) => elems.is_empty(),
            _ => false,
        })?);
    }

    Some(PlainSpawnMatch {
        body_operand: fields[body_idx].clone(),
        future_ty_template,
        skip_stmts,
    })
}

/// Counts non-drop, non-landing mentions of every local in `body` in a single pass.
pub fn count_all_local_non_drop_mentions(body: &MirFunctionBody) -> Vec<usize> {
    struct AllMentions {
        counts: Vec<usize>,
    }
    impl MirVisitor<'_> for AllMentions {
        fn visit_place(&mut self, place: &Place, use_: PlaceUse) -> ControlFlow<Infallible> {
            if use_ == PlaceUse::Drop {
                return ControlFlow::Continue(());
            }
            self.super_place(place, use_)
        }

        fn visit_local(&mut self, local: &Local, use_: LocalUse) -> ControlFlow<Infallible> {
            if use_ != LocalUse::Landing {
                if local.0 >= self.counts.len() {
                    self.counts.resize(local.0 + 1, 0);
                }
                self.counts[local.0] += 1;
            }
            ControlFlow::Continue(())
        }
    }
    let mut v = AllMentions {
        counts: vec![0; body.locals.len()],
    };
    for bb in &body.blocks {
        let ControlFlow::Continue(()) = v.visit_block(bb);
    }
    v.counts
}

/// Counts non-drop, non-landing mentions of `target` in `body`.
pub fn count_local_non_drop_mentions(body: &MirFunctionBody, target: Local) -> usize {
    struct Mentions {
        target: Local,
        count: usize,
    }
    impl MirVisitor<'_> for Mentions {
        fn visit_place(&mut self, place: &Place, use_: PlaceUse) -> ControlFlow<Infallible> {
            if use_ == PlaceUse::Drop {
                return ControlFlow::Continue(());
            }
            self.super_place(place, use_)
        }

        fn visit_local(&mut self, local: &Local, use_: LocalUse) -> ControlFlow<Infallible> {
            self.count += usize::from(*local == self.target && use_ != LocalUse::Landing);
            ControlFlow::Continue(())
        }
    }
    let mut v = Mentions { target, count: 0 };
    for bb in &body.blocks {
        let ControlFlow::Continue(()) = v.visit_block(bb);
    }
    v.count
}

/// Resolves the method index of `method_name` on interface `iface_tid`.
pub fn resolve_interface_method_index(
    program: &LinkedMirProgram,
    iface_tid: TypeDefId,
    method_name: &str,
) -> Option<u32> {
    let (_, td) = program.type_def(iface_tid);
    let LocalTypeDecl::Interface(iface) = &td.decl else {
        return None;
    };
    let pos = iface
        .methods
        .iter()
        .position(|m| m.name.as_str() == method_name)?;
    u32::try_from(pos).ok()
}

/// Frame state of the calling function that rules out a tail call.
#[derive(Debug, Clone, Copy, Default)]
pub struct TailCallFrame {
    pub has_unwind_handler: bool,
    pub tracks_shield_state: bool,
    pub saves_handling_context: bool,
}

/// Backend-independent tail-position check for a direct call.
pub fn is_tail_position_call(
    body: &MirFunctionBody,
    caller: &CompiledFuncSpec,
    callee: &CompiledFuncSpec,
    destination: &Place,
    target: BlockId,
    frame: TailCallFrame,
) -> bool {
    if frame.has_unwind_handler
        || frame.tracks_shield_state
        || frame.saves_handling_context
        || (!caller.is_stdlib && callee.is_stdlib)
        || callee.ret_abi != caller.ret_abi
        || body.locals.is_empty()
        || body.locals[0].is_captured
    {
        return false;
    }
    match destination {
        Place::Local(Local(0)) => block_trivially_returns(body, target),
        Place::Local(tmp) if !body.locals[tmp.0].is_captured => {
            block_copies_to_ret_and_returns(body, target, *tmp)
        }
        _ => false,
    }
}

/// Returns `true` if `bb_id` reaches `Return` through at most 8 `Goto`s over
/// `Nop`/`Drop`-only blocks with no unwind edge.
pub fn block_trivially_returns(body: &MirFunctionBody, mut bb_id: BlockId) -> bool {
    for _ in 0..8 {
        let bb = &body.blocks[bb_id.0];
        if bb.unwind.is_some()
            || !bb
                .statements
                .iter()
                .all(|s| matches!(s.kind, StatementKind::Nop | StatementKind::Drop(_)))
        {
            return false;
        }
        match bb.terminator {
            Some(Terminator::Return) => return true,
            Some(Terminator::Goto { target }) => bb_id = target,
            _ => return false,
        }
    }
    false
}

/// Returns `true` if `bb_id` copies `src` into `_0` (plus `Nop`/`Drop`) and returns.
pub fn block_copies_to_ret_and_returns(body: &MirFunctionBody, bb_id: BlockId, src: Local) -> bool {
    let bb = &body.blocks[bb_id.0];
    if bb.unwind.is_some() {
        return false;
    }
    let mut copied = false;
    for stmt in &bb.statements {
        match &stmt.kind {
            StatementKind::Nop | StatementKind::Drop(_) => {}
            StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))),
            } if !copied && *l == src => {
                copied = true;
            }
            _ => return false,
        }
    }
    if !copied {
        return false;
    }
    match bb.terminator {
        Some(Terminator::Return) => true,
        Some(Terminator::Goto { target }) => block_trivially_returns(body, target),
        _ => false,
    }
}

/// Returns `true` when `ty` is a primitive map key that can never carry custom
/// `Hash`/`Eq` hooks or float `-0.0`/`NaN` edge cases.
#[inline]
pub fn is_prim_map_key_ty(ty: &RuntimeTy) -> bool {
    matches!(ty, RuntimeTy::String | RuntimeTy::Int | RuntimeTy::Bool)
}

/// Returns `true` when both the container's static key type and the lookup key
/// expression are hook-free primitive map key types (`string`, `int`, `bool`).
#[inline]
pub fn is_prim_map_access(map_ty: Option<&RuntimeTy>, key_ty: Option<&RuntimeTy>) -> bool {
    matches!(map_ty, Some(RuntimeTy::Map { key, .. }) if is_prim_map_key_ty(key))
        && key_ty.is_some_and(is_prim_map_key_ty)
}

/// Trivial single-operation `baml.*` stdlib methods that backends can inline
/// directly at direct call sites (skipping wrapper frame setup / stack checks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StdlibInlineMethod {
    ArrayLength,
    ArrayPush,
    ArrayAt,
    MapLength,
    MapHas,
    MapIndex,
    MapSet,
    Uint8ArrayLength,
    StringLength,
}

/// Classifies a direct call target `fid` as a trivial inlineable `baml.*` stdlib method.
pub fn classify_stdlib_inline_method(
    program: &LinkedMirProgram,
    fid: FuncId,
) -> Option<StdlibInlineMethod> {
    let (pkg_idx, lf) = program.func(fid);
    if program.package(*pkg_idx).kind != PackageKind::Language(LangPackage::Baml) {
        return None;
    }
    let FuncKey::Method { class, name } = &lf.key else {
        return None;
    };
    let (_, td) = program.type_def(*class);
    if !td.namespace.is_empty() {
        return None;
    }
    match (td.name.as_str(), name.as_str()) {
        ("Array", "length") => Some(StdlibInlineMethod::ArrayLength),
        ("Array", "push") => Some(StdlibInlineMethod::ArrayPush),
        ("Array", "at") => Some(StdlibInlineMethod::ArrayAt),
        ("Map", "length") => Some(StdlibInlineMethod::MapLength),
        ("Map", "has") => Some(StdlibInlineMethod::MapHas),
        ("Map", "index") => Some(StdlibInlineMethod::MapIndex),
        ("Map", "set") => Some(StdlibInlineMethod::MapSet),
        ("Uint8Array", "length") => Some(StdlibInlineMethod::Uint8ArrayLength),
        ("String", "length") => Some(StdlibInlineMethod::StringLength),
        _ => None,
    }
}
