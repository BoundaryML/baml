//! The errors the end of a loan may throw.
//!
//! A function that lends may still have something to do when the loan ends, and
//! that may throw what the function throws. For a `catch` around the call alone
//! this is too late: the error comes out where the borrow ends.

use baml_base::Hold;

use super::{ExprBody, ExprId, InferTy, InferenceContext, PatId, Ty, pat::names_whole_value};

/// A call of a function that lends.
#[derive(Clone)]
pub(super) struct Loan {
    call: ExprId,
    lent: Ty,
    throws: Ty,
}

impl InferenceContext<'_> {
    pub(super) fn note_loan(&mut self, call: ExprId, lent: &Ty, throws: &Ty) {
        if matches!(throws.kind(), InferTy::Never) {
            return;
        }
        self.loans.push(Loan {
            call,
            lent: lent.clone(),
            throws: throws.clone(),
        });
    }

    /// Where one of `patterns` borrows `value`, a copy isn't enough, also when
    /// its type has silent ones.
    pub(super) fn note_borrowed(
        &mut self,
        body: &ExprBody,
        patterns: impl IntoIterator<Item = PatId>,
        value: ExprId,
    ) {
        let borrows = |pattern| names_whole_value(body, pattern, |hold| hold != Hold::Own);
        if patterns.into_iter().any(borrows) {
            self.borrowed.extend(body.value_tails(value));
        }
    }

    /// The name that is `pattern` holds the loans of `value`, which begin at
    /// `start`.
    pub(super) fn note_loans_of(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        value: ExprId,
        start: usize,
    ) {
        let Some(binding) = self.binding_for_pattern(pattern) else {
            return;
        };
        let tails = body.value_tails(value);
        let held: Vec<Ty> = self.loans[start..]
            .iter()
            .filter(|loan| tails.contains(&loan.call))
            .map(|loan| loan.throws.clone())
            .collect();
        if !held.is_empty() {
            self.loans_of_binding.insert(binding, held);
        }
    }

    /// The block whose loans begin at `start` is left with `tail`.
    pub(super) fn leave_loans(&mut self, body: &ExprBody, tail: Option<ExprId>, start: usize) {
        if self.loans.len() == start {
            return;
        }
        let tails = tail.map_or_else(Vec::new, |tail| body.value_tails(tail));
        let inside = self.loans.split_off(start);
        let outside = inside.into_iter().filter(|loan| tails.contains(&loan.call));
        self.loans.extend(outside);
    }

    /// What the loans since `start` may throw once the expression they are in is
    /// done: nothing when only a copy is left.
    pub(super) fn loans_that_last(&mut self, start: usize) -> Vec<(ExprId, Ty)> {
        let loans = self.loans[start..].to_vec();
        loans
            .into_iter()
            .filter(|loan| {
                self.borrowed.contains(&loan.call)
                    || !crate::layout::is_copied(self.db, &self.plain_finalized(&loan.lent))
            })
            .map(|loan| (loan.call, loan.throws))
            .collect()
    }

    /// `drop x;`
    pub(super) fn end_loans_of(&mut self, body: &ExprBody, name: ExprId) {
        let Some(binding) = self.local_binding(body, name) else {
            return;
        };
        for throws in self
            .loans_of_binding
            .get(&binding)
            .cloned()
            .unwrap_or_default()
        {
            self.record_throw(name, &throws);
        }
    }
}
