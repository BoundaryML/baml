//! Walking expressions, in the order they run.

use baml_base::{Hold, Name};
use baml_compiler2_ast::{
    BinaryOp, CatchClause, Expr, ExprId, MatchArmId, PatId, StmtId, TemplateTag,
};
use baml_type::Ty;

use crate::{
    Declared,
    check::{At, Checker, NameKey, Role, TaskScope, Use, Value, Want},
    pattern::Scrutinee,
    place::NameId,
    state::{Loss, State, Taker},
};

impl Checker<'_> {
    /// Walks `expr`, whose value is needed for what `want` says.
    pub(crate) fn eval(&mut self, expr: ExprId, want: &Want) -> Value {
        let mut value = self.eval_any(expr, want);
        if !want.is_own() && self.is_new(expr, &value) {
            value.made = vec![expr];
            self.keep(&value.made);
        }
        if self.type_of(expr) == Ty::Never {
            self.may_throw();
            self.state.unreachable = true;
        }
        value
    }

    /// Whether `value` is something `expr` itself made, and has to end.
    fn is_new(&self, expr: ExprId, value: &Value) -> bool {
        let makes = match &self.body.exprs[expr] {
            Expr::Binary { op, .. } => {
                !matches!(op, BinaryOp::And | BinaryOp::Or | BinaryOp::NullCoalesce)
            }
            Expr::Template { tag, .. } => matches!(tag, TemplateTag::Custom { .. }),
            Expr::Unary { .. }
            | Expr::Await { .. }
            | Expr::Call { .. }
            | Expr::OptionalCall { .. }
            | Expr::Object { .. }
            | Expr::Array { .. }
            | Expr::Tuple { .. }
            | Expr::Map { .. }
            | Expr::Lambda(_) => true,
            // A method that uses up what it is on, as a value.
            Expr::Path(_) => self.result.ends.captures.contains_key(&expr),
            _ => false,
        };
        makes && !value.is_borrow() && !self.copies(&self.type_of(expr))
    }

    /// Walks the body of a function, a closure, a loop or a `defer`. What its
    /// last expression makes and nobody owns ends before its names do.
    pub(crate) fn eval_body(&mut self, body: ExprId, want: &Want) -> Value {
        self.in_body(body, |checker| checker.eval(body, want))
    }

    pub(crate) fn in_body<R>(&mut self, body: ExprId, walk: impl FnOnce(&mut Self) -> R) -> R {
        if let Expr::Block { tail_expr, .. } = self.body.exprs[body] {
            self.last_of_body.extend(tail_expr);
            walk(self)
        } else {
            self.in_frame(At::Expr(body), false, walk)
        }
    }

    /// Walks `expr` to look at it, then runs `after` while its value is still
    /// needed.
    pub(crate) fn look_during(&mut self, expr: ExprId, after: impl FnOnce(&mut Self)) -> Value {
        let value = self.eval(expr, &Want::look());
        // A copy needs nothing.
        let held = if self.copies(&self.type_of(expr)) {
            &[][..]
        } else {
            &value.sources
        };
        self.while_held(held, after);
        value
    }

    fn eval_any(&mut self, expr: ExprId, want: &Want) -> Value {
        if let Some(place) = self.place(expr) {
            self.indexes(expr);
            return self.use_place(&place, want, expr);
        }
        let body = self.body;
        match &body.exprs[expr] {
            Expr::Literal(_)
            | Expr::SiteToken(_)
            | Expr::ByteStringLiteral(_)
            | Expr::Null
            | Expr::QualifiedPath { .. }
            | Expr::Missing => Value::new(),
            Expr::Path(segments) => self.method_value(expr, segments, want),
            Expr::GenericApply { base, .. } => self.eval(*base, want),
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.eval(*condition, &Want::look());
                self.either(
                    |checker| checker.eval(*then_branch, want),
                    |checker| checker.eval_or_nothing(*else_branch, want),
                )
            }
            Expr::IfBinding {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => self.with_scrutinee(*scrutinee, [*pattern], |checker, scrutinee| {
                checker.either(
                    |checker| {
                        checker.in_block(At::Expr(*then_branch), |checker| {
                            checker.bind(*pattern, scrutinee);
                            checker.eval(*then_branch, &checker.leaving(want))
                        })
                    },
                    |checker| checker.eval_or_nothing(*else_branch, want),
                )
            }),
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let patterns = arms.iter().map(|&arm| self.body.match_arms[arm].pattern);
                self.with_scrutinee(*scrutinee, patterns, |checker, scrutinee| {
                    checker.arms(arms, scrutinee, want)
                })
            }
            Expr::Is { scrutinee, .. } => {
                self.eval(*scrutinee, &Want::look());
                Value::new()
            }
            Expr::Catch { base, clause } => self.catch(*base, clause, want),
            Expr::Throw { value } => {
                self.throw(*value);
                Value::default()
            }
            Expr::Return { value } => {
                self.return_(*value, At::Expr(expr));
                Value::default()
            }
            Expr::Await { future } => {
                let taker = Taker::Written("await".to_string());
                self.eval(*future, &Want::own(taker));
                self.may_throw();
                if self.may_have_drop(&self.type_of(*future)) {
                    self.result.ends.awaited.insert(*future);
                }
                Value::new()
            }
            Expr::BindingLifetime { place } => {
                self.ask_lifetime(expr, *place);
                Value::new()
            }
            Expr::Binary { op, lhs, rhs } => self.binary(*op, *lhs, *rhs, want),
            Expr::Unary { expr, .. } => {
                self.eval(*expr, &Want::look());
                Value::new()
            }
            Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args } => {
                self.call(expr, *callee, args, want)
            }
            Expr::Object { members, .. } => self.object(expr, members, want),
            Expr::Array { elements } => self.array(elements, want),
            Expr::Tuple { elements } => self.tuple(elements, want),
            Expr::Map { members } => self.map(expr, members, want),
            Expr::Block { stmts, tail_expr } => self.in_block(At::Expr(expr), |checker| {
                checker.block(stmts, *tail_expr, want)
            }),
            Expr::Scope { body, .. } => self.task_scope(*body, want),
            Expr::MemberAccess { base, .. }
            | Expr::OptionalMemberAccess { base, .. }
            | Expr::Index { base, .. }
            | Expr::OptionalIndex { base, .. } => self.piece(expr, *base, want),
            Expr::Upcast { base, .. } | Expr::OptionalChain { expr: base } => {
                self.eval(*base, want)
            }
            Expr::Lambda(lambda) => self.closure(expr, lambda, want),
            Expr::Template { tag, .. } => match tag {
                TemplateTag::Default { elaborated } => self.eval(*elaborated, want),
                TemplateTag::Custom { tag, body } => {
                    self.eval(*tag, &Want::look());
                    self.template_body(expr, *body);
                    self.may_throw();
                    Value::new()
                }
            },
        }
    }

    pub(crate) fn eval_or_nothing(&mut self, expr: Option<ExprId>, want: &Want) -> Value {
        expr.map_or_else(Value::new, |expr| self.eval(expr, want))
    }

    pub(crate) fn block(&mut self, stmts: &[StmtId], tail: Option<ExprId>, want: &Want) -> Value {
        for &stmt in stmts {
            self.stmt(stmt);
        }
        let want = self.leaving(want);
        let Some(tail) = tail else {
            return Value::new();
        };
        self.passes(tail, &want);
        // What only the last expression needed ends before the block's names.
        let goes_out = !self.last_of_body.contains(&tail);
        let value = self.in_frame(At::Expr(tail), false, |checker| {
            let value = checker.eval(tail, &want);
            if goes_out {
                checker.forget(&value.made);
            }
            value
        });
        if goes_out {
            self.keep(&value.made);
        }
        value
    }

    /// Notes that the value of `expr` leaves the block it is in.
    pub(crate) fn passes(&mut self, expr: ExprId, want: &Want) {
        if want.is_own() && self.may_have_drop(&self.type_of(expr)) {
            self.result.ends.passing.insert(expr);
        }
    }

    /// Runs one of two paths, each from the state here.
    pub(crate) fn either(
        &mut self,
        first: impl FnOnce(&mut Self) -> Value,
        second: impl FnOnce(&mut Self) -> Value,
    ) -> Value {
        let before = self.state.clone();
        let first = first(self);
        let after_first = std::mem::replace(&mut self.state, before);
        let second = second(self);
        let (first_left, second_left) = (after_first.unreachable, self.state.unreachable);
        self.state.join(after_first);
        // A path that leaves has no value.
        match (first_left, second_left) {
            (true, false) => second,
            (false, true) => first,
            _ => first.join(second),
        }
    }

    fn arms(
        &mut self,
        arms: &[MatchArmId],
        scrutinee: &crate::pattern::Scrutinee,
        want: &Want,
    ) -> Value {
        let Some((&arm, rest)) = arms.split_first() else {
            // The types say one of the arms fits.
            self.state.unreachable = true;
            return Value::new();
        };
        let arm = &self.body.match_arms[arm];
        let run = |checker: &mut Self| {
            checker.in_block(At::Expr(arm.body), |checker| {
                checker.bind(arm.pattern, scrutinee);
                if let Some(guard) = arm.guard {
                    checker.guard(arm.pattern, guard);
                }
                checker.eval(arm.body, &checker.leaving(want))
            })
        };
        self.either(run, |checker| checker.arms(rest, scrutinee, want))
    }

    /// A guard only looks at what its arm owns: when it says no, the next arm
    /// gets it.
    fn guard(&mut self, pattern: PatId, guard: ExprId) {
        let bound = self.names_in(pattern);
        let owned: Vec<NameId> = bound
            .iter()
            .filter_map(|bound| {
                let declared = Declared::Pattern(bound.pattern);
                self.names.get(&NameKey::Local(declared)).copied()
            })
            .filter(|&id| self.var(id).hold == Hold::Own)
            .collect();
        for &id in &owned {
            self.var_mut(id).hold = Hold::Look;
        }
        self.eval(guard, &Want::look());
        for id in owned {
            self.var_mut(id).hold = Hold::Own;
        }
    }

    fn catch(&mut self, base: ExprId, clause: &CatchClause, want: &Want) -> Value {
        self.catches.push(Vec::new());
        let before = self.state.clone();
        let value = self.in_frame(At::Expr(base), true, |checker| checker.eval(base, want));
        let thrown = self.catches.pop().unwrap_or_default();
        let after = std::mem::replace(&mut self.state, before);
        // Whatever may have been lost before an error is gone in the arms.
        // What was lent inside has ended, except to tasks that still run.
        let mut state = State {
            unreachable: true,
            ..State::default()
        };
        let loans = std::mem::take(&mut self.state.loans);
        for mut at_throw in thrown {
            let tasks = &self.task_scopes;
            at_throw.loans.retain(|loan| {
                loans.contains(loan) || tasks.iter().any(|tasks| tasks.holder == loan.holder)
            });
            state.join(at_throw);
        }
        if state.unreachable {
            // Nothing throws. The arms are still walked, as if at the start.
            state = self.state.clone();
            state.loans = loans;
        }
        self.state = state;
        let caught = self.in_block(At::Expr(base), |checker| {
            let error = checker.declare_error(base, clause.binding);
            if let Some(trace) = clause.stack_trace_binding {
                checker.bind_new(trace);
            }
            checker.catch_arms(&clause.arms, &error, want)
        });
        let (left, caught_left) = (after.unreachable, self.state.unreachable);
        self.state.join(after);
        match (left, caught_left) {
            (true, false) => caught,
            (false, true) => value,
            _ => value.join(caught),
        }
    }

    /// The error a `catch` gets owns itself, whether it has a name or not.
    fn declare_error(&mut self, base: ExprId, pattern: PatId) -> Scrutinee {
        let named = self.names_in(pattern).pop();
        let id = if let Some(bound) = named {
            self.declare_bound(&bound, Hold::Own)
        } else {
            let ty = self.types.type_of_pat.get(&pattern).cloned();
            let ty = ty.unwrap_or(Ty::Error);
            let key = NameKey::Local(Declared::Pattern(pattern));
            self.declare(key, Name::new("the error"), Hold::Own, &ty, Role::Local)
        };
        Scrutinee {
            place: self.place_of(id),
            expr: base,
            is_named: false,
        }
    }

    fn catch_arms(
        &mut self,
        arms: &[baml_compiler2_ast::CatchArmId],
        error: &Scrutinee,
        want: &Want,
    ) -> Value {
        let Some((&arm, rest)) = arms.split_first() else {
            // An error no arm fits goes on.
            self.state.unreachable = true;
            return Value::new();
        };
        let arm = &self.body.catch_arms[arm];
        self.either(
            |checker| {
                checker.in_block(At::Expr(arm.body), |checker| {
                    checker.bind(arm.pattern, error);
                    checker.eval(arm.body, &checker.leaving(want))
                })
            },
            |checker| checker.catch_arms(rest, error, want),
        )
    }

    pub(crate) fn throw(&mut self, value: ExprId) {
        self.eval(value, &Want::own(Taker::Error));
        self.may_throw();
        self.state.unreachable = true;
    }

    fn ask_lifetime(&mut self, expr: ExprId, asked: ExprId) {
        let Some(place) = self.place(asked) else {
            // Not a name, which the type checker reports.
            return;
        };
        let answer = self.lifetime(&place);
        // A loop or a `defer` is walked more than once: the least counts.
        match self.result.lifetimes.entry(expr) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(answer);
            }
            std::collections::hash_map::Entry::Occupied(mut entry) => {
                if answer.level < entry.get().level {
                    entry.insert(answer);
                }
            }
        }
    }

    fn binary(&mut self, op: BinaryOp, lhs: ExprId, rhs: ExprId, want: &Want) -> Value {
        match op {
            // The right side runs only sometimes.
            BinaryOp::And | BinaryOp::Or => {
                self.eval(lhs, &Want::look());
                self.either(|checker| checker.eval(rhs, &Want::look()), |_| Value::new());
                Value::new()
            }
            BinaryOp::NullCoalesce => {
                let value = self.eval(lhs, want);
                let mut other = None;
                self.either(
                    |checker| {
                        other = Some(checker.eval(rhs, want));
                        Value::new()
                    },
                    |_| Value::new(),
                );
                other.map_or(value.clone(), |other| value.join(other))
            }
            _ => {
                self.look_during(lhs, |checker| {
                    checker.eval(rhs, &Want::look());
                });
                self.may_throw();
                Value::new()
            }
        }
    }

    fn task_scope(&mut self, body: ExprId, want: &Want) -> Value {
        let holder = self.holder();
        self.task_scopes.push(TaskScope {
            holder,
            depth: self.blocks.len() + 1,
        });
        self.passes(body, want);
        let value = self.eval(body, want);
        self.task_scopes.pop();
        self.state.end_loans_of(holder);
        self.may_throw();
        value
    }

    /// A field or an element of something that has no name: `make().items`.
    fn piece(&mut self, expr: ExprId, base: ExprId, want: &Want) -> Value {
        let is_copy = want.hold != Hold::Mut && self.copies(&self.type_of(expr));
        let hold = Want {
            hold: if is_copy {
                Hold::Look
            } else {
                want.hold.min(Hold::Mut)
            },
            ..Want::look()
        };
        let mut value = self.eval(base, &hold);
        if let Expr::Index { index, .. } | Expr::OptionalIndex { index, .. } =
            &self.body.exprs[expr]
        {
            let index = *index;
            self.while_held(&value.sources, |checker| {
                checker.eval(index, &Want::look());
            });
            self.may_throw();
        } else {
            value.mutable &= self.member_is_mutable(expr);
        }
        if is_copy {
            return Value::new();
        }
        if want.hold == Hold::Mut {
            self.result.places.insert(expr);
        }
        value.piece = true;
        self.wanted(value, want, expr)
    }

    /// Holds a value against what it is needed for: an owner can't keep a
    /// borrow.
    pub(crate) fn wanted(&mut self, value: Value, want: &Want, expr: ExprId) -> Value {
        use crate::error::Problem;
        if want.is_own() && (value.is_borrow() || value.piece) {
            let taker = want.taker.clone();
            self.report(
                expr,
                if value.piece && !value.is_borrow() {
                    Problem::NeedsAName
                } else {
                    Problem::KeepsABorrow { taker }
                },
            );
            return Value::new();
        }
        if want.hold == Hold::Mut && !value.mutable {
            self.report(expr, Problem::ResultIsALook);
        }
        value
    }

    /// Names a value a pattern takes from nowhere the check knows: an error
    /// that was caught, an element a loop took.
    pub(crate) fn bind_new(&mut self, pattern: PatId) {
        if self.whole_name(pattern).is_none() {
            self.takes_apart(pattern);
        }
        for bound in self.names_in(pattern) {
            self.declare_bound(&bound, Hold::Own);
        }
    }

    /// Ends `place` at a `drop x;`.
    pub(crate) fn drop_name(&mut self, expr: ExprId, stmt: StmtId) {
        use crate::error::Problem;
        let Some(place) = self.place(expr) else {
            self.eval(expr, &Want::look());
            return;
        };
        let id = place.path.root;
        if self.var(id).role == Role::Global {
            let name = self.var(id).name.clone();
            return self.report(stmt, Problem::Global { name });
        }
        self.access(&place, Use::End, stmt);
        if self.is_kept(id, stmt) {
            return;
        }
        let declared = self.var(id).declared;
        self.result.dropped.extend(declared);
        self.result.ends.given.extend(declared);
        let holds_loan = self.var(id).holds_loan;
        self.end_name(id, At::Stmt(stmt), Loss::Dropped);
        self.result.ends.drops.insert(expr, self.ended_with(id));
        // The cleanup that waited may fail.
        if holds_loan {
            self.may_throw();
        }
    }
}
