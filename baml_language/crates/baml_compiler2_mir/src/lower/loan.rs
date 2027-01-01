//! `lend x`: a function that has ended, and still has something to do.
//!
//! What waits for the end of the loan becomes a closure, which the function
//! leaves in its task's slot for one. The caller takes it from there right
//! after the call, and calls it where the loan ends, with what is in the
//! borrowed place by then.

use baml_base::LangPackage;
use baml_compiler2_hir_ty::callable::callable_signature;
use baml_compiler2_ownership::{At, is_checked};

use super::{
    Armed, AstExprId, AstStmtId, BlockId, Cleanup, Constant, Ending, Local, Lowered,
    LoweringContext, Operand, Place, RuntimeTy, Tir2Ty,
    ends::Owner,
    lent::{Origin, PutBack},
};

/// A loan the body got from a call.
#[derive(Clone)]
pub(super) struct Loan {
    pub(super) call: AstExprId,
    /// What was lent, or `null` before the call.
    pub(super) value: Local,
    /// The closure that waits for the end of the loan, or `null`.
    pub(super) end: Local,
    /// What the call got for `mut` parameters: the closure may change it.
    lent: Vec<PutBack>,
    /// Where it was armed.
    entry: BlockId,
}

/// The function that lends.
impl LoweringContext<'_, '_> {
    /// `lend value`
    pub(super) fn lower_lend(&mut self, stmt: AstStmtId, value: AstExprId) -> Lowered<()> {
        if !is_checked(self.db, self.file) {
            self.swap_loan_end(Operand::Constant(Constant::Null));
            return self.lower_return(Some(value));
        }
        let statement = if self.ownership.ends.frames.contains_key(&At::Stmt(stmt)) {
            self.state.block_start
        } else {
            self.state.defer_stack.len()
        };
        self.with_endings(|this| {
            let ty = this.expr_ty(value)?;
            let lent = this.checked_temp(ty);
            let away = this.state.defer_stack.len();
            this.lower_lent_away(value, &Place::local(lent))?;
            if this.builder.is_current_terminated() {
                return Ok(());
            }
            this.assign_place(Place::local(Local(0)), Place::local(lent));
            this.end_unnamed(statement)?;
            this.join_scopes();
            // The caller may use some of it again right away. Nobody sees the
            // rest until the loan ends, and that may change it once more.
            for put_back in this.lent_since(0).iter().rev() {
                this.lower_put_back(put_back)?;
            }
            let end = this.lower_end_of_loan(statement, away, lent)?;
            this.emit_temp_keep_alives_to_depth(0);
            this.emit_keep_alives_to_depth(0);
            this.swap_loan_end(end);
            this.builder.goto(this.state.exit_block);
            this.enter_dead_block();
            Ok(())
        })
    }

    /// Ends what the statement at `depth` made and doesn't lend.
    fn end_unnamed(&mut self, depth: usize) -> Lowered<()> {
        for cleanup in self.state.defer_stack.clone().into_iter().skip(depth).rev() {
            if let Cleanup::Armed(Armed {
                ending: Ending::Owner(owner),
                ..
            }) = cleanup
                && self.is_only_for_statement(&owner)
            {
                self.lower_end(&owner, false)?;
            }
        }
        Ok(())
    }

    /// Whether a statement with a `lend` made what `owner` has and doesn't lend
    /// it.
    fn is_only_for_statement(&self, owner: &Owner) -> bool {
        let (Owner::Made { made, .. } | Owner::Loan(Loan { call: made, .. })) = owner else {
            return false;
        };
        !self.ownership.ends.lent.contains(made)
    }

    /// A task ends before the function does.
    fn join_scopes(&mut self) {
        for cleanup in self.state.defer_stack.clone().into_iter().rev() {
            if let Cleanup::Scope(scope) = cleanup {
                self.join_scope(scope);
            }
        }
    }

    /// The closure that does everything that still waits, given what is in
    /// `lent` by then. `null` when nothing waits. What the statement at the
    /// depth `statement` made has ended already, unless it is lent. So has every
    /// borrow below `away` that can't change any more.
    fn lower_end_of_loan(
        &mut self,
        statement: usize,
        away: usize,
        lent: Local,
    ) -> Lowered<Operand> {
        let armed = self.state.defer_stack.iter().enumerate();
        let waiting: Vec<Ending> = armed
            .filter_map(|(index, cleanup)| match cleanup {
                Cleanup::Armed(Armed { ending, .. }) => match ending {
                    Ending::Owner(Owner::Passing(_) | Owner::Argument { .. }) => None,
                    Ending::Owner(owner)
                        if index >= statement && self.is_only_for_statement(owner) =>
                    {
                        None
                    }
                    Ending::PutBack(put_back) if index < away && !self.stays_lent(put_back) => None,
                    ending => Some(ending.clone()),
                },
                Cleanup::Scope(_) => None,
            })
            .collect();
        if waiting.is_empty() {
            return Ok(Operand::Constant(Constant::Null));
        }
        let ty = self.loan_end_type();
        let closure = self.closure_of(&ty, lent, |this| {
            this.with_endings(|this| {
                for ending in waiting {
                    this.arm(ending);
                }
                Ok(())
            })
        })?;
        let end = self.temp(self.convert_tir_ty_for_runtime(&ty));
        self.builder.assign(Place::local(end), closure);
        Ok(Operand::copy_local(end))
    }
}

/// The caller.
impl LoweringContext<'_, '_> {
    /// Before `call` can run.
    pub(super) fn arm_loan(&mut self, call: AstExprId, value: Local) {
        let ty = self.nullable(self.convert_tir_ty_for_runtime(&self.loan_end_type()));
        let end = self.temp(ty);
        self.assign_constant(Place::local(end), Constant::Null);
        self.arm(Ending::Owner(Owner::Loan(Loan {
            call,
            value,
            end,
            lent: Vec::new(),
            entry: self.builder.current_block(),
        })));
    }

    fn loan_of(&mut self, call: AstExprId) -> Option<&mut Loan> {
        let endings = self.state.defer_stack.iter_mut().rev();
        endings
            .filter_map(|cleanup| match cleanup {
                Cleanup::Armed(Armed {
                    ending: Ending::Owner(Owner::Loan(loan)),
                    ..
                }) => Some(loan),
                _ => None,
            })
            .find(|loan| loan.call == call)
    }

    /// `call` is done, but not what it was lent: the loan has its end now.
    pub(super) fn take_loan(&mut self, call: AstExprId) {
        if self.builder.is_current_terminated() {
            return;
        }
        let Some(Loan { end, entry, .. }) = self.loan_of(call).cloned() else {
            return;
        };
        let taken = self.swap_loan_end(Operand::Constant(Constant::Null));
        self.assign_operand(Place::local(end), taken);
        let lent = self
            .lent_since(self.state.block_start)
            .into_iter()
            .filter(|put_back| self.stays_lent(put_back))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|put_back| self.put_back_later(put_back, entry))
            .collect();
        if let Some(loan) = self.loan_of(call) {
            loan.lent = lent;
        }
    }

    /// Ends `loan`, unless that is done.
    pub(super) fn lower_loan_end(&mut self, loan: &Loan) -> Lowered<()> {
        let ends = self.builder.create_block();
        let done = self.builder.create_block();
        self.emit_null_test(loan.end, done, ends);
        self.builder.set_current_block(ends);
        let ty = self.convert_tir_ty_for_runtime(&self.loan_end_type());
        let end = Place::local(self.copied_out(Place::local(loan.end), ty));
        self.assign_constant(Place::local(loan.end), Constant::Null);
        let value = self.value_at(Place::local(loan.value), RuntimeTy::Unknown);
        self.with_endings(|this| {
            for put_back in &loan.lent {
                this.arm(Ending::PutBack(Box::new(put_back.clone())));
            }
            this.call_end("_end_loan", vec![end, value]);
            Ok(())
        })?;
        self.builder.goto(done);
        self.builder.set_current_block(done);
        Ok(())
    }

    /// `loan`, for when nobody else ends it any more.
    pub(super) fn taken_loan(&mut self, loan: Loan) -> Loan {
        let end = self.copied_out(Place::local(loan.end), self.local_decl_ty(loan.end));
        Loan { end, ..loan }
    }

    /// The place that whoever borrows what `expr` made assigns to: where its
    /// owner has it.
    pub(super) fn made_place(&self, expr: AstExprId) -> Option<Origin> {
        let value = self.value_made_by(expr)?;
        Some(Origin::Place(Place::local(value)))
    }

    /// Leaves `end` in the slot of the task, and gives what was in it.
    fn swap_loan_end(&mut self, end: Operand) -> Operand {
        let ty = self.nullable(self.convert_tir_ty_for_runtime(&self.loan_end_type()));
        let given = Place::local(self.temp(ty.clone()));
        self.assign_operand(given.clone(), end);
        let before = Place::local(self.temp(ty));
        self.call_sys("_swap_loan_end", vec![Operand::Copy(given)], before.clone());
        Operand::Copy(before)
    }

    /// `(unknown) -> void throws unknown`
    fn loan_end_type(&self) -> Tir2Ty {
        let end = self.lang_function(LangPackage::Baml, &["sys"], "_end_loan");
        callable_signature(self.db, end).params[0].ty.clone()
    }

    pub(super) fn nullable(&self, ty: RuntimeTy) -> RuntimeTy {
        crate::ir::union_of(self.hir_facts(), [ty, RuntimeTy::Null])
    }
}
