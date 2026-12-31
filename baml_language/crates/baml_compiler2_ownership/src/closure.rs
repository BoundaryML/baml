//! Closures: a view over the names they use.

use baml_base::Hold;
use baml_compiler2_ast::{BodyNode, Expr, ExprId, LambdaDef, LambdaKind};
use baml_compiler2_hir::{scope::FileScopeId, semantic_index::ExprMetadataScope};
use baml_type::{CallKind, Ty};
use rustc_hash::FxHashMap;

use crate::{
    Captured, Declared,
    check::{Checker, NameKey, Role, Signature, Source, Use, Value, Want},
    error::Problem,
    place::{NameId, Place, overlap},
    state::{Borrower, Loan, Loss, Taker},
};

/// A name in a closure's list, seen from inside.
struct Capture {
    hold: Hold,
    role: Role,
}

/// A place a closure's body uses, and where.
struct FreeUse<'db> {
    key: NameKey<'db>,
    place: Place,
    at: ExprId,
}

impl<'db> Checker<'db> {
    pub(crate) fn closure(&mut self, expr: ExprId, lambda: &LambdaDef, want: &Want) -> Value {
        let Some(scope) = self.closure_scope(expr) else {
            // It did not parse.
            return Value::new();
        };
        let mut captures: FxHashMap<NameKey<'db>, Capture> = FxHashMap::default();
        let mut sources = Vec::new();
        for listed in &lambda.captures {
            let Some((key, mut place)) = self.listed_place(expr, listed) else {
                continue;
            };
            let outside = place.path.root;
            if listed.hold == Hold::Own {
                if !listed.fields.is_empty() {
                    let name = listed.name.clone();
                    self.report(expr, Problem::CapturesAPart { name });
                }
                place.path.fields.clear();
                if self.copies(&self.var(outside).ty) {
                    self.access(&place, Use::Look, expr);
                } else if self.take(&place, Loss::Given(Taker::Closure), expr)
                    && self.may_have_drop(&self.var(outside).ty)
                {
                    self.note_captured(expr, key, Captured::Owned);
                }
                // A task runs once, so what it owns is all its own.
                let role = if lambda.kind == LambdaKind::Spawn {
                    Role::Local
                } else {
                    Role::CapturedOwn
                };
                // The type of the closure says whether it runs one time. If it may
                // run again, it keeps what it owns.
                let runs_once = lambda.kind == LambdaKind::Spawn
                    || matches!(
                        self.unfold(&self.type_of(expr)),
                        Ty::Function {
                            call: CallKind::Once,
                            ..
                        }
                    );
                let hold = if runs_once { Hold::Own } else { Hold::Look };
                captures.insert(key, Capture { hold, role });
                continue;
            }
            self.access(&place, Use::Change, expr);
            self.may_replace(&place);
            sources.push(Source {
                path: place.path.clone(),
                mutable: true,
            });
            let capture = captures.entry(key).or_insert(Capture {
                hold: Hold::Mut,
                role: Role::Captured {
                    may_change: Vec::new(),
                },
            });
            if let Role::Captured { may_change } = &mut capture.role {
                may_change.push(place.path.fields);
            }
        }
        let Some(body) = lambda.body else {
            return Value::new();
        };
        for free in self.free_uses(scope, body) {
            let id = free.place.path.root;
            if self.var(id).role == Role::Global {
                continue;
            }
            match captures.get(&free.key).map(|capture| &capture.role) {
                Some(Role::Captured { may_change }) => {
                    let fields = &free.place.path.fields;
                    if may_change.iter().any(|listed| fields.starts_with(listed)) {
                        continue;
                    }
                    if may_change.iter().any(|listed| overlap(listed, fields)) {
                        let place = free.place.written.clone();
                        self.report(free.at, Problem::UsesMoreThanListed { place });
                        continue;
                    }
                }
                Some(_) => continue,
                None => {}
            }
            self.access(&free.place, Use::Look, free.at);
            // A name that is copied is copied into the closure.
            if self.copies(&self.var(id).ty) {
                continue;
            }
            let source = Source {
                path: free.place.path,
                mutable: false,
            };
            if !sources.contains(&source) {
                sources.push(source);
            }
        }
        for key in self.captured_in(scope) {
            let copied = self.names.get(&key).is_some_and(|&id| {
                let is_mut = |capture: &Capture| capture.hold == Hold::Mut;
                self.copies(&self.var(id).ty) && !captures.get(&key).is_some_and(is_mut)
            });
            if copied {
                self.note_captured(expr, key, Captured::Copied);
            }
        }
        self.closure_body(scope, captures, lambda, &self.type_of(expr), body);
        if lambda.kind == LambdaKind::Spawn {
            self.lend_to_task(sources, expr);
            return Value::new();
        }
        let value = Value {
            sources,
            ..Value::new()
        };
        self.closure_wanted(value, want, expr)
    }

    pub(crate) fn note_captured(&mut self, closure: ExprId, key: NameKey<'db>, kept: Captured) {
        if let NameKey::Local(declared) = key {
            let captures = self.result.ends.captures.entry(closure).or_default();
            captures.insert(declared, kept);
        }
    }

    /// Nothing can own a closure that borrows.
    pub(crate) fn closure_wanted(&mut self, value: Value, want: &Want, expr: ExprId) -> Value {
        if want.is_own() && value.is_borrow() {
            self.report(expr, Problem::ClosureBorrows);
            return Value::new();
        }
        value
    }

    /// The body of a template's own tag: a closure that only looks.
    pub(crate) fn template_body(&mut self, template: ExprId, body: ExprId) {
        let Some(scope) = self.closure_scope(template) else {
            return;
        };
        for free in self.free_uses(scope, body) {
            self.access(&free.place, Use::Look, free.at);
        }
        self.apart(
            scope,
            FxHashMap::default(),
            Signature::default(),
            |checker| {
                checker.eval_body(body, &Want::look());
            },
        );
    }

    fn closure_body(
        &mut self,
        scope: FileScopeId,
        captures: FxHashMap<NameKey<'db>, Capture>,
        lambda: &LambdaDef,
        ty: &Ty,
        body: ExprId,
    ) {
        let (types, signature) = match self.unfold(ty) {
            Ty::Function {
                params, ret, lends, ..
            } => (
                params.into_vec(),
                Signature {
                    lends: lends.map(|lends| *lends),
                    params: Vec::new(),
                    returns_nothing: matches!(*ret, Ty::Null | Ty::Never),
                },
            ),
            _ => (Vec::new(), Signature::default()),
        };
        self.apart(scope, captures, signature, |checker| {
            for (index, param) in lambda.params.iter().enumerate() {
                let ty = types.get(index).map_or(Ty::Error, |param| param.ty.clone());
                let id = checker.declare(
                    NameKey::Local(Declared::Parameter(scope, index)),
                    param.name.clone(),
                    param.hold,
                    &ty,
                    Role::Parameter,
                );
                checker.signature.params.push(id);
            }
            checker.function_body(Some(body));
        });
    }

    /// Walks a closure's body in a world of its own: it runs later, and knows
    /// only what it captured.
    fn apart(
        &mut self,
        scope: FileScopeId,
        mut captures: FxHashMap<NameKey<'db>, Capture>,
        signature: Signature,
        walk: impl FnOnce(&mut Self),
    ) {
        let outside_scope = std::mem::replace(&mut self.scope, ExprMetadataScope::Body(scope));
        let outside_state = self.state.clone();
        self.state.loans.clear();
        self.state.unreachable = false;
        let blocks = std::mem::replace(&mut self.blocks, vec![Vec::new()]);
        let loops = std::mem::take(&mut self.loops);
        let task_scopes = std::mem::take(&mut self.task_scopes);
        let catches = std::mem::take(&mut self.catches);
        let frames = std::mem::take(&mut self.frames);
        let signature = std::mem::replace(&mut self.signature, signature);
        let after_lend = std::mem::replace(&mut self.after_lend, false);
        let names = self.names.clone();
        let captured: Vec<(NameKey<'db>, NameId)> = names
            .iter()
            .filter(|(key, _)| !matches!(key, NameKey::Global(_)))
            .map(|(&key, &id)| (key, id))
            .collect();
        for (key, id) in captured {
            let var = self.var(id).clone();
            let Capture { hold, role } = captures.remove(&key).unwrap_or(Capture {
                hold: Hold::Look,
                role: Role::Captured {
                    may_change: Vec::new(),
                },
            });
            let inside = self.declare_unkeyed(var.name, hold, &var.ty, role);
            let inside_var = self.var_mut(inside);
            inside_var.declared = var.declared;
            inside_var.stands_for_place = var.stands_for_place;
            self.names.insert(key, inside);
        }
        walk(self);
        self.names = names;
        self.after_lend = after_lend;
        self.signature = signature;
        self.frames = frames;
        self.catches = catches;
        self.task_scopes = task_scopes;
        self.loops = loops;
        self.blocks = blocks;
        self.state = outside_state;
        self.scope = outside_scope;
    }

    /// What an entry of a capture list names.
    fn listed_place(
        &mut self,
        closure: ExprId,
        listed: &baml_compiler2_ast::CaptureDef,
    ) -> Option<(NameKey<'db>, Place)> {
        let key = self.visible(closure, listed.span.start(), &listed.name)?;
        let id = *self.names.get(&key)?;
        self.used.insert(id);
        let mut place = self.place_of(id);
        for field in &listed.fields {
            let (mutable, ty) = self.field_of(&place.ty, field);
            place.enter_field(field, mutable, ty);
        }
        Some((key, place))
    }

    /// Every place outside the closure that its body uses, closures inside it
    /// included.
    fn free_uses(&mut self, scope: FileScopeId, body: ExprId) -> Vec<FreeUse<'db>> {
        let outside: FxHashMap<NameId, NameKey<'db>> = self
            .captured_in(scope)
            .into_iter()
            .filter_map(|key| Some((*self.names.get(&key)?, key)))
            .collect();
        let mut uses = Vec::new();
        let scope = std::mem::replace(&mut self.scope, ExprMetadataScope::Body(scope));
        self.collect_uses(BodyNode::Expr(body), &outside, &mut uses);
        self.scope = scope;
        uses
    }

    fn collect_uses(
        &mut self,
        node: BodyNode,
        outside: &FxHashMap<NameId, NameKey<'db>>,
        uses: &mut Vec<FreeUse<'db>>,
    ) {
        let body = self.body;
        let mut children = Vec::new();
        match node {
            BodyNode::Stmt(stmt) => body.stmt_children(stmt, &mut children),
            BodyNode::Expr(expr) => {
                match &body.exprs[expr] {
                    // Its places are found in its own scope.
                    Expr::Lambda(lambda) => {
                        let (Some(scope), Some(inner)) = (self.closure_scope(expr), lambda.body)
                        else {
                            return;
                        };
                        let scope =
                            std::mem::replace(&mut self.scope, ExprMetadataScope::Body(scope));
                        self.collect_uses(BodyNode::Expr(inner), outside, uses);
                        self.scope = scope;
                        return;
                    }
                    Expr::Path(segments) => {
                        let place = self
                            .place(expr)
                            .or_else(|| self.receiver_place(expr, segments));
                        if let Some(place) = place
                            && let Some(&key) = outside.get(&place.path.root)
                        {
                            uses.push(FreeUse {
                                key,
                                place,
                                at: expr,
                            });
                        }
                        return;
                    }
                    _ => {}
                }
                if let Some(place) = self.place(expr) {
                    if let Some(&key) = outside.get(&place.path.root) {
                        uses.push(FreeUse {
                            key,
                            place,
                            at: expr,
                        });
                    }
                    self.collect_indexes(expr, outside, uses);
                    return;
                }
                body.expr_children(expr, &mut children);
            }
        }
        for child in children {
            self.collect_uses(child, outside, uses);
        }
    }

    /// What is used inside the `[ ]` of a place.
    fn collect_indexes(
        &mut self,
        expr: ExprId,
        outside: &FxHashMap<NameId, NameKey<'db>>,
        uses: &mut Vec<FreeUse<'db>>,
    ) {
        match &self.body.exprs[expr] {
            Expr::MemberAccess { base, .. }
            | Expr::OptionalMemberAccess { base, .. }
            | Expr::Upcast { base, .. }
            | Expr::OptionalChain { expr: base } => self.collect_indexes(*base, outside, uses),
            Expr::Index { base, index } | Expr::OptionalIndex { base, index } => {
                let (base, index) = (*base, *index);
                self.collect_indexes(base, outside, uses);
                self.collect_uses(BodyNode::Expr(index), outside, uses);
            }
            _ => {}
        }
    }

    /// A task keeps what it borrows until its `scope` ends.
    fn lend_to_task(&mut self, sources: Vec<Source>, spawn: ExprId) {
        let Some(tasks) = self.task_scopes.last().copied() else {
            return self.report(spawn, Problem::SpawnWithoutScope);
        };
        for source in sources {
            let var = self.var(source.path.root);
            if var.depth >= tasks.depth {
                let name = var.name.clone();
                self.report(spawn, Problem::EndsBeforeTask { name });
                continue;
            }
            self.state.add_loans([Loan {
                path: source.path,
                mutable: source.mutable,
                holder: tasks.holder,
                to: Borrower::Task,
            }]);
        }
    }
}
