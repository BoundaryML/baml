//! Walking statements.

use baml_base::Hold;
use baml_compiler2_ast::{Expr, ExprId, Literal, PatId, Stmt, StmtId};
use baml_type::Ty;

use crate::{
    check::{At, Checker, LoopFrame, Pending, Source, Use, Value, Want},
    error::Problem,
    pattern::Scrutinee,
    state::{Borrower, Holder, Loan, Taker},
};

impl Checker<'_> {
    pub(crate) fn stmt(&mut self, stmt: StmtId) {
        match &self.body.stmts[stmt] {
            // A value outlives the statement that names it, and a loop makes
            // new values in each pass.
            Stmt::Binding { .. }
            | Stmt::TypeBinding { .. }
            | Stmt::While { .. }
            | Stmt::WhileBinding { .. }
            | Stmt::Defer { .. } => self.stmt_any(stmt),
            _ => self.in_frame(At::Stmt(stmt), false, |checker| checker.stmt_any(stmt)),
        }
    }

    fn stmt_any(&mut self, stmt: StmtId) {
        let body = self.body;
        let at = At::Stmt(stmt);
        match &body.stmts[stmt] {
            Stmt::Expr(expr) => {
                self.eval(*expr, &Want::look());
            }
            Stmt::TypeBinding {
                operand,
                else_branch,
                ..
            } => {
                self.in_frame(At::Expr(*operand), false, |checker| {
                    checker.eval(*operand, &Want::look());
                });
                self.unless(*else_branch, |_| {});
            }
            Stmt::Binding {
                pattern,
                initializer,
                else_branch,
            } => self.binding(*pattern, *initializer, *else_branch, at),
            Stmt::While {
                condition,
                body: pass,
                after,
                ..
            } => {
                let endless = matches!(body.exprs[*condition], Expr::Literal(Literal::Bool(true)));
                self.repeat(
                    |checker| {
                        checker.in_frame(at, false, |checker| {
                            checker.eval(*condition, &Want::look());
                            if !endless {
                                checker.may_exit();
                            }
                            checker.eval_body(*pass, &Want::look());
                        });
                    },
                    |checker| {
                        if let Some(after) = after {
                            checker.stmt(*after);
                        }
                    },
                );
            }
            Stmt::WhileBinding {
                pattern,
                scrutinee,
                body: pass,
            } => self.repeat(
                |checker| {
                    checker.in_frame(at, false, |checker| {
                        checker.with_scrutinee(*scrutinee, [*pattern], |checker, scrutinee| {
                            checker.may_exit();
                            checker.in_block(At::Expr(*pass), |checker| {
                                checker.bind(*pattern, scrutinee);
                                checker.eval_body(*pass, &Want::look());
                                Value::new()
                            })
                        });
                    });
                },
                |_| {},
            ),
            Stmt::For {
                binding,
                collection,
                body: pass,
            } => self.for_(*binding, *collection, *pass),
            Stmt::Return(value) => self.return_(*value, at),
            Stmt::Lend(value) => self.lend(*value, at),
            Stmt::Drop(name) => self.drop_name(*name, stmt),
            Stmt::Throw { value } => self.throw(*value),
            Stmt::Break => self.leave_loop(at, |frame| &mut frame.breaks),
            Stmt::Continue => self.leave_loop(at, |frame| &mut frame.continues),
            Stmt::Defer { body } => self.defer(*body),
            Stmt::Assign { target, value } => {
                self.keep_part_during(*value, &[*target]);
                self.eval(*value, &Want::own(Taker::Assignment));
                self.change(*target, at);
                self.replaces(stmt, *target);
            }
            Stmt::AssignOp { target, value, .. } => {
                self.eval(*value, &Want::look());
                self.change(*target, at);
                self.replaces(stmt, *target);
            }
            Stmt::Missing => {}
        }
    }

    /// Runs `taken`, or the `else` branch when there is one. The branch
    /// leaves.
    fn unless(&mut self, else_branch: Option<ExprId>, taken: impl FnOnce(&mut Self)) {
        let Some(else_branch) = else_branch else {
            return taken(self);
        };
        self.either(
            |checker| {
                taken(checker);
                Value::new()
            },
            |checker| {
                checker.eval_body(else_branch, &Want::look());
                Value::new()
            },
        );
    }

    /// Walks the value of a statement that names it. What only the value needed
    /// ends before the name begins.
    fn initial_value(&mut self, expr: ExprId, want: &Want) -> Value {
        self.in_frame(At::Expr(expr), false, |checker| {
            let value = checker.eval(expr, want);
            // The name takes over.
            checker.forget(&value.made);
            value
        })
    }

    /// `own x = e;`, `borrow C { mut a } = e;`, with or without an `else`.
    fn binding(
        &mut self,
        pattern: PatId,
        initializer: Option<ExprId>,
        else_branch: Option<ExprId>,
        at: At,
    ) {
        let Some(initializer) = initializer else {
            return self.bind_new(pattern);
        };
        // With an `else`, the value stays where it is unless the pattern fits.
        let whole = self.whole_name(pattern);
        if else_branch.is_some() || whole.is_none() {
            if let Some(place) = self.place(initializer) {
                self.in_frame(At::Expr(initializer), false, |checker| {
                    checker.indexes(initializer);
                });
                self.access(&place, Use::Look, initializer);
                let scrutinee = Scrutinee {
                    place,
                    expr: initializer,
                    is_named: true,
                };
                return self.unless(else_branch, |checker| checker.bind(pattern, &scrutinee));
            }
        }
        if self.names_in(pattern).is_empty() {
            // `own _ = e;` keeps nothing: it ends like `e;` does.
            self.in_frame(At::Expr(initializer), false, |checker| {
                checker.eval(initializer, &Want::look());
            });
            return self.unless(else_branch, |_| {});
        }
        let hold = self.pattern_hold(pattern).unwrap_or(Hold::Look);
        if else_branch.is_some()
            && hold == Hold::Own
            && self.may_have_drop(&self.type_of(initializer))
        {
            self.result.ends.unfit.insert(pattern);
        }
        let Some(bound) = whole else {
            // Taking apart something without a name. What the pieces borrow
            // from would end on this line.
            if hold == Hold::Own {
                self.initial_value(initializer, &Want::own(Taker::Pattern));
                self.takes_apart(pattern);
            } else {
                self.initial_value(initializer, &Want::borrow(hold == Hold::Mut));
                self.report(at, Problem::NeedsAName);
            }
            return self.unless(else_branch, |checker| {
                for bound in checker.names_in(pattern) {
                    checker.declare_bound(&bound, hold);
                }
            });
        };
        let value = match hold {
            Hold::Own => {
                self.initial_value(initializer, &Want::own(Taker::Name(bound.name.clone())))
            }
            Hold::Look | Hold::Mut => {
                let value = self.initial_value(initializer, &Want::borrow(hold == Hold::Mut));
                if value.piece {
                    self.report(initializer, Problem::NeedsAName);
                }
                value
            }
        };
        self.unless(else_branch, |checker| {
            checker.declare_value(&bound, value, At::Expr(initializer));
        });
    }

    /// Notes that what was in `target` ends with the assignment `stmt`.
    fn replaces(&mut self, stmt: StmtId, target: ExprId) {
        if self.may_have_drop(&self.type_of(target)) {
            self.result.ends.replaces.insert(stmt);
        }
    }

    /// Changes what `target` names.
    fn change(&mut self, target: ExprId, at: At) {
        if let Some(place) = self.place(target) {
            self.indexes(target);
            self.access(&place, Use::Change, at);
            self.may_replace(&place);
        } else {
            self.eval(target, &Want::borrow(true));
        }
    }

    pub(crate) fn return_(&mut self, value: Option<ExprId>, at: At) {
        if let Some(value) = value {
            self.result_value(value);
        }
        self.leave(0, at);
    }

    /// Walks the value a function returns, or its last expression.
    pub(crate) fn result_value(&mut self, value: ExprId) {
        if self.signature.returns_nothing {
            self.eval(value, &Want::look());
        } else if self.signature.lends.is_some() {
            self.eval(value, &Want::look());
            self.report(value, Problem::ReturnsInsteadOfLending);
        } else {
            let want = Want::own(Taker::Caller);
            self.passes(value, &want);
            self.eval(value, &want);
        }
    }

    /// Walks a function's body.
    pub(crate) fn function_body(&mut self, body: Option<ExprId>) {
        if let Some(body) = body {
            self.in_body(body, |checker| checker.result_value(body));
            self.leave(0, At::Expr(body));
        }
    }

    fn leave_loop(
        &mut self,
        at: At,
        way: impl FnOnce(&mut LoopFrame) -> &mut Vec<crate::state::State>,
    ) {
        // Outside a loop is reported when names are resolved.
        let Some(depth) = self.loops.last().map(|frame| frame.depth) else {
            return;
        };
        let state = self.leave(depth, at);
        if let Some(frame) = self.loops.last_mut() {
            way(frame).push(state);
        }
    }

    /// The loop may end where this is walked: its condition was false.
    fn may_exit(&mut self) {
        let state = self.state.clone();
        if let Some(frame) = self.loops.last_mut() {
            frame.breaks.push(state);
        }
    }

    /// Walks a loop until another pass finds nothing new. Each pass starts
    /// from everything the ones before left behind.
    fn repeat(&mut self, mut pass: impl FnMut(&mut Self), mut after: impl FnMut(&mut Self)) {
        let mut exits = Vec::new();
        loop {
            let before = self.state.clone();
            let names = self.vars.len();
            self.loops.push(LoopFrame {
                depth: self.blocks.len(),
                breaks: Vec::new(),
                continues: Vec::new(),
            });
            pass(self);
            let frame = self.loops.pop().expect("the loop this pass opened");
            exits.extend(frame.breaks);
            for state in frame.continues {
                self.state.join(state);
            }
            if !self.state.unreachable {
                after(self);
            }
            let nothing_new = before.covers(&self.state, names);
            let end = std::mem::replace(&mut self.state, before);
            self.state.join(end);
            if nothing_new {
                break;
            }
        }
        self.state.unreachable = true;
        for state in exits {
            self.state.join(state);
        }
    }

    /// `for (borrow x in xs) { … }`: the loop holds the list, and each pass
    /// names one element.
    fn for_(&mut self, binding: PatId, collection: ExprId, pass: ExprId) {
        let hold = self.pattern_hold(binding).unwrap_or(Hold::Look);
        if hold == Hold::Own {
            self.eval(collection, &Want::own(Taker::Loop));
            if self.may_have_drop(&self.type_of(collection)) {
                self.result.ends.loops.insert(collection);
            }
            return self.repeat(
                |checker| {
                    checker.may_exit();
                    checker.in_block(At::Expr(pass), |checker| {
                        checker.bind_new(binding);
                        checker.eval_body(pass, &Want::look())
                    });
                },
                |_| {},
            );
        }
        self.in_block(At::Expr(collection), |checker| {
            let change = hold == Hold::Mut || checker.is_stepped(collection);
            let value = checker.eval(collection, &Want::borrow(change));
            let sources = value.sources.clone();
            let mut list = checker.keep_unnamed(collection, value, &Borrower::Loop);
            list.path.enter_element();
            let elements = if sources.is_empty() {
                vec![Source {
                    path: list.path,
                    mutable: hold == Hold::Mut,
                }]
            } else {
                sources
            };
            checker.repeat(
                |checker| {
                    checker.may_exit();
                    checker.in_block(At::Expr(pass), |checker| {
                        for bound in checker.names_in(binding) {
                            let id = checker.declare_bound(&bound, bound.hold);
                            let to = Borrower::Name(bound.name.clone());
                            let loans = elements.iter().map(|source| Loan {
                                path: source.path.clone(),
                                mutable: source.mutable && bound.hold == Hold::Mut,
                                holder: Holder::Name(id),
                                to: to.clone(),
                            });
                            checker.state.loans.extend(loans);
                        }
                        checker.eval_body(pass, &Want::look())
                    });
                },
                |_| {},
            );
            Value::new()
        });
    }

    /// Whether a loop over `collection` changes it: each pass moves an iterator
    /// on, while a list or a map stays as it is.
    fn is_stepped(&self, collection: ExprId) -> bool {
        let is_iterator = |ty: &Ty| {
            matches!(
                self.unfold(ty),
                Ty::Class(..)
                    | Ty::Interface(..)
                    | Ty::TypeVar(_)
                    | Ty::AssociatedTypeProjection { .. }
            )
        };
        match self.unfold(&self.type_of(collection)) {
            Ty::Union(members) => members.iter().any(is_iterator),
            ty => is_iterator(&ty),
        }
    }

    /// The cleanup is checked where it is written, since the next line may
    /// already throw. From here on it needs every name it uses.
    fn defer(&mut self, body: ExprId) {
        let before = self.state.clone();
        let names = self.vars.len();
        let earlier = std::mem::take(&mut self.used);
        self.run_defer(body);
        self.state = before;
        let uses = self
            .used
            .drain()
            .filter(|name| (name.0 as usize) < names)
            .collect::<rustc_hash::FxHashSet<_>>();
        self.used.extend(earlier.iter().chain(&uses));
        if let Some(block) = self.blocks.last_mut() {
            block.push(Pending::Defer { body, uses });
        }
    }
}
