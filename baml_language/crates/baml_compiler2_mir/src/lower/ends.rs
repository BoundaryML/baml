//! Where a value ends because its owner does: `drop` runs for everything in it.
//!
//! The check says who owns what ([`Ends`]). An owner that is a name has its
//! value where the name is. A value nobody named is noted in a local of its own
//! once it is made, so that whichever way its statement is left, what was made
//! by then ends.
//!
//! [`Ends`]: baml_compiler2_ownership::Ends

use baml_base::LangPackage;
use baml_compiler2_hir::{file_semantic_index, semantic_index::BindingKind};
use baml_compiler2_ownership::{At, Captured, Declared, Ended};

use super::{
    Armed, AstAssignOp, AstExpr, AstExprId, AstPatId, AstStmtId, BindingId, BlockId, CellId,
    Cleanup, Constant, DefinitionSite, Ending, Landing, Local, Lowered, LoweringContext, Name,
    Operand, Place, RuntimeTy, Rvalue, loan::Loan,
};

/// Something that ends when its block or its statement does.
#[derive(Clone)]
pub(super) enum Owner {
    Name {
        /// `None` for a value `drop x;` took from its name.
        declared: Option<Declared>,
        place: Place,
        /// Whether it still has its value, when some path gives it away.
        owns: Option<Local>,
    },
    /// What `made` made: the value, or `null` before it is made and after
    /// someone took it.
    Made { made: AstExprId, value: Local },
    /// What a call lent: its end does what waits for that.
    Loan(Loan),
    /// The object whose `drop` ran.
    Last(Place),
    /// What a loop that took `passes` elements of `collection` didn't take.
    Rest { collection: Local, passes: Local },
    /// The errors whose own cleanup threw the caught one, unless it is thrown
    /// on.
    Lost { context: Local, ends: Local },
    /// A value on its way out of the block, or `null`. It ends when a cleanup
    /// of the block fails.
    Passing(Local),
    /// The argument in `param`, while it `waits` for the defaults of the
    /// parameters before it.
    Argument { param: Local, waits: Local },
}

impl LoweringContext<'_, '_> {
    /// Lowers something that ends what is made in it and nobody owns.
    pub(super) fn in_frame<R>(
        &mut self,
        at: At,
        lower: impl FnOnce(&mut Self) -> Lowered<R>,
    ) -> Lowered<R> {
        let Some(made) = self.ownership.ends.frames.get(&at) else {
            return lower(self);
        };
        self.with_endings(|this| {
            for &made in made {
                this.arm_made(made)?;
            }
            lower(this)
        })
    }

    /// Lowers the call `expr`, whose value goes to `dest`. A loan that is only
    /// copied is over by then.
    pub(super) fn copy_loan(
        &mut self,
        expr: AstExprId,
        dest: Place,
        lower: impl FnOnce(&mut Self, Place) -> Lowered<()>,
    ) -> Lowered<()> {
        if !self.ownership.ends.copied.contains(&expr) {
            return lower(self, dest);
        }
        let value = Place::local(self.checked_temp(self.expr_ty(expr)?));
        self.with_endings(|this| {
            this.arm_made(expr)?;
            lower(this, value.clone())
        })?;
        if !self.builder.is_current_terminated() {
            self.assign_operand(dest, Operand::Copy(value));
        }
        Ok(())
    }

    fn arm_made(&mut self, made: AstExprId) -> Lowered<()> {
        // A name in a block may have it that hands it to one outside.
        if self.value_made_by(made).is_some() {
            return Ok(());
        }
        let value = self.checked_temp(self.nullable(self.expr_ty(made)?));
        self.assign_constant(Place::local(value), Constant::Null);
        if self.ownership.ends.loans.contains(&made) {
            self.arm_loan(made, value);
            return Ok(());
        }
        self.arm(Ending::Owner(Owner::Made { made, value }));
        Ok(())
    }

    fn owners(&self) -> impl Iterator<Item = &Owner> {
        let endings = self.state.defer_stack.iter().rev();
        endings.filter_map(|cleanup| match cleanup {
            Cleanup::Armed(armed) => match &armed.ending {
                Ending::Owner(owner) => Some(owner),
                Ending::Defer(_) | Ending::PutBack(_) => None,
            },
            Cleanup::Scope(_) => None,
        })
    }

    pub(super) fn value_made_by(&self, expr: AstExprId) -> Option<Local> {
        match self.owner_of_made(expr)? {
            Owner::Made { value, .. } | Owner::Loan(Loan { value, .. }) => Some(*value),
            _ => None,
        }
    }

    /// `expr` has its value, which is in `value`.
    pub(super) fn note_made(&mut self, expr: AstExprId, value: Operand) {
        if self.builder.is_current_terminated() {
            return;
        }
        if let Some(made) = self.value_made_by(expr) {
            self.assign_operand(Place::local(made), value);
        }
        if let Some(&owner) = self.ownership.ends.gives.get(&expr) {
            self.no_longer_owns(owner);
        }
    }

    /// Whether what `expr` makes, or takes from a name, has to be noted.
    pub(super) fn is_noted(&self, expr: AstExprId) -> bool {
        self.ownership.ends.gives.contains_key(&expr) || self.value_made_by(expr).is_some()
    }

    fn no_longer_owns(&mut self, name: Declared) {
        let owns = self.owners().find_map(|owner| match owner {
            Owner::Name { declared, owns, .. } if *declared == Some(name) => *owns,
            _ => None,
        });
        if let Some(owns) = owns {
            self.assign_constant(Place::local(owns), Constant::Bool(false));
        }
    }

    fn owner_of_made(&self, expr: AstExprId) -> Option<&Owner> {
        self.owners().find(|owner| match owner {
            Owner::Made { made, .. } | Owner::Loan(Loan { call: made, .. }) => *made == expr,
            _ => false,
        })
    }

    fn nobody_ends(&mut self, made: AstExprId) {
        if let Some(&(Owner::Made { value: waits, .. } | Owner::Loan(Loan { end: waits, .. }))) =
            self.owner_of_made(made)
        {
            self.assign_constant(Place::local(waits), Constant::Null);
        }
    }

    /// The call or the literal has its `parts`: it ends them now.
    pub(super) fn hand_over(&mut self, parts: impl IntoIterator<Item = AstExprId>) {
        if self.builder.is_current_terminated() {
            return;
        }
        for part in parts {
            if self.ownership.ends.parts.contains(&part) {
                self.nobody_ends(part);
            }
        }
    }

    /// The call is about to run: it has its arguments, and what it is called
    /// on.
    pub(super) fn hand_over_to_call(&mut self, call: AstExprId, args: &[AstExprId]) {
        if self.ownership.ends.parts.is_empty() {
            return;
        }
        let callee = match &self.body.exprs[call] {
            AstExpr::Call { callee, .. } | AstExpr::OptionalCall { callee, .. } => Some(*callee),
            _ => None,
        };
        let base = callee.and_then(|callee| match &self.body.exprs[callee] {
            AstExpr::MemberAccess { base, .. } | AstExpr::OptionalMemberAccess { base, .. } => {
                Some(*base)
            }
            _ => None,
        });
        self.hand_over(args.iter().copied().chain(callee).chain(base));
    }

    /// `x.m()` where `m` takes `own self`: the call has `x`.
    pub(super) fn take_receiver(&mut self, callee: AstExprId) {
        let Some(&name) = self.ownership.ends.gives.get(&callee) else {
            return;
        };
        let place = self.owners().find_map(|owner| match owner {
            Owner::Name {
                declared, place, ..
            } if *declared == Some(name) => Some(place.clone()),
            _ => None,
        });
        if let Some(place) = place {
            self.note_made(callee, Operand::Copy(place));
        }
    }

    /// Before a statement gives the names in `pattern` a value: what they
    /// borrow and nobody owns ends with them.
    pub(super) fn arm_held(&mut self, pattern: AstPatId) -> Lowered<()> {
        if self.ownership.ends.held.is_empty() {
            return Ok(());
        }
        let mut names = Vec::new();
        self.collect_pattern_bindings(pattern, &mut names);
        for (_, bound) in names {
            let held = self.ownership.ends.held.get(&Declared::Pattern(bound));
            for &made in held.into_iter().flatten().rev() {
                self.arm_made(made)?;
            }
        }
        Ok(())
    }

    /// The names in `pattern` have their values from `scrutinee`: from here on
    /// they end with the block. What the pattern left ends now.
    pub(super) fn arm_names(
        &mut self,
        pattern: AstPatId,
        site: DefinitionSite,
        scrutinee: Local,
    ) -> Lowered<()> {
        if let Some(taken) = self.ownership.ends.takes.get(&pattern) {
            self.no_longer_has(taken);
        }
        let armed = self.state.defer_stack.len();
        self.arm_owners(pattern, site)?;
        if self.ownership.ends.apart.contains(&pattern) {
            let taken = self.state.defer_stack[armed..].iter();
            let taken = taken.filter_map(|cleanup| match cleanup {
                Cleanup::Armed(Armed {
                    ending: Ending::Owner(Owner::Name { place, .. }),
                    ..
                }) => Some(place.clone()),
                _ => None,
            });
            let taken = taken.collect();
            self.end_left(Place::local(scrutinee), taken);
        }
        Ok(())
    }

    pub(super) fn arm_owners(&mut self, pattern: AstPatId, site: DefinitionSite) -> Lowered<()> {
        if self.ownership.ends.owners.is_empty() {
            return Ok(());
        }
        let mut names = Vec::new();
        self.collect_pattern_bindings(pattern, &mut names);
        for (name, bound) in names {
            let declared = Declared::Pattern(bound);
            if !self.ownership.ends.owners.contains(&declared) {
                continue;
            }
            let binding = self.binding_id_for_pattern_site_name(pattern, site, &name);
            let Some(place) = binding.and_then(|binding| self.binding_place(binding)) else {
                return Err(self.internal_error_here(&format!("`{name}` owns a value nowhere")));
            };
            self.arm_owner(declared, place);
        }
        Ok(())
    }

    /// The error a `catch` got ends with its arm, after those it took the place
    /// of.
    pub(super) fn arm_error(
        &mut self,
        pattern: AstPatId,
        error: Local,
        context: Local,
    ) -> Lowered<()> {
        self.arm_caught(pattern, error)?;
        if self.ownership.ends.lost_errors {
            let ends = self.true_flag();
            self.arm(Ending::Owner(Owner::Lost { context, ends }));
        }
        Ok(())
    }

    /// The error with `context` is thrown on, and what it took the place of
    /// with it.
    pub(super) fn throws_on(&mut self, context: Local) {
        let ends = self.owners().find_map(|owner| match owner {
            Owner::Lost { context: of, ends } if *of == context => Some(*ends),
            _ => None,
        });
        if let Some(ends) = ends {
            self.assign_constant(Place::local(ends), Constant::Bool(false));
        }
    }

    fn arm_caught(&mut self, pattern: AstPatId, error: Local) -> Lowered<()> {
        let declared = Declared::Pattern(pattern);
        if self.body.patterns[pattern]
            .binding_name(&self.body.patterns)
            .is_some()
        {
            return self.arm_owners(pattern, DefinitionSite::CatchBinding(pattern));
        }
        if self.ownership.ends.owners.contains(&declared) {
            self.arm_owner(declared, Place::local(error));
        }
        Ok(())
    }

    fn arm_owner(&mut self, declared: Declared, place: Place) {
        if self.builder.is_current_terminated() {
            return;
        }
        let is_given = self.ownership.ends.given.contains(&declared);
        let owns = is_given.then(|| self.true_flag());
        self.arm(Ending::Owner(Owner::Name {
            declared: Some(declared),
            place,
            owns,
        }));
    }

    /// A parameter that owns its value ends with the body, and so does what is in
    /// the `last self` of a `drop`.
    pub(super) fn arm_parameter(&mut self, index: usize) {
        let binding = BindingId::parameter(self.state.current_scope, index);
        let declared = Declared::Parameter(binding.scope, index);
        let Some(place) = self.binding_place(binding) else {
            return;
        };
        if self.ownership.ends.owners.contains(&declared) {
            self.arm_owner(declared, place);
        } else if self.ownership.ends.last == Some(declared) {
            self.arm(Ending::Owner(Owner::Last(place)));
        }
    }

    fn no_longer_has(&mut self, ended: &Ended) {
        if let Some(owner) = ended.owner {
            self.no_longer_owns(owner);
        }
        for &made in &ended.made {
            self.nobody_ends(made);
        }
    }

    /// How the closure at `closure` has the value of `binding`, when that is
    /// one of its own.
    fn captured(&self, closure: AstExprId, binding: BindingId) -> Option<(Declared, Captured)> {
        let captures = self.ownership.ends.captures.get(&closure)?;
        let declared = match binding.kind {
            BindingKind::Parameter(index) => Declared::Parameter(binding.scope, index),
            BindingKind::Local(_) => {
                let index = file_semantic_index(self.db, self.file);
                Declared::Pattern(index.local_binding(binding)?.bind_pattern)
            }
        };
        Some((declared, *captures.get(&declared)?))
    }

    /// The type of a `baml.sys._Owned` for a `ty`.
    fn owned_type(&self, ty: RuntimeTy) -> RuntimeTy {
        RuntimeTy::Class(self.baml_decl("sys", "_Owned"), Box::new([ty]))
    }

    /// A cell with a new `baml.sys._Owned` for `value`.
    pub(super) fn make_owned(&mut self, value: Operand, ty: RuntimeTy) -> Local {
        let class = self.lang_class(LangPackage::Baml, &["sys"], "_Owned");
        let element = self.ty_to_template(ty.as_ty(), &self.enclosing_generic_params());
        let kind = self.class_aggregate(class, vec![element]);
        let cell = self.declare_captured_local(None, self.owned_type(ty));
        let fields = vec![value, Operand::Constant(Constant::Bool(false))];
        self.builder
            .assign(self.value_place(cell), Rvalue::Aggregate { kind, fields });
        cell
    }

    /// Whether the value in capture `index`, a `baml.sys._Owned`, was taken out.
    pub(super) fn taken_from(index: usize) -> Place {
        Place::Field {
            base: Box::new(Place::Deref(CellId::Capture(index))),
            field: 1,
        }
    }

    /// The cell that the closure at `closure` gets for `binding`, when it isn't
    /// the one of the name itself. What it owns is in a `baml.sys._Owned`
    /// there, which tells it from what it borrows.
    pub(super) fn capture_value(
        &mut self,
        closure: AstExprId,
        binding: BindingId,
    ) -> Lowered<Option<Local>> {
        let Some((declared, kept)) = self.captured(closure, binding) else {
            return Ok(None);
        };
        let (Some(place), Some(ty)) = (
            self.binding_place(binding),
            self.binding_types.get(&binding).cloned(),
        ) else {
            return Err(self.internal_error("a closure captures a name without a value", closure));
        };
        let cell = match kept {
            Captured::Copied => {
                let cell = self.declare_captured_local(None, ty);
                self.assign_operand(self.value_place(cell), Operand::Copy(place));
                cell
            }
            Captured::Owned => {
                let cell = self.make_owned(Operand::Copy(place), ty);
                self.no_longer_owns(declared);
                cell
            }
        };
        Ok(Some(cell))
    }

    /// Before the body of a closure: names what it owns. One that runs `once`
    /// ends that itself, or gives it away. Any other keeps it for the next
    /// call.
    pub(super) fn open_captures(
        &mut self,
        closure: AstExprId,
        captures: &[(Name, BindingId)],
        once: bool,
    ) {
        for (index, (name, binding)) in captures.iter().enumerate() {
            let Some((declared, Captured::Owned)) = self.captured(closure, *binding) else {
                continue;
            };
            let Some(ty) = self.binding_types.get(binding).cloned() else {
                continue;
            };
            let holder = self
                .interner
                .intern_runtime_ty(&self.owned_type(ty.clone()));
            self.builder.declare_capture(index, Some(holder));
            let held = Self::value_in_place(Place::Deref(CellId::Capture(index)));
            let value = self.declare_value(*binding, name, ty);
            let value = self.value_place(value);
            self.assign_operand(value.clone(), Operand::Copy(held));
            if once {
                self.assign_constant(Self::taken_from(index), Constant::Bool(true));
                self.arm_owner(declared, value);
            }
        }
    }

    /// Notes the body of a task that owns something: it ends with the `scope`
    /// when the task is cancelled before it starts.
    pub(super) fn keep_task_body(&mut self, closure: AstExprId, body: &Place) {
        let owns = self.ownership.ends.captures.get(&closure);
        if !owns.is_some_and(|kept| kept.values().any(|&kept| kept == Captured::Owned)) {
            return;
        }
        let bodies = self.state.defer_stack.iter().rev().find_map(|cleanup| {
            let Cleanup::Scope(scope) = cleanup else {
                return None;
            };
            scope.bodies
        });
        if let Some(bodies) = bodies {
            self.push_to_list(bodies, body);
        }
    }

    /// A list for the bodies of the tasks of a `scope`, when some task may own
    /// something.
    pub(super) fn list_for_bodies(&mut self) -> Option<Local> {
        let captures = &self.ownership.ends.captures;
        let mut kept = captures.values().flat_map(|kept| kept.values());
        kept.any(|&kept| kept == Captured::Owned).then(|| {
            let bodies = self.temp(RuntimeTy::List(Box::new(RuntimeTy::Unknown)));
            let element = crate::TyTemplate::from(crate::RealizedTy::unknown());
            self.builder
                .assign(Place::local(bodies), Rvalue::Array(element, Vec::new()));
            bodies
        })
    }

    /// `drop x;` for what `x` owns, or keeps alive.
    pub(super) fn drop_owned(&mut self, name: AstExprId) -> Lowered<()> {
        let Some(ended) = self.ownership.ends.drops.get(&name) else {
            return Ok(());
        };
        let owned = self.owners().find(|owner| {
            matches!(owner, Owner::Name { declared, .. }
                if declared.is_some() && *declared == ended.owner)
        });
        let made = ended
            .made
            .iter()
            .filter_map(|&made| self.owner_of_made(made));
        let owners: Vec<Owner> = owned.into_iter().chain(made).cloned().collect();
        // What ends one of them doesn't end it again when it fails.
        let mut dropped = Vec::new();
        for owner in owners {
            let place = match owner {
                Owner::Name { place, .. } => place,
                Owner::Made { value, .. } => Place::local(value),
                Owner::Loan(loan) => {
                    dropped.push(Owner::Loan(self.taken_loan(loan)));
                    continue;
                }
                _ => return Err(self.internal_error("an owner of another kind ends early", name)),
            };
            let ty = crate::dispatch::place_ty(self.interner, self.builder.declared(), &place);
            let value = self.copied_out(place, ty.unwrap_or(RuntimeTy::Unknown));
            dropped.push(Owner::Name {
                declared: None,
                place: Place::local(value),
                owns: None,
            });
        }
        self.no_longer_has(ended);
        self.end_all(&dropped)
    }

    /// Ends each of `owners`, in order, whichever way the one before ends.
    fn end_all(&mut self, owners: &[Owner]) -> Lowered<()> {
        let Some((first, rest)) = owners.split_first() else {
            return Ok(());
        };
        self.with_endings(|this| {
            for owner in rest.iter().rev() {
                this.arm(Ending::Owner(owner.clone()));
            }
            this.lower_end(first, false)
        })
    }

    /// The rest of a loop's `collection`, when the loop owns it. Returns how
    /// many elements were taken.
    pub(super) fn arm_rest(&mut self, collection: AstExprId, value: Local) -> Option<Local> {
        self.ownership.ends.loops.contains(&collection).then(|| {
            let passes = self.temp(RuntimeTy::Int);
            self.assign_constant(Place::local(passes), Constant::Int(0));
            self.arm(Ending::Owner(Owner::Rest {
                collection: value,
                passes,
            }));
            passes
        })
    }

    /// A cleanup runs because of the error in `lost`. When it fails, that error
    /// ends where the new one is caught: notes it, and throws the new one on.
    pub(super) fn lower_cleanup_of_error(
        &mut self,
        lost: Landing,
        cleanup: impl FnOnce(&mut Self) -> Lowered<()>,
    ) -> Lowered<()> {
        if !self.ownership.ends.lost_errors {
            return cleanup(self);
        }
        let error_local = self.declare_local(None, RuntimeTy::Unknown);
        let context_ty = self.error_context_ty();
        let new = Landing {
            error_local,
            context_local: self.declare_local(None, context_ty),
        };
        let pad = self.builder.create_handler_block(new);
        let unwind = self.builder.unwind();
        self.builder.transition_unwind(Some(pad));
        cleanup(self)?;
        self.builder.transition_unwind(unwind);
        let out_of_line = self.builder.begin_out_of_line(pad, unwind, Some(pad));
        let contexts = [new, lost].map(|landing| Place::local(landing.context_local));
        self.call_end("_lose", contexts.to_vec());
        self.builder
            .rethrow(Operand::copy_local(error_local), new.context_local);
        self.builder.end_out_of_line(out_of_line);
        Ok(())
    }

    /// Before the first cleanup of a block that a value may leave.
    pub(super) fn arm_passing(&mut self) {
        if self.ownership.ends.passing.is_empty() {
            return;
        }
        let value = self.checked_temp(RuntimeTy::Unknown);
        self.assign_constant(Place::local(value), Constant::Null);
        self.arm(Ending::Owner(Owner::Passing(value)));
    }

    /// The task waits for the result of `future`: that ends when nobody gets it.
    pub(super) fn arm_awaited(&mut self, expr: AstExprId, future: Local) {
        if self.ownership.ends.awaited.contains(&expr) && !self.builder.is_current_terminated() {
            let value = self.checked_temp(RuntimeTy::Unknown);
            let future = self.value_at(Place::local(future), RuntimeTy::Unknown);
            self.assign_operand(Place::local(value), Operand::Copy(future));
            self.arm(Ending::Owner(Owner::Passing(value)));
        }
    }

    /// The arguments that were passed for the parameters `with_default` have no
    /// name until the defaults before them ran: each ends when one of those
    /// fails. Gives the parameters, each with whether its argument still waits.
    pub(super) fn arm_arguments(&mut self, with_default: &[usize]) -> Vec<(usize, Local)> {
        let scope = self.state.current_scope;
        let mut waiting = Vec::new();
        for &index in with_default.iter().skip(1) {
            let declared = Declared::Parameter(scope, index);
            if !self.ownership.ends.owners.contains(&declared) {
                continue;
            }
            let param = self.state.binding_locals[&BindingId::parameter(scope, index)];
            let is_omitted = self.is_omitted(param);
            let waits = self.temp(RuntimeTy::Bool);
            self.builder.assign(
                Place::local(waits),
                Rvalue::UnaryOp {
                    op: crate::UnaryOp::Not,
                    operand: Operand::copy_local(is_omitted),
                },
            );
            self.arm(Ending::Owner(Owner::Argument { param, waits }));
            waiting.push((index, waits));
        }
        waiting
    }

    /// `expr` has its value, which leaves the blocks armed since `depth`.
    pub(super) fn note_passing(&mut self, expr: AstExprId, value: &Place, depth: usize) {
        if !self.ownership.ends.passing.contains(&expr) || self.builder.is_current_terminated() {
            return;
        }
        let left = self.state.defer_stack[depth..].iter();
        let left: Vec<Local> = left
            .filter_map(|cleanup| match cleanup {
                Cleanup::Armed(Armed {
                    ending: Ending::Owner(Owner::Passing(value)),
                    ..
                }) => Some(*value),
                _ => None,
            })
            .collect();
        for passing in left {
            let value = self.value_at(value.clone(), RuntimeTy::Unknown);
            self.assign_operand(Place::local(passing), Operand::Copy(value));
        }
    }

    /// Ends `owner`. `fails`: the block is left because of an error.
    pub(super) fn lower_end(&mut self, owner: &Owner, fails: bool) -> Lowered<()> {
        match owner {
            Owner::Name { place, owns, .. } => match *owns {
                None => self.end_value(place.clone()),
                Some(owns) => self.end_if(owns, |this| this.end_value(place.clone())),
            },
            Owner::Made { value, .. } => self.end_unless_null(*value),
            Owner::Loan(loan) => return self.lower_loan_end(loan),
            Owner::Passing(value) if fails => self.end_unless_null(*value),
            // The cleanups before it are done.
            Owner::Passing(value) => self.assign_constant(Place::local(*value), Constant::Null),
            Owner::Argument { param, waits } if fails => self.end_if(*waits, |this| {
                let argument = Place::local(this.temp(this.local_decl_ty(*param)));
                this.builder
                    .assign(argument.clone(), Rvalue::Take(Place::local(*param)));
                this.end_value(argument);
            }),
            // Every argument got its turn.
            Owner::Argument { .. } => {}
            Owner::Last(object) => self.call_end("_end_inside", vec![object.clone()]),
            Owner::Rest { collection, passes } => {
                let args = [collection, passes].map(|arg| Place::local(*arg));
                self.call_end("_end_rest", args.to_vec());
            }
            Owner::Lost { context, ends } => self.end_if(*ends, |this| {
                this.call_end("_end_lost", vec![Place::local(*context)]);
            }),
        }
        Ok(())
    }

    fn end_if(&mut self, owns: Local, end: impl FnOnce(&mut Self)) {
        let ends = self.builder.create_block();
        let done = self.builder.create_block();
        self.builder.branch(Operand::copy_local(owns), ends, done);
        self.end_between(ends, done, end);
    }

    fn end_unless_null(&mut self, value: Local) {
        let ends = self.builder.create_block();
        let done = self.builder.create_block();
        self.emit_null_test(value, done, ends);
        self.end_between(ends, done, |this| this.end_value(Place::local(value)));
    }

    fn end_between(&mut self, ends: BlockId, done: BlockId, end: impl FnOnce(&mut Self)) {
        self.builder.set_current_block(ends);
        end(self);
        self.builder.goto(done);
        self.builder.set_current_block(done);
    }

    pub(super) fn end_value(&mut self, value: Place) {
        self.call_end("_end", vec![value]);
    }

    /// A pattern that needs `value` to be something else has an `else`.
    pub(super) fn end_unfit(&mut self, pattern: AstPatId, value: Local) {
        if self.ownership.ends.unfit.contains(&pattern) {
            self.end_value(Place::local(value));
        }
    }

    /// `value` was taken apart, and what is in `taken` has another owner.
    pub(super) fn end_left(&mut self, value: Place, taken: Vec<Place>) {
        if self.builder.is_current_terminated() {
            return;
        }
        let taken: Vec<Operand> = taken
            .into_iter()
            .map(|place| Operand::Copy(self.value_at(place, RuntimeTy::Unknown)))
            .collect();
        let list = self.temp(RuntimeTy::List(Box::new(RuntimeTy::Unknown)));
        let element = crate::TyTemplate::from(crate::RealizedTy::unknown());
        self.builder
            .assign(Place::local(list), Rvalue::Array(element, taken));
        self.call_end("_end_left", vec![value, Place::local(list)]);
    }

    /// Like a `defer`, a cancel doesn't interrupt it.
    pub(super) fn call_end(&mut self, function: &str, args: Vec<Place>) {
        self.shielded(|this| {
            let args = args.into_iter().map(Operand::Copy).collect();
            let ignored = Place::local(this.temp(RuntimeTy::Null));
            this.call_sys(function, args, ignored);
        });
    }

    /// `result = baml.sys.<function>(args)`
    pub(super) fn call_sys(&mut self, function: &str, args: Vec<Operand>, result: Place) {
        let function = self.lang_function(LangPackage::Baml, &["sys"], function);
        let callee = Operand::Constant(Constant::Function(self.interner.intern_func(function)));
        let resume = self.builder.create_block();
        self.builder.call(callee, args, result, resume);
        self.builder.set_current_block(resume);
    }
}

/// Assignments.
impl LoweringContext<'_, '_> {
    /// `target = value`, which ends what was in `target`. Nobody can look at
    /// `target` before the old value's `drop` is done, so the new one may be in
    /// it by then.
    pub(super) fn lower_replace(&mut self, target: AstExprId, value: AstExprId) -> Lowered<()> {
        let origin = self.origin_of(target)?;
        let new = self.lower_to_operand(value)?;
        if self.builder.is_current_terminated() {
            return Ok(());
        }
        let ty = self.expr_ty(target)?;
        let old = self.replace_in(&origin, ty, new)?;
        self.hand_over([value]);
        self.end_value(Place::local(old));
        Ok(())
    }

    /// `target op= value` where the operator makes a new object.
    pub(super) fn lower_replace_op(
        &mut self,
        target: AstExprId,
        op: AstAssignOp,
        value: AstExprId,
    ) -> Lowered<()> {
        let origin = self.origin_of(target)?;
        let old = self.read_from(&origin, target)?;
        let ty = self.expr_ty(target)?;
        let new = Place::local(self.checked_temp(ty.clone()));
        self.assign_operand(new.clone(), old);
        self.emit_assign_op(new.clone(), target, op, value)?;
        if self.builder.is_current_terminated() {
            return Ok(());
        }
        let old = self.replace_in(&origin, ty, Operand::Copy(new))?;
        self.end_value(Place::local(old));
        Ok(())
    }

    pub(super) fn is_replaced(&self, stmt: AstStmtId) -> bool {
        self.ownership.ends.replaces.contains(&stmt)
    }
}
