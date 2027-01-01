//! `lend`: a result that borrows from the function's arguments.

use baml_base::Hold;
use baml_compiler2_ast::ExprId;

use crate::{
    LentTo,
    check::{At, Checker, Pending, Role, Source, Value, Want},
    error::Problem,
    place::{NameId, Path, Place},
    state::Holder,
};

impl Checker<'_> {
    pub(crate) fn lend(&mut self, expr: ExprId, at: At) {
        let Some(lends) = self.signature.lends.clone() else {
            self.eval(expr, &Want::look());
            self.report(at, Problem::NoClause);
            self.state.unreachable = true;
            return;
        };
        let value = self.lent(expr, lends.mutable);
        let made = self.worth_ending(value.made);
        self.result.ends.lent.extend(made);
        if value.piece {
            self.report(expr, Problem::NeedsAName);
        }
        if lends.mutable && !value.mutable {
            self.report(expr, Problem::LendsALook);
        }
        for source in value.sources {
            for source in self.trace(source, at, false, &is_the_callers) {
                if !self.in_clause(&source) {
                    let place = self.written(&source.path);
                    self.report(
                        expr,
                        Problem::NotInClause {
                            place,
                            mutable: source.mutable,
                        },
                    );
                }
            }
        }
        self.note_still_lent(at);
        self.cleanup_fits_clause(at);
        self.state.unreachable = true;
    }

    /// Notes which names here may still change after the `lend`: what they
    /// borrow stays lent, or only this function has it. The caller may use
    /// everything else again, so a name that may borrow some of that too has its
    /// last value by now.
    fn note_still_lent(&mut self, at: At) {
        let Some(lends) = self.signature.lends.clone() else {
            return;
        };
        let clause: Vec<Path> = lends
            .places
            .iter()
            .filter(|lent| lent.mutable)
            .filter_map(|lent| {
                let root = *self.signature.params.get(lent.root as usize)?;
                let mut path = Path::name(root);
                path.fields.extend(lent.fields.iter().cloned());
                Some(path)
            })
            .collect();
        let names: Vec<NameId> = self
            .blocks
            .iter()
            .flatten()
            .filter_map(|pending| match pending {
                Pending::Name(id) => Some(*id),
                Pending::Defer { .. } => None,
            })
            .collect();
        for id in names {
            let Some(declared) = self.var(id).declared else {
                continue;
            };
            let callers: Vec<Path> = if is_the_callers(self.var(id)) {
                vec![Path::name(id)]
            } else {
                let sources = self.sources_of(id).into_iter();
                sources
                    .flat_map(|source| self.trace(source, at, false, &is_the_callers))
                    .map(|source| source.path)
                    .collect()
            };
            let in_clause = |path: &Path| {
                let holds =
                    |lent: &Path| lent.root == path.root && path.fields.starts_with(&lent.fields);
                clause.iter().any(holds)
            };
            if callers.iter().all(in_clause) {
                self.result.still_lent.insert(LentTo::Name(declared));
            }
        }
    }

    /// The value of a `lend`. A name that borrows is passed on whole.
    fn lent(&mut self, expr: ExprId, mutable: bool) -> Value {
        if let Some(place) = self.place(expr)
            && place.path.is_whole()
            && self.var(place.path.root).hold != Hold::Own
            && self.var(place.path.root).role == Role::Local
        {
            let id = place.path.root;
            self.access(&place, crate::check::Use::Look, expr);
            if mutable {
                self.lends_place(&place, expr);
            }
            return Value {
                sources: self.sources_of(id),
                mutable: self.var(id).hold == Hold::Mut,
                lent: self.var(id).holds_loan,
                ..Value::default()
            };
        }
        if let Some(place) = self.place(expr) {
            if mutable && !self.may_change(&place) {
                self.report(expr, Problem::LendsALook);
                return Value::new();
            }
            // The clause may list with `mut` what the result only looks at:
            // the caller's borrow then keeps everyone else out.
            let change = mutable || self.may_change(&place) && self.clause_changes(&place);
            return self.eval(expr, &Want::borrow(change));
        }
        self.eval(expr, &Want::borrow(mutable))
    }

    fn clause_changes(&self, place: &Place) -> bool {
        let Some(lends) = &self.signature.lends else {
            return false;
        };
        lends.places.iter().any(|lent| {
            lent.mutable
                && self.signature.params.get(lent.root as usize) == Some(&place.path.root)
                && crate::place::overlap(&lent.fields, &place.path.fields)
        })
    }

    /// Whether the clause lists `source`, or something it is inside of.
    fn in_clause(&self, source: &Source) -> bool {
        let Some(lends) = &self.signature.lends else {
            return false;
        };
        lends.places.iter().any(|lent| {
            (lent.mutable || !source.mutable)
                && self.signature.params.get(lent.root as usize) == Some(&source.path.root)
                && source.path.fields.starts_with(&lent.fields)
        })
    }

    /// The rest of the function runs when the caller's borrow ends, so it may
    /// touch only what the clause keeps lent until then.
    fn cleanup_fits_clause(&mut self, at: At) {
        let here = self.state.clone();
        let blocks = self.blocks.clone();
        let kept: Vec<_> = blocks
            .iter()
            .flatten()
            .filter_map(|pending| match pending {
                Pending::Name(id) if self.var(*id).holds_loan && self.state.gone(*id).is_none() => {
                    Some(*id)
                }
                _ => None,
            })
            .collect();
        for id in kept {
            for source in self.sources_of(id) {
                self.runs_after_lend(source, at);
            }
        }
        self.after_lend = true;
        while let Some(block) = self.blocks.last_mut() {
            match block.pop() {
                Some(Pending::Defer { body, .. }) => self.run_defer(body),
                Some(Pending::Name(id)) => self.state.end_loans_of(Holder::Name(id)),
                None => {
                    self.blocks.pop();
                }
            }
        }
        self.after_lend = false;
        self.blocks = blocks;
        self.state = here;
    }

    /// Holds one use after a `lend` against the clause.
    pub(crate) fn runs_after_lend(&mut self, source: Source, at: At) {
        for source in self.trace(source, at, false, &is_the_callers) {
            let var = self.var(source.path.root);
            // A parameter that is copied is the function's own.
            let own_copy = source.path.is_whole()
                && self.copies(&var.ty)
                && !source.mutable
                && var.hold != Hold::Mut;
            if !own_copy && !self.in_clause(&source) {
                let place = self.written(&source.path);
                self.report(
                    at,
                    Problem::CleanupNotInClause {
                        place,
                        mutable: source.mutable,
                    },
                );
            }
        }
    }
}

/// A parameter the caller still owns.
fn is_the_callers(var: &crate::check::Var) -> bool {
    var.role == Role::Parameter && var.hold != Hold::Own
}
