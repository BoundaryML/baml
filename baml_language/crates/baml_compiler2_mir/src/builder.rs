use baml_base::Name;
use baml_bcu::mir::{
    AccessMode, BasicBlock, LocalDecl, MirBody, MirPhase, RuntimeMir, Rvalue, Statement,
    StatementKind, Terminator,
};
use baml_compiler2_borrowck::{
    BorrowLocation, LendKind, PreLocalMeta, PreMir, PreOperand, PreStmt, PreTerm,
};

use crate::{
    BcuSpan, BlockId, FunctionOrigin, InlineCallee, Landing, Local, MirFunction, MirFunctionBody,
    MirFunctionKind, Place, RuntimeTy, SwitchKey, TypeTest,
};

pub(crate) struct MirBuilder<P: MirPhase = RuntimeMir> {
    callee: InlineCallee,
    arity: usize,
    blocks: Vec<BasicBlock<P>>,
    locals: Vec<LocalDecl<P>>,
    captures: Vec<Option<RuntimeTy>>,
    current_block: Option<BlockId>,
    span: Option<BcuSpan>,
    pub(crate) current_source_span: P::Loc,
    /// The handler a throw or panic at the current lowering position unwinds
    /// to: the innermost enclosing `catch` handler or `defer` landing pad.
    /// Every block is stamped with it at creation (`BasicBlock::unwind`), and
    /// changing it moves lowering to a fresh block (`transition_unwind`), so
    /// a block is always a maximal run of code under one handler. Every
    /// append checks that the current block was created under the value in
    /// force, so code can never land in a block whose handler differs from
    /// the position it was lowered at.
    current_unwind: Option<BlockId>,
    current_handling: Option<BlockId>,
    shield_depth: u32,
}

#[must_use = "lowering returns by handing this back to `end_out_of_line`"]
pub(crate) struct OutOfLine {
    block: BlockId,
    unwind: Option<BlockId>,
    handling: Option<BlockId>,
}

impl<P: MirPhase> MirBuilder<P>
where
    P::Loc: Copy + Default,
{
    pub(crate) fn new(callee: InlineCallee, arity: usize) -> Self {
        Self {
            callee,
            arity,
            blocks: Vec::new(),
            locals: Vec::new(),
            captures: Vec::new(),
            current_block: None,
            span: None,
            current_source_span: P::Loc::default(),
            current_unwind: None,
            current_handling: None,
            shield_depth: 0,
        }
    }

    pub(crate) fn callee(&self) -> &InlineCallee {
        &self.callee
    }

    pub(crate) fn arity(&self) -> usize {
        self.arity
    }

    pub(crate) fn set_span(&mut self, span: BcuSpan) {
        self.span = Some(span);
    }

    pub(crate) fn record_checked_unknown(&mut self, local: Local) {
        let decl = &mut self.locals[local.0];
        decl.checked_unknown = matches!(decl.ty, RuntimeTy::Unknown);
    }

    pub(crate) fn local_ty(&self, local: Local) -> RuntimeTy {
        self.locals[local.0].ty.clone()
    }

    pub(crate) fn local_decl(&self, local: Local) -> &LocalDecl<P> {
        &self.locals[local.0]
    }

    pub(crate) fn local_decl_mut(&mut self, local: Local) -> &mut LocalDecl<P> {
        &mut self.locals[local.0]
    }

    pub(crate) fn locals(&self) -> &[LocalDecl<P>] {
        &self.locals
    }

    pub(crate) fn current_block_stmts(&self) -> &[Statement<P>] {
        self.current_block
            .map_or(&[], |b| &self.blocks[b.0].statements)
    }

    pub(crate) fn declare_capture(&mut self, index: usize, ty: Option<RuntimeTy>) {
        if self.captures.len() <= index {
            self.captures.resize(index + 1, None);
        }
        self.captures[index] = ty;
    }

    pub(crate) fn declared(&self) -> crate::Declared<'_, P> {
        crate::Declared {
            locals: &self.locals,
            captures: &self.captures,
        }
    }

    pub(crate) fn create_block(&mut self) -> BlockId {
        let id = BlockId(self.blocks.len());
        let mut block = BasicBlock::new(id);
        block.unwind = self.current_unwind;
        block.handling = self.current_handling;
        block.shielded = self.shield_depth > 0;
        self.blocks.push(block);
        id
    }

    pub(crate) fn set_current_block(&mut self, block: BlockId) {
        self.current_block = Some(block);
    }

    pub(crate) fn current_block(&self) -> BlockId {
        self.current_block.expect("no current block set")
    }

    pub(crate) fn is_current_terminated(&self) -> bool {
        self.current_block
            .map(|id| self.blocks[id.0].is_terminated())
            .unwrap_or(true)
    }

    pub(crate) fn unwind(&self) -> Option<BlockId> {
        self.current_unwind
    }

    pub(crate) fn create_handler_block(&mut self, landing: Landing) -> BlockId {
        let id = self.create_block();
        let block = &mut self.blocks[id.0];
        block.landing = Some(landing);
        block.handling = Some(id);
        id
    }

    pub(crate) fn transition_unwind(&mut self, unwind: Option<BlockId>) {
        if self.current_unwind == unwind {
            return;
        }
        if let Some(handler) = unwind {
            assert!(
                self.blocks[handler.0].landing.is_some(),
                "{handler:?} is not a handler block: nothing can unwind to it"
            );
        }
        if self.is_current_terminated() {
            self.current_unwind = unwind;
            return;
        }
        let current = self.current_block();
        if self.blocks[current.0].statements.is_empty() {
            self.blocks[current.0].unwind = unwind;
            self.current_unwind = unwind;
            return;
        }
        let fresh = BlockId(self.blocks.len());
        self.set_terminator(Terminator::Goto { target: fresh });
        self.current_unwind = unwind;
        let created = self.create_block();
        debug_assert_eq!(created, fresh);
        self.current_block = Some(fresh);
    }

    pub(crate) fn begin_out_of_line(
        &mut self,
        block: BlockId,
        unwind: Option<BlockId>,
        handling: Option<BlockId>,
    ) -> OutOfLine {
        let out_of_line = OutOfLine {
            block: self.current_block(),
            unwind: self.current_unwind,
            handling: self.current_handling,
        };
        self.current_block = Some(block);
        self.current_unwind = unwind;
        self.current_handling = handling;
        out_of_line
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "the token is consumed so lowering cannot return to the same place twice"
    )]
    pub(crate) fn end_out_of_line(&mut self, out_of_line: OutOfLine) {
        self.current_block = Some(out_of_line.block);
        self.current_unwind = out_of_line.unwind;
        self.current_handling = out_of_line.handling;
    }

    fn current_block_mut(&mut self) -> &mut BasicBlock<P> {
        self.check_current_protection();
        let id = self.current_block.expect("no current block set");
        &mut self.blocks[id.0]
    }

    fn check_current_protection(&self) {
        let id = self.current_block.expect("no current block set");
        let block = &self.blocks[id.0];
        assert!(
            block.unwind == self.current_unwind
                && block.handling == self.current_handling
                && block.shielded == (self.shield_depth > 0),
            "{id:?} was created unwinding to {:?} (handling {:?}, shielded {}) but code is being \
             lowered into it unwinding to {:?} (handling {:?}, shielded {})",
            block.unwind,
            block.handling,
            block.shielded,
            self.current_unwind,
            self.current_handling,
            self.shield_depth > 0,
        );
    }

    pub(crate) fn push_statement_loc(&mut self, kind: StatementKind<P>, loc: P::Loc) {
        let block = self.current_block_mut();
        assert!(
            block.terminator.is_none(),
            "cannot add statement to terminated block"
        );
        block.statements.push(Statement { kind, span: loc });
    }

    pub(crate) fn assign(&mut self, destination: Place, value: Rvalue<P>) {
        let loc = self.current_source_span;
        self.push_statement_loc(StatementKind::Assign { destination, value }, loc);
    }

    pub(crate) fn virtual_field_store(
        &mut self,
        iface: crate::TyTemplateInterface,
        receiver: P::Operand,
        field_index: u32,
        field: baml_base::Name,
        value: P::Operand,
    ) {
        let loc = self.current_source_span;
        self.push_statement_loc(
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            },
            loc,
        );
    }

    /// Give a captured local a new cell holding its current value, so the
    /// closures that captured the old cell stop sharing it with what follows.
    pub(crate) fn recell_with_current_value(&mut self, local: Local) {
        debug_assert!(
            self.locals[local.0].is_captured,
            "recell of {local}, which no closure captures"
        );
        let loc = self.current_source_span;
        self.push_statement_loc(
            StatementKind::FreshCell {
                local,
                carry_value: true,
            },
            loc,
        );
    }

    pub(crate) fn set_terminator(&mut self, terminator: Terminator<P>) {
        let terminator_span = self.current_source_span;
        let block = self.current_block_mut();
        assert!(block.terminator.is_none(), "block already has a terminator");
        block.terminator = Some(terminator);
        block.terminator_span = terminator_span;
    }

    pub(crate) fn goto(&mut self, target: BlockId) {
        self.set_terminator(Terminator::Goto { target });
    }

    pub(crate) fn branch(
        &mut self,
        condition: P::Operand,
        then_block: BlockId,
        else_block: BlockId,
    ) {
        self.set_terminator(Terminator::Branch {
            condition,
            then_block,
            else_block,
        });
    }

    pub(crate) fn narrow_bind(
        &mut self,
        source: P::Operand,
        test: TypeTest,
        destination: Local,
        then_block: BlockId,
        else_block: BlockId,
    ) {
        self.set_terminator(Terminator::NarrowBind {
            source,
            test,
            destination,
            then_block,
            else_block,
        });
    }

    /// Emit a multi-way switch.
    pub(crate) fn switch(
        &mut self,
        discriminant: P::Operand,
        arms: Vec<(SwitchKey, BlockId)>,
        otherwise: BlockId,
        exhaustive: bool,
        arm_names: Vec<(SwitchKey, String)>,
    ) {
        self.set_terminator(Terminator::Switch {
            discriminant,
            arms,
            otherwise,
            exhaustive,
            arm_names,
        });
    }

    pub(crate) fn return_(&mut self) {
        self.set_terminator(Terminator::Return);
    }

    pub(crate) fn call(
        &mut self,
        callee: P::Operand,
        args: Vec<P::Operand>,
        destination: Place,
        target: BlockId,
    ) {
        self.call_with_type_args(callee, args, 0, false, destination, target);
    }

    pub(crate) fn call_with_type_args(
        &mut self,
        callee: P::Operand,
        args: Vec<P::Operand>,
        ntypeargs: usize,
        has_trace: bool,
        destination: Place,
        target: BlockId,
    ) {
        debug_assert!(
            matches!(destination, Place::Local(_)),
            "Call destination must be a local place"
        );
        self.set_terminator(Terminator::Call {
            has_trace,
            callee,
            args,
            ntypeargs,
            destination,
            target,
            unwind: self.current_unwind,
        });
    }

    pub(crate) fn call_value(
        &mut self,
        callee: P::Operand,
        args: Vec<P::Operand>,
        layout: baml_type::CallLayout,
        has_trace: bool,
        destination: Place,
        target: BlockId,
    ) {
        debug_assert!(
            matches!(destination, Place::Local(_)),
            "Call destination must be a local place"
        );
        self.set_terminator(Terminator::CallValue {
            has_trace,
            layout,
            callee,
            args,
            destination,
            target,
            unwind: self.current_unwind,
        });
    }

    #[expect(clippy::too_many_arguments)]
    pub(crate) fn virtual_call(
        &mut self,
        iface: crate::TyTemplateInterface,
        method: String,
        args: Vec<P::Operand>,
        ntypeargs: usize,
        self_arg: usize,
        (layout, has_trace): (baml_type::CallLayout, bool),
        destination: Place,
        target: BlockId,
    ) {
        debug_assert!(
            matches!(destination, Place::Local(_)),
            "VirtualCall destination must be a local place"
        );
        debug_assert!(
            args.len()
                .checked_sub(ntypeargs)
                .is_some_and(|values| self_arg < values),
            "VirtualCall dispatches on value argument {self_arg} of {} ({ntypeargs} type args)",
            args.len()
        );
        self.set_terminator(Terminator::VirtualCall {
            has_trace,
            layout,
            iface,
            method,
            args,
            ntypeargs,
            self_arg,
            destination,
            target,
            unwind: self.current_unwind,
        });
    }

    pub(crate) fn unreachable(&mut self) {
        self.set_terminator(Terminator::Unreachable);
    }

    pub(crate) fn throw(&mut self, value: P::Operand) {
        self.set_terminator(Terminator::Throw { value });
    }

    pub(crate) fn await_(&mut self, future: Place, destination: Place, target: BlockId) {
        debug_assert!(
            matches!(future, Place::Local(_)),
            "Await future place must be local"
        );
        debug_assert!(
            matches!(destination, Place::Local(_)),
            "Await destination must be a local place"
        );
        self.set_terminator(Terminator::Await {
            future,
            destination,
            target,
            unwind: self.current_unwind,
        });
    }

    pub(crate) fn spawn(&mut self, plan: P::Operand, future: Place, resume: BlockId) {
        self.spawn_with_global(plan, future, resume, false);
    }

    pub(crate) fn spawn_with_global(
        &mut self,
        plan: P::Operand,
        future: Place,
        resume: BlockId,
        is_global: bool,
    ) {
        debug_assert!(
            matches!(future, Place::Local(_)),
            "Spawn future handle place must be local"
        );
        self.set_terminator(Terminator::Spawn {
            plan,
            future,
            resume,
            is_global,
        });
    }

    pub(crate) fn call_dynamic(
        &mut self,
        callee: P::Operand,
        kind: crate::DynamicCallKind<P>,
        destination: Place,
        target: BlockId,
    ) {
        debug_assert!(
            matches!(destination, Place::Local(_)),
            "CallDynamic destination must be a local place"
        );
        self.set_terminator(Terminator::CallDynamic {
            callee,
            kind,
            destination,
            target,
            unwind: self.current_unwind,
        });
    }

    pub(crate) fn heap_call(
        &mut self,
        op: crate::CallHeapOp,
        type_args: Vec<P::Operand>,
        args: Vec<P::Operand>,
        destination: Place,
        target: BlockId,
    ) {
        debug_assert!(
            matches!(destination, Place::Local(_)),
            "HeapCall destination must be a local place"
        );
        self.set_terminator(Terminator::HeapCall {
            op,
            type_args,
            args,
            destination,
            target,
            unwind: self.current_unwind,
        });
    }

    pub(crate) fn take_locals(&mut self) -> Vec<LocalDecl<P>> {
        std::mem::take(&mut self.locals)
    }

    pub(crate) fn build_body(self) -> MirBody<P> {
        assert!(!self.blocks.is_empty(), "body has no blocks");
        self.assert_regions_closed();
        for (i, block) in self.blocks.iter().enumerate() {
            assert!(block.terminator.is_some(), "block bb{i} is not terminated");
        }
        MirBody {
            blocks: self.blocks,
            entry: BlockId(0),
            locals: self.locals,
            captures: self.captures,
        }
    }

    fn assert_regions_closed(&self) {
        assert!(
            self.current_unwind.is_none()
                && self.current_handling.is_none()
                && self.shield_depth == 0,
            "a handler ({:?}, handling {:?}) or a shield (depth {}) is still in force at build",
            self.current_unwind,
            self.current_handling,
            self.shield_depth,
        );
    }
}

impl MirBuilder<RuntimeMir> {
    pub(crate) fn declare_local(&mut self, name: Option<Name>, ty: RuntimeTy) -> Local {
        let id = Local(self.locals.len());
        self.locals.push(LocalDecl {
            name,
            ty,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta: (),
        });
        id
    }

    pub(crate) fn temp(&mut self, ty: RuntimeTy) -> Local {
        self.declare_local(None, ty)
    }

    pub(crate) fn checked_temp(&mut self, ty: RuntimeTy) -> Local {
        let local = self.temp(ty);
        self.record_checked_unknown(local);
        local
    }

    pub(crate) fn build_from_body(
        mut self,
        layout: baml_type::CallLayout,
        body: MirFunctionBody,
    ) -> MirFunction {
        self.blocks = body.blocks;
        self.locals = body.locals;
        self.captures = body.captures;
        self.build(layout)
    }

    pub(crate) fn build(self, layout: baml_type::CallLayout) -> MirFunction {
        assert!(!self.blocks.is_empty(), "function has no blocks");
        self.assert_regions_closed();

        for (i, block) in self.blocks.iter().enumerate() {
            assert!(block.terminator.is_some(), "block bb{i} is not terminated");
        }

        let synthetic = match self.callee {
            InlineCallee::Func(_) | InlineCallee::Inline { .. } => None,
            InlineCallee::Synthetic { kind, ordinal, .. } => Some((kind, ordinal)),
        };

        MirFunction {
            synthetic,
            ..bare_function(
                self.arity,
                self.span,
                MirFunctionKind::Bytecode(MirFunctionBody {
                    blocks: self.blocks,
                    entry: BlockId(0),
                    locals: self.locals,
                    captures: self.captures,
                }),
                layout,
            )
        }
    }
}

impl MirBuilder<PreMir> {
    pub(crate) fn declare_pre_local(
        &mut self,
        name: Option<Name>,
        ty: RuntimeTy,
        meta: PreLocalMeta,
    ) -> Local {
        let id = Local(self.locals.len());
        self.locals.push(LocalDecl {
            name,
            ty,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta,
        });
        id
    }

    pub(crate) fn declare_pre_maybe_omitted(&mut self, ty: RuntimeTy, meta: PreLocalMeta) -> Local {
        let id = self.declare_pre_local(None, ty, meta);
        self.locals[id.0].maybe_omitted = true;
        id
    }

    pub(crate) fn declare_pre_captured_local(
        &mut self,
        name: Option<Name>,
        ty: RuntimeTy,
        meta: PreLocalMeta,
    ) -> Local {
        let local = Local(self.locals.len());
        self.locals.push(LocalDecl {
            name,
            ty,
            is_captured: true,
            maybe_omitted: false,
            checked_unknown: false,
            meta,
        });
        if local.0 > self.arity {
            let loc = self.current_source_span;
            self.push_statement_loc(
                StatementKind::FreshCell {
                    local,
                    carry_value: false,
                },
                loc,
            );
        }
        local
    }

    pub(crate) fn push_statement(
        &mut self,
        kind: StatementKind<PreMir>,
        loc: Option<BorrowLocation>,
    ) {
        let loc = loc.or(self.current_source_span);
        self.push_statement_loc(kind, loc);
    }

    pub(crate) fn push_pre_stmt(&mut self, pre: PreStmt, loc: Option<BorrowLocation>) {
        self.push_statement(StatementKind::Phase(pre), loc);
    }

    pub(crate) fn lend(&mut self, kind: LendKind, value: PreOperand) {
        self.set_terminator(Terminator::Phase(PreTerm::Lend { kind, value }));
    }

    pub(crate) fn rethrow(&mut self, value: PreOperand, context: Local) {
        self.set_terminator(Terminator::Rethrow {
            value,
            context: PreOperand::Place {
                mode: AccessMode::Borrow,
                place: Place::Local(context),
            },
        });
    }
}

pub(crate) fn bare_function(
    arity: usize,
    span: Option<BcuSpan>,
    kind: MirFunctionKind,
    layout: baml_type::CallLayout,
) -> MirFunction {
    MirFunction {
        arity,
        span,
        kind,
        lambdas: Vec::new(),
        synthetic: None,
        scoped_type_params: Vec::new(),
        layout,
        signature: None,
        origin: FunctionOrigin::default(),
        body_meta: None,
        trace_passthrough: false,
        has_trace_hook: false,
        inline_scopes: Vec::new(),
    }
}
