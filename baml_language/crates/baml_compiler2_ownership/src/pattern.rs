//! Patterns: which names they declare, and what each name gets.

use baml_base::{Hold, Name};
use baml_compiler2_ast::{ExprId, PatId, Pattern};
use baml_compiler2_hir_ty::layout;
use baml_type::Ty;

use crate::{
    Declared,
    check::{At, Checker, NameKey, Role, Source, Use, Value, Want},
    error::Problem,
    place::{NameId, Place},
    state::{Borrower, Holder, Loan, Loss, Taker},
};

/// What a pattern is held against.
pub(crate) struct Scrutinee {
    pub(crate) place: Place,
    pub(crate) expr: ExprId,
    /// Whether `expr` names `place` itself.
    pub(crate) is_named: bool,
}

/// A name a pattern declares.
pub(crate) struct Bound {
    pub(crate) pattern: PatId,
    pub(crate) name: Name,
    pub(crate) hold: Hold,
    ty: Ty,
    /// The piece it names, when what the pattern is held against has a place.
    place: Option<Place>,
}

impl Checker<'_> {
    /// The names `pattern` declares.
    pub(crate) fn names_in(&self, pattern: PatId) -> Vec<Bound> {
        let mut names = Vec::new();
        self.collect_names(pattern, None, &mut names);
        names
    }

    fn collect_names(&self, pattern: PatId, place: Option<&Place>, names: &mut Vec<Bound>) {
        let ty = self
            .types
            .type_of_pat
            .get(&pattern)
            .cloned()
            .unwrap_or(Ty::Error);
        let element = || {
            place.cloned().map(|mut place| {
                place.enter_element(Ty::Error);
                place
            })
        };
        let field = |field: &Name, mutable: bool| {
            place.cloned().map(|mut place| {
                place.enter_field(field, mutable, Ty::Error);
                place
            })
        };
        match &self.body.patterns[pattern] {
            Pattern::Wildcard | Pattern::Type(_) => {}
            Pattern::Bind { name, subpat } => {
                names.push(Bound {
                    pattern,
                    name: name.clone(),
                    hold: self.hold_of(pattern).unwrap_or(Hold::Own),
                    place: place.cloned().map(|place| Place {
                        ty: ty.clone(),
                        ..place
                    }),
                    ty,
                });
                if let Some(inner) = subpat {
                    self.collect_names(*inner, place, names);
                }
            }
            Pattern::Class { fields, .. } => {
                let ty = self.unfold(&ty);
                for part in fields {
                    let mutable = self.field_is_mutable(&ty, &part.field);
                    self.collect_names(part.pat, field(&part.field, mutable).as_ref(), names);
                }
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                let rest = rest.as_ref().and_then(|rest| rest.pat);
                for &part in prefix.iter().chain(&rest).chain(suffix) {
                    self.collect_names(part, element().as_ref(), names);
                }
            }
            Pattern::Tuple(parts) => {
                for (index, &part) in parts.iter().enumerate() {
                    let slot = Name::new(index.to_string());
                    self.collect_names(part, field(&slot, true).as_ref(), names);
                }
            }
            // Every alternative declares the same names.
            Pattern::Or(alternatives) => {
                if let Some(&first) = alternatives.first() {
                    self.collect_names(first, place, names);
                }
            }
        }
    }

    pub(crate) fn hold_of(&self, pattern: PatId) -> Option<Hold> {
        self.body.pattern_holds.get(&pattern).copied()
    }

    /// The name a pattern gives to all of the value, when it is only that.
    pub(crate) fn whole_name(&self, pattern: PatId) -> Option<Bound> {
        match &self.body.patterns[pattern] {
            Pattern::Bind { subpat: None, .. } => {}
            Pattern::Bind {
                subpat: Some(inner),
                ..
            } if matches!(self.body.patterns[*inner], Pattern::Type(_)) => {}
            _ => return None,
        }
        self.names_in(pattern).pop()
    }

    /// The word a pattern was written with, `None` when it names nothing.
    pub(crate) fn pattern_hold(&self, pattern: PatId) -> Option<Hold> {
        self.names_in(pattern)
            .iter()
            .map(|bound| bound.hold)
            .chain(self.hold_of(pattern))
            .max()
    }

    /// Names the pieces of a value that has a place, where the pattern fits.
    pub(crate) fn bind(&mut self, pattern: PatId, scrutinee: &Scrutinee) {
        let Some(hold) = self.pattern_hold(pattern) else {
            return;
        };
        // What the pattern found out about the type.
        let mut place = scrutinee.place.clone();
        if let Some(ty) = self.types.type_of_pat.get(&pattern) {
            place.ty = ty.clone();
        }
        let mut names = Vec::new();
        self.collect_names(pattern, Some(&place), &mut names);
        if hold == Hold::Own {
            let loss = match self.whole_name(pattern) {
                Some(bound) => Loss::Given(Taker::Name(bound.name)),
                None => {
                    self.takes_apart(pattern);
                    Loss::TakenApart
                }
            };
            if self.copies(&place.ty) {
                self.access(&place, Use::Look, scrutinee.expr);
            } else if self.take(&place, loss, scrutinee.expr) {
                let ended = self.ended_with(place.path.root);
                self.result.ends.takes.insert(pattern, ended);
            }
            for bound in names {
                self.declare_bound(&bound, Hold::Own);
            }
            return;
        }
        // Two pieces of one pattern are never the same, so each is held
        // against what was lent before.
        for bound in &names {
            if let Some(place) = &bound.place {
                let does = if bound.hold == Hold::Mut {
                    Use::Change
                } else {
                    Use::Look
                };
                self.access(place, does, bound.pattern);
                if bound.hold == Hold::Mut {
                    if place.path == scrutinee.place.path && scrutinee.is_named {
                        self.lends_place(place, scrutinee.expr);
                    } else {
                        self.may_replace(place);
                    }
                }
            }
        }
        for bound in names {
            let id = self.declare_bound(&bound, bound.hold);
            if let Some(place) = bound.place {
                self.state.loans.push(Loan {
                    path: place.path,
                    mutable: bound.hold == Hold::Mut,
                    holder: Holder::Name(id),
                    to: Borrower::Name(bound.name),
                });
            }
        }
    }

    /// Notes that `pattern` takes a value apart, which one with a `drop` doesn't
    /// allow.
    pub(crate) fn takes_apart(&mut self, pattern: PatId) {
        let ty = self.types.type_of_pat.get(&pattern);
        if ty.is_some_and(|ty| self.may_have_drop(ty)) {
            self.result.ends.apart.insert(pattern);
        }
        self.part_taken_apart(pattern);
    }

    /// Reports each object a pattern would take apart whose `drop` needs all
    /// of it.
    fn part_taken_apart(&mut self, pattern: PatId) {
        let parts: Vec<PatId> = match &self.body.patterns[pattern] {
            Pattern::Wildcard | Pattern::Type(_) => Vec::new(),
            Pattern::Bind { subpat, .. } => subpat.iter().copied().collect(),
            Pattern::Class { fields, .. } => {
                if let Some(Ty::Class(head, _)) = self.types.type_of_pat.get(&pattern)
                    && let Some(class) = layout::class_ref_of(self.db, head)
                    && self.has_drop(class)
                {
                    let class = head.name().to_string();
                    self.report(pattern, Problem::TakesApartADrop { class });
                }
                fields.iter().map(|part| part.pat).collect()
            }
            Pattern::Array { prefix, suffix, .. } => prefix.iter().chain(suffix).copied().collect(),
            Pattern::Tuple(parts) | Pattern::Or(parts) => parts.clone(),
        };
        for part in parts {
            self.part_taken_apart(part);
        }
    }

    pub(crate) fn declare_bound(&mut self, bound: &Bound, hold: Hold) -> NameId {
        self.declare(
            NameKey::Local(Declared::Pattern(bound.pattern)),
            bound.name.clone(),
            hold,
            &bound.ty,
            Role::Local,
        )
    }

    /// Names a whole value.
    pub(crate) fn declare_value(&mut self, bound: &Bound, value: Value, at: At) {
        let id = self.declare_bound(bound, bound.hold);
        self.hold_value(id, value, &Borrower::Name(bound.name.clone()), at);
    }

    /// Lets `id` hold a value: what the value borrows is lent to it.
    pub(crate) fn hold_value(&mut self, id: NameId, value: Value, to: &Borrower, at: At) {
        let var = self.var_mut(id);
        if var.hold != Hold::Own {
            var.holds_loan = value.lent;
        }
        var.made.clone_from(&value.made);
        let declared = var.declared;
        let made = self.worth_ending(value.made);
        if let Some(declared) = declared
            && !made.is_empty()
        {
            self.result.ends.held.insert(declared, made);
        }
        self.lend_all(value.sources, Holder::Name(id), to, at);
    }

    /// Lends each source, which is an error where another loan is in the way.
    pub(crate) fn lend_all(&mut self, sources: Vec<Source>, holder: Holder, to: &Borrower, at: At) {
        for source in sources {
            let in_the_way = self
                .state
                .loans
                .iter()
                .find(|loan| {
                    loan.holder != holder
                        && (loan.mutable || source.mutable)
                        && loan.path.overlaps(&source.path)
                })
                .map(|loan| (loan.to.clone(), loan.mutable));
            if let Some((to, for_change)) = in_the_way {
                let place = self.written(&source.path);
                self.report(
                    at,
                    Problem::Lent {
                        place,
                        to,
                        for_change,
                    },
                );
            }
            self.state.loans.push(Loan {
                path: source.path,
                mutable: source.mutable,
                holder,
                to: to.clone(),
            });
        }
    }

    /// Runs `walk` with the place that `patterns` are held against. A value
    /// without a name is kept until `walk` is done. It is lent for change when
    /// a pattern asks for that.
    pub(crate) fn with_scrutinee(
        &mut self,
        expr: ExprId,
        patterns: impl IntoIterator<Item = PatId>,
        walk: impl FnOnce(&mut Self, &Scrutinee) -> Value,
    ) -> Value {
        if let Some(place) = self.place(expr) {
            self.indexes(expr);
            self.access(&place, Use::Look, expr);
            let is_named = true;
            return walk(
                self,
                &Scrutinee {
                    place,
                    expr,
                    is_named,
                },
            );
        }
        let holds = patterns
            .into_iter()
            .filter_map(|pattern| self.pattern_hold(pattern));
        let want = match holds.filter(|&hold| hold != Hold::Own).max() {
            Some(hold) => Want::borrow(hold == Hold::Mut),
            None => Want::look(),
        };
        self.in_block(At::Expr(expr), |checker| {
            let value = checker.eval(expr, &want);
            let place = checker.keep_unnamed(expr, value, &Borrower::Value);
            let is_named = false;
            walk(
                checker,
                &Scrutinee {
                    place,
                    expr,
                    is_named,
                },
            )
        })
    }

    /// Gives a value the source doesn't name a name of its own, to the end
    /// of the block.
    pub(crate) fn keep_unnamed(&mut self, expr: ExprId, value: Value, to: &Borrower) -> Place {
        let ty = self.type_of(expr);
        let hold = match (value.is_borrow(), value.mutable) {
            (false, _) => Hold::Own,
            (true, true) => Hold::Mut,
            (true, false) => Hold::Look,
        };
        let written = self.body.display_expr(expr);
        let id = self.declare_unkeyed(Name::new(&written), hold, &ty, Role::Local);
        self.hold_value(id, value, to, At::Expr(expr));
        self.place_of(id)
    }

    /// The place that is all of a name.
    pub(crate) fn place_of(&self, id: NameId) -> Place {
        let var = self.var(id);
        Place {
            path: crate::place::Path::name(id),
            ty: var.ty.clone(),
            frozen: false,
            written: var.name.to_string(),
        }
    }
}
