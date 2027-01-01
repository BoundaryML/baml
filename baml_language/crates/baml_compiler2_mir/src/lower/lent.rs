//! What is lent for change: `borrow mut x = place`, `f(mut place)` and
//! `View { field: mut place }`.
//!
//! Whoever borrows a place holds a copy of what is in it. When the borrow ends,
//! whichever way, the copy is put back, so what was assigned to the borrow is
//! assigned to the place. Nobody can tell the difference: the place can't be
//! used while it is lent.

use baml_compiler2_ownership::{Declared, LentTo};
use baml_type::Ty;
use rustc_hash::FxHashSet;

use super::{
    Armed, AstExpr, AstExprId, AstPatId, AstPattern, BinOp, BlockId, CellId, Cleanup, Constant,
    Ending, IndexAccess, IndexKind, Local, Lowered, LoweringContext, Name, Operand, OperandKind,
    Place, RuntimeTy, Rvalue, Tir2Ty, VirtualFieldTarget,
};

/// Where a value lent for change goes back to. What leads there was read when
/// it was lent, so it is the same place whatever happens to the names in it.
#[derive(Clone)]
pub(super) enum Origin {
    Place(Place),
    InterfaceField(VirtualFieldTarget),
}

/// An origin, and the blocks to go through for the value to be from there.
#[derive(Clone)]
pub(super) struct Source {
    origin: Origin,
    blocks: Vec<BlockId>,
    /// Where the borrowed expression begins, which is before what borrows it
    /// when that is an arm of a `match`.
    entry: Option<BlockId>,
}

/// Where a value may have come from: `if (q) { a } else { b }` is one of two.
pub(super) type Origins = Vec<Source>;

/// Something lent for change that is put back once its borrow ends.
pub(super) struct Lent {
    /// Where the borrow keeps it.
    from: Place,
    source: Source,
    /// The name that borrows it, when it has one of its own.
    name: Option<BorrowName>,
    /// The argument that lends it.
    argument: Option<AstExprId>,
}

#[derive(Clone)]
pub(super) struct BorrowName {
    declared: Declared,
    place: Place,
    /// A `drop` may end it before its block does.
    is_dropped: bool,
}

/// Where a construct that lends things begins.
#[derive(Clone, Copy)]
pub(super) struct LentStart {
    count: usize,
    entry: BlockId,
}

/// The end of one borrow.
#[derive(Clone)]
pub(super) struct PutBack {
    from: Place,
    origin: Origin,
    /// What the `drop` of the borrow names.
    name: Option<Place>,
    to: Option<LentTo>,
    /// Whether it is lent, where that depends on the path taken: all of them
    /// have to be true.
    held: Vec<Local>,
    guards: Vec<Guard>,
}

/// A local that `from` or `origin` reads and that only some paths set: `kept`
/// has its value or `null`.
#[derive(Clone)]
struct Guard {
    kept: Local,
    local: Local,
}

/// The expressions that give a borrow its value and name a place.
#[derive(Default)]
pub(super) struct Tails {
    exprs: FxHashSet<AstExprId>,
    entry: Option<BlockId>,
    /// The origins of those lowered so far.
    origins: Origins,
    /// The first local declared inside the borrowed expression.
    first_local: usize,
}

impl Tails {
    pub(super) fn lends(&self, expr: AstExprId) -> bool {
        self.exprs.contains(&expr)
    }

    pub(super) fn origin_count(&self) -> usize {
        self.origins.len()
    }

    /// The value is from the origins since `start` only on paths through
    /// `block`.
    pub(super) fn only_through(&mut self, start: usize, block: BlockId) {
        for source in &mut self.origins[start..] {
            source.blocks.push(block);
        }
    }
}

/// The way from a value to a part of it.
#[derive(Clone, Copy)]
pub(super) enum Step<'a> {
    Field(&'a Name),
    Slot(usize),
    FromStart(usize),
    FromEnd(usize),
    /// A new list.
    Rest,
}

impl LoweringContext<'_, '_> {
    /// The place `expr` names. What is in its `[ ]` runs here, once.
    pub(super) fn origin_of(&mut self, expr: AstExprId) -> Lowered<Origin> {
        if let AstExpr::Upcast { base, .. } = self.body.exprs[expr] {
            return self.origin_of(base);
        }
        if let Some(target) = self.virtual_field_assign_target(expr)? {
            return Ok(Origin::InterfaceField(target));
        }
        Ok(Origin::Place(match self.lower_lvalue(expr)? {
            Place::Field { base, field } => Place::Field {
                base: Box::new(self.held(*base)?),
                field,
            },
            Place::Index { base, index, kind } => Place::Index {
                base: Box::new(self.held(*base)?),
                index: self.copied_out(Place::local(index), self.local_decl_ty(index)),
                kind,
            },
            place => place,
        }))
    }

    /// A copy of the object in `place`, which stays the same when the name it
    /// was read from gets another one.
    fn held(&mut self, place: Place) -> Lowered<Place> {
        let declared = crate::dispatch::place_ty(self.interner, self.builder.declared(), &place);
        let Some(ty) = declared else {
            return Err(self.internal_error_here("a borrow from a place without a type"));
        };
        Ok(Place::local(self.copied_out(place, ty)))
    }

    fn read_origin(&mut self, origin: &Origin, ty: RuntimeTy, dest: Place) -> Lowered<()> {
        match origin {
            Origin::Place(Place::Index {
                base,
                index,
                kind: IndexKind::Map,
            }) => {
                let value = Place::local(self.checked_temp(ty));
                self.emit_map_call(
                    Operand::Copy((**base).clone()),
                    Operand::Copy(Place::local(*index)),
                    IndexAccess::Read(value.clone()),
                )?;
                self.assign_operand(dest, Operand::Copy(value));
            }
            Origin::Place(place) => self.assign_operand(dest, Operand::Copy(place.clone())),
            Origin::InterfaceField(target) => self.emit_virtual_field_access(
                target.receiver,
                target.iface.clone(),
                target.field_index,
                &target.field,
                &dest,
            ),
        }
        Ok(())
    }

    /// What is in the place that `expr` names, which is `origin`.
    pub(super) fn read_from(&mut self, origin: &Origin, expr: AstExprId) -> Lowered<Operand> {
        let ty = self.expr_ty(expr)?;
        let value = Place::local(self.checked_temp(ty.clone()));
        self.read_origin(origin, ty, value.clone())?;
        Ok(Operand::Copy(value))
    }

    fn write_origin(&mut self, origin: &Origin, value: Operand) -> Lowered<()> {
        match origin {
            Origin::Place(Place::Index {
                base,
                index,
                kind: IndexKind::Map,
            }) => self.emit_map_call(
                Operand::Copy((**base).clone()),
                Operand::Copy(Place::local(*index)),
                IndexAccess::Store(value),
            )?,
            Origin::Place(place) => self.assign_operand(place.clone(), value),
            Origin::InterfaceField(target) => self.emit_interface_field_store(target, value),
        }
        Ok(())
    }
}

impl LoweringContext<'_, '_> {
    /// Puts `value` in `origin`, and returns what was there: `null` when a map
    /// didn't have the key.
    pub(super) fn replace_in(
        &mut self,
        origin: &Origin,
        ty: RuntimeTy,
        value: Operand,
    ) -> Lowered<Local> {
        let ty = self.nullable(ty);
        let old = self.checked_temp(ty.clone());
        if let Origin::Place(Place::Index {
            base,
            index,
            kind: IndexKind::Map,
        }) = origin
        {
            self.emit_map_call(
                Operand::Copy((**base).clone()),
                Operand::Copy(Place::local(*index)),
                IndexAccess::Replace(value, old),
            )?;
        } else {
            self.read_origin(origin, ty, Place::local(old))?;
            self.write_origin(origin, value)?;
        }
        Ok(old)
    }
}

/// When borrows end.
impl LoweringContext<'_, '_> {
    /// Lowers something that ends what is armed in it, whichever way it is
    /// left.
    pub(super) fn with_endings<R>(
        &mut self,
        lower: impl FnOnce(&mut Self) -> Lowered<R>,
    ) -> Lowered<R> {
        let incoming = self.builder.unwind();
        let depth = self.state.defer_stack.len();
        let keep_alive_depth = self.state.keep_alive_stack.len();
        let outer = std::mem::replace(&mut self.state.block_start, depth);
        let result = lower(self)?;
        self.state.block_start = outer;
        if self.state.defer_stack.len() > depth {
            if !self.builder.is_current_terminated() {
                self.replay_defers_to_depth(depth)?;
            }
            self.builder.transition_unwind(incoming);
            let keep_alives = self.state.keep_alive_stack.clone();
            self.close_armed(depth, keep_alive_depth)?;
            self.state.keep_alive_stack = keep_alives;
        }
        Ok(result)
    }

    pub(super) fn begin_lent(&self) -> LentStart {
        LentStart {
            count: self.state.lent.len(),
            entry: self.builder.current_block(),
        }
    }

    /// Puts what was lent since `start` back when the block being lowered ends.
    /// `name` and its `drop` end what no other name borrows.
    pub(super) fn arm_lent(&mut self, start: LentStart, name: Option<&BorrowName>) {
        let lent = self.state.lent.split_off(start.count);
        if self.builder.is_current_terminated() {
            return;
        }
        let here = self.builder.current_block();
        for Lent {
            from,
            source:
                Source {
                    origin,
                    blocks,
                    entry,
                },
            name: own_name,
            argument,
        } in lent
        {
            let entry = entry.unwrap_or(start.entry);
            let name = own_name.or_else(|| name.cloned());
            let to = match &name {
                Some(name) => Some(LentTo::Name(name.declared)),
                None => argument.map(LentTo::Argument),
            };
            let on_some_paths: Vec<BlockId> = blocks
                .iter()
                .copied()
                .filter(|block| !self.builder.always_passes(entry, *block, here))
                .collect();
            let guards = match on_some_paths.first() {
                Some(&set) => self.guard_all(&from, &origin, entry, set),
                None => Vec::new(),
            };
            let mut held: Vec<Local> = on_some_paths
                .into_iter()
                .map(|block| {
                    let held = self.temp(RuntimeTy::Bool);
                    self.assign_in(entry, held, Operand::Constant(Constant::Bool(false)));
                    self.assign_in(block, held, Operand::Constant(Constant::Bool(true)));
                    held
                })
                .collect();
            if held.is_empty() && name.as_ref().is_some_and(|name| name.is_dropped) {
                held.push(self.true_flag());
            }
            self.arm(Ending::PutBack(Box::new(PutBack {
                from,
                origin,
                name: name.map(|name| name.place),
                to,
                held,
                guards,
            })));
        }
    }

    /// Guards everything on the way to `from` and `origin`.
    fn guard_all(
        &mut self,
        from: &Place,
        origin: &Origin,
        entry: BlockId,
        set: BlockId,
    ) -> Vec<Guard> {
        let (mut from, mut origin) = (from.clone(), origin.clone());
        let mut locals: Vec<Local> = locals_to_reach(&mut from, &mut origin)
            .into_iter()
            .map(|local| *local)
            .collect();
        locals.dedup();
        let guards = locals.into_iter();
        guards.map(|local| self.guard(local, entry, set)).collect()
    }

    /// `put_back`, which was armed for a call, to run later on: where not every
    /// path from `entry` has come through the call.
    pub(super) fn put_back_later(&mut self, put_back: PutBack, entry: BlockId) -> PutBack {
        let here = self.builder.current_block();
        let PutBack {
            from,
            origin,
            held,
            guards,
            ..
        } = put_back;
        let guards = if guards.is_empty() {
            self.guard_all(&from, &origin, entry, here)
        } else {
            let known = guards.into_iter();
            let later = known.map(|Guard { kept, local }| Guard {
                kept: self.guard(kept, entry, here).kept,
                local,
            });
            later.collect()
        };
        let held = held.into_iter().map(|held| {
            let later = self.temp(RuntimeTy::Bool);
            self.assign_in(entry, later, Operand::Constant(Constant::Bool(false)));
            self.assign_operand(Place::local(later), Operand::copy_local(held));
            later
        });
        PutBack {
            held: held.collect(),
            from,
            origin,
            name: None,
            to: None,
            guards,
        }
    }

    /// Keeps the value `local` gets in block `set`, and `null` on every other
    /// path from `entry`.
    fn guard(&mut self, local: Local, entry: BlockId, set: BlockId) -> Guard {
        let kept = self.checked_temp(self.nullable(self.local_decl_ty(local)));
        self.assign_in(entry, kept, Operand::Constant(Constant::Null));
        self.assign_in(set, kept, Operand::copy_local(local));
        Guard { kept, local }
    }

    /// Assigns to `local` at the end of `block`.
    fn assign_in(&mut self, block: BlockId, local: Local, value: Operand) {
        let reopened = self.builder.reopen(block);
        self.assign_operand(Place::local(local), value);
        self.builder.close(reopened);
    }

    pub(super) fn true_flag(&mut self) -> Local {
        let flag = self.temp(RuntimeTy::Bool);
        self.assign_constant(Place::local(flag), Constant::Bool(true));
        flag
    }

    /// Puts what `name` holds back when the block being lowered ends.
    pub(super) fn put_back_at_end(&mut self, name: BorrowName, origin: Origin) {
        let BorrowName {
            declared,
            place,
            is_dropped,
        } = name;
        let held = is_dropped.then(|| self.true_flag()).into_iter().collect();
        self.arm(Ending::PutBack(Box::new(PutBack {
            from: place.clone(),
            origin,
            name: Some(place),
            to: Some(LentTo::Name(declared)),
            held,
            guards: Vec::new(),
        })));
    }

    /// What was lent for change since `depth`. The last comes last.
    pub(super) fn lent_since(&self, depth: usize) -> Vec<PutBack> {
        let endings = self.state.defer_stack[depth..].iter();
        endings
            .filter_map(|cleanup| match cleanup {
                Cleanup::Armed(Armed {
                    ending: Ending::PutBack(put_back),
                    ..
                }) => Some((**put_back).clone()),
                _ => None,
            })
            .collect()
    }

    /// Whether it may still change after the function that got it is done.
    pub(super) fn stays_lent(&self, put_back: &PutBack) -> bool {
        put_back
            .to
            .is_some_and(|to| self.ownership.still_lent.contains(&to))
    }

    pub(super) fn lower_put_back(&mut self, put_back: &PutBack) -> Lowered<()> {
        let mut from = put_back.from.clone();
        let mut origin = put_back.origin.clone();
        if put_back.held.is_empty() && put_back.guards.is_empty() {
            return self.write_origin(&origin, Operand::Copy(from));
        }
        let done = self.builder.create_block();
        for &held in &put_back.held {
            let is_held = self.builder.create_block();
            self.builder
                .branch(Operand::copy_local(held), is_held, done);
            self.builder.set_current_block(is_held);
        }
        for guard in &put_back.guards {
            let is_set = self.builder.create_block();
            self.emit_null_test(guard.kept, done, is_set);
            self.builder.set_current_block(is_set);
            let ty = self.local_decl_ty(guard.local);
            let value = self.copied_out(Place::local(guard.kept), ty);
            for local in locals_to_reach(&mut from, &mut origin) {
                if *local == guard.local {
                    *local = value;
                }
            }
        }
        self.write_origin(&origin, Operand::Copy(from))?;
        self.builder.goto(done);
        self.builder.set_current_block(done);
        Ok(())
    }

    /// The ends of the borrows that the name in `place` holds, the last first.
    fn ends_of_name(&self, place: &Place) -> Vec<PutBack> {
        let endings = self.state.defer_stack.iter().rev();
        endings
            .filter_map(|cleanup| match cleanup {
                Cleanup::Armed(armed) => match &armed.ending {
                    Ending::PutBack(put_back) if put_back.name.as_ref() == Some(place) => {
                        Some((**put_back).clone())
                    }
                    Ending::PutBack(_) | Ending::Defer(_) | Ending::Owner(_) => None,
                },
                Cleanup::Scope(_) => None,
            })
            .collect()
    }

    /// `drop x;`
    pub(super) fn lower_drop(&mut self, name: AstExprId) -> Lowered<()> {
        let AstExpr::Path(segments) = &self.body.exprs[name] else {
            return Ok(());
        };
        let segment = segments.segments()[0].clone();
        let Some(place) = self.place_for_path(name, &segment) else {
            return Ok(());
        };
        for put_back in self.ends_of_name(&place) {
            self.lower_put_back(&put_back)?;
            for held in put_back.held {
                self.assign_constant(Place::local(held), Constant::Bool(false));
            }
        }
        self.drop_owned(name)
    }
}

/// Calls and object literals.
impl LoweringContext<'_, '_> {
    /// Lowers a call. What it is lent goes back when it ends, also when it
    /// throws.
    pub(super) fn with_call_lends(
        &mut self,
        lower: impl FnOnce(&mut Self) -> Lowered<()>,
    ) -> Lowered<()> {
        let start = self.begin_lent();
        let outer = self.state.call_lends.replace(start);
        self.with_endings(lower)?;
        self.state.call_lends = outer;
        self.state.lent.truncate(start.count);
        Ok(())
    }

    /// Every argument of the call has its value: from here on the call has what
    /// it is lent.
    pub(super) fn arm_lent_to_call(&mut self) {
        if let Some(start) = self.state.call_lends {
            self.arm_lent(start, None);
        }
    }

    /// The place an argument lends for change, before the other arguments run.
    pub(super) fn lent_origin(&mut self, arg: AstExprId) -> Lowered<Option<Origin>> {
        if !self.ownership.lent_for_change.contains_key(&arg) {
            return Ok(None);
        }
        if self.ownership.places.contains(&arg) {
            return self.origin_of(arg).map(Some);
        }
        let made = self.made_place(arg);
        if made.is_some() {
            self.lower_to_operand(arg)?;
        }
        Ok(made)
    }

    /// The `baml.sys._Place` for an argument lent for change, once every other
    /// argument has its value.
    pub(super) fn lower_lent_place(&mut self, arg: AstExprId, origin: Origin) -> Lowered<Operand> {
        let value = self.read_from(&origin, arg)?;
        let place = self.lower_place_of(arg, value);
        self.lend(Self::value_in_place(place.clone()), origin, Some(arg));
        Ok(Operand::Copy(place))
    }

    /// The `baml.sys._Place` for `value`, when `arg` is one that needs one.
    pub(super) fn lent_value(&mut self, arg: AstExprId, value: Operand) -> Operand {
        if self.ownership.lent_for_change.contains_key(&arg) {
            Operand::Copy(self.lower_place_of(arg, value))
        } else {
            value
        }
    }

    fn lower_place_of(&mut self, arg: AstExprId, value: Operand) -> Place {
        let ty = &self.ownership.lent_for_change[&arg];
        let place = Place::local(self.checked_temp(self.place_type(ty)));
        self.make_place(place.clone(), value, ty);
        place
    }

    /// Notes what the new object in `place` was lent: each field with where its
    /// value came from.
    pub(super) fn lend_to_fields(
        &mut self,
        place: Place,
        ty: RuntimeTy,
        fields: Vec<(usize, Origin)>,
    ) {
        if fields.is_empty() {
            return;
        }
        let object = Place::local(self.copied_out(place, ty));
        for (field, origin) in fields {
            let base = Box::new(object.clone());
            self.lend(Place::Field { base, field }, origin, None);
        }
    }

    fn lend(&mut self, from: Place, origin: Origin, argument: Option<AstExprId>) {
        self.state.lent.push(Lent {
            from,
            source: Source {
                origin,
                blocks: vec![self.builder.current_block()],
                entry: None,
            },
            name: None,
            argument,
        });
    }
}

/// Names that borrow.
impl LoweringContext<'_, '_> {
    /// `borrow mut x = value;`, and every other statement that gives one name a
    /// value.
    pub(super) fn lower_named_borrow(
        &mut self,
        value: AstExprId,
        name: &Place,
        pattern: AstPatId,
    ) -> Lowered<()> {
        let start = self.begin_lent();
        let declared = Declared::Pattern(pattern);
        if self.ownership.replaced.contains(&declared) {
            self.lower_lent_whole(value, name)?;
        } else {
            self.lower_expr(value, name.clone())?;
        }
        let name = self.borrow_name(declared, name);
        self.arm_lent(start, Some(&name));
        Ok(())
    }

    pub(super) fn borrow_name(&self, declared: Declared, place: &Place) -> BorrowName {
        BorrowName {
            declared,
            place: place.clone(),
            is_dropped: self.ownership.dropped.contains(&declared),
        }
    }

    /// Lowers `value` into `borrow`, which gives back what it has by its end.
    fn lower_lent_whole(&mut self, value: AstExprId, borrow: &Place) -> Lowered<()> {
        for source in self.lower_lending(value, borrow.clone())? {
            self.state.lent.push(Lent {
                from: borrow.clone(),
                source,
                name: None,
                argument: None,
            });
        }
        Ok(())
    }

    /// Lowers the `value` of a `lend` into `lent`. What the caller has there in
    /// the end goes back to where it is from.
    pub(super) fn lower_lent_away(&mut self, value: AstExprId, lent: &Place) -> Lowered<()> {
        let start = self.begin_lent();
        self.lower_lent_whole(value, lent)?;
        self.arm_lent(start, None);
        Ok(())
    }

    /// Lowers `value` into `dest`, and finds the places it may have come from.
    fn lower_lending(&mut self, value: AstExprId, dest: Place) -> Lowered<Origins> {
        let tails = Tails {
            exprs: self.body.value_tails(value).into_iter().collect(),
            entry: Some(self.builder.current_block()),
            origins: Origins::new(),
            first_local: self.builder.local_count(),
        };
        let outer = std::mem::replace(&mut self.state.tails, tails);
        self.lower_expr(value, dest)?;
        Ok(std::mem::replace(&mut self.state.tails, outer).origins)
    }

    pub(super) fn lower_tail(&mut self, expr: AstExprId, dest: Place) -> Lowered<()> {
        self.state.tails.exprs.remove(&expr);
        if !self.ownership.places.contains(&expr) {
            self.lower_expr_unnoted(expr, dest)?;
            if !self.builder.is_current_terminated()
                && let Some(origin) = self.made_place(expr)
            {
                let source = self.tail_source(origin);
                self.state.tails.origins.push(source);
            }
            return Ok(());
        }
        let origin = self.origin_of(expr)?;
        let ty = self.expr_ty(expr)?;
        self.read_origin(&origin, ty, dest)?;
        // A name that ends with the borrowed expression passes on what it
        // borrows: `{ borrow mut y = a; y }` is `a`.
        let inner =
            match &origin {
                Origin::Place(
                    place @ (Place::Local(local) | Place::Deref(CellId::Local(local))),
                ) if local.0 >= self.state.tails.first_local => Some(place.clone()),
                _ => None,
            };
        let Some(inner) = inner else {
            let source = self.tail_source(origin);
            self.state.tails.origins.push(source);
            return Ok(());
        };
        for put_back in self.ends_of_name(&inner) {
            if !put_back.held.is_empty() {
                return Err(self.internal_error(
                    "a borrow of a name that may borrow several places is not built yet",
                    expr,
                ));
            }
            if put_back.from == inner {
                let source = self.tail_source(put_back.origin);
                self.state.tails.origins.push(source);
            }
        }
        Ok(())
    }

    fn tail_source(&self, origin: Origin) -> Source {
        Source {
            origin,
            blocks: vec![self.builder.current_block()],
            entry: self.state.tails.entry,
        }
    }

    /// The value that `patterns` are held against.
    pub(super) fn scrutinee_for(
        &mut self,
        scrutinee: AstExprId,
        patterns: &[AstPatId],
    ) -> Lowered<Local> {
        if !self.any_names_a_place(patterns) {
            return self.scrutinee_local(scrutinee);
        }
        let ty = self.expr_ty(scrutinee)?;
        let local = self.checked_temp(ty);
        self.lower_scrutinee(scrutinee, local, patterns)?;
        Ok(local)
    }

    /// Lowers `scrutinee`, which `patterns` are held against, into `local`.
    pub(super) fn lower_scrutinee(
        &mut self,
        scrutinee: AstExprId,
        local: Local,
        patterns: &[AstPatId],
    ) -> Lowered<()> {
        if !self.any_names_a_place(patterns) {
            return self.lower_expr(scrutinee, Place::local(local));
        }
        let origins = self.lower_lending(scrutinee, Place::local(local))?;
        self.state.scrutinee_origins.insert(local, origins);
        Ok(())
    }

    pub(super) fn scrutinee_origins(&self, scrutinee: Local) -> Origins {
        let origins = self.state.scrutinee_origins.get(&scrutinee);
        origins.cloned().unwrap_or_default()
    }

    /// Whether one of `patterns` gives all of its value a name that stands for
    /// the place it came from.
    fn any_names_a_place(&self, patterns: &[AstPatId]) -> bool {
        patterns
            .iter()
            .any(|&pattern| match &self.body.patterns[pattern] {
                AstPattern::Bind { subpat, .. } => {
                    let declared = Declared::Pattern(pattern);
                    self.ownership.replaced.contains(&declared)
                        || self.any_names_a_place(subpat.as_slice())
                }
                AstPattern::Or(alternatives) => self.any_names_a_place(alternatives),
                _ => false,
            })
    }

    /// How `name`, which the pattern `root` binds, is known to the check: every
    /// alternative of a pattern binds the same names.
    fn declared_in(&self, root: AstPatId, name: &Name) -> Option<Declared> {
        let mut bindings = Vec::new();
        self.collect_pattern_bindings(root, &mut bindings);
        let (_, pattern) = bindings.into_iter().find(|(bound, _)| bound == name)?;
        Some(Declared::Pattern(pattern))
    }

    /// Notes that `name`, held in `place`, borrows what came from `origins`.
    pub(super) fn lend_to_name(
        &mut self,
        root: AstPatId,
        name: &Name,
        place: &Place,
        origins: &Origins,
    ) {
        let Some(declared) = self.declared_in(root, name) else {
            return;
        };
        if !self.ownership.replaced.contains(&declared) {
            return;
        }
        let here = self.builder.current_block();
        let name = self.borrow_name(declared, place);
        for source in origins {
            let mut source = source.clone();
            source.blocks.push(here);
            self.state.lent.push(Lent {
                from: place.clone(),
                source,
                name: Some(name.clone()),
                argument: None,
            });
        }
    }

    /// Where the part of `whole` that `part` is held against is, when a name in
    /// `part` stands for a place. `pattern` is the one `whole` matches.
    pub(super) fn origins_of_part(
        &mut self,
        whole: Local,
        pattern: AstPatId,
        part: AstPatId,
        root: AstPatId,
        step: Step<'_>,
    ) -> Lowered<Origins> {
        let mut bindings = Vec::new();
        self.collect_pattern_bindings(part, &mut bindings);
        let names_a_place = bindings.iter().any(|(name, _)| {
            self.declared_in(root, name)
                .is_some_and(|declared| self.ownership.replaced.contains(&declared))
        });
        if !names_a_place {
            return Ok(Origins::new());
        }
        let element = |index| {
            Origin::Place(Place::Index {
                base: Box::new(Place::local(whole)),
                index,
                kind: IndexKind::Array,
            })
        };
        let origin = match step {
            Step::Field(field) if matches!(self.tir_pat_type(pattern)?, Tir2Ty::Interface(..)) => {
                Origin::InterfaceField(self.interface_pattern_field(whole, pattern, field)?)
            }
            Step::Field(field) => {
                Origin::Place(self.class_pattern_field(whole, pattern, part, field)?.0)
            }
            Step::Slot(field) => Origin::Place(Place::Field {
                base: Box::new(Place::local(whole)),
                field,
            }),
            Step::FromStart(index) => element(self.const_usize_int_local(index)),
            Step::FromEnd(index) => element(self.index_from_end(whole, index)),
            Step::Rest => return Ok(Origins::new()),
        };
        Ok(vec![Source {
            origin,
            blocks: vec![self.builder.current_block()],
            entry: None,
        }])
    }

    /// The field `field` of the value in `scrutinee`, as a pattern of an
    /// interface reads it.
    fn interface_pattern_field(
        &mut self,
        scrutinee: Local,
        pattern: AstPatId,
        field: &Name,
    ) -> Lowered<VirtualFieldTarget> {
        let ty = self.tir_pat_type(pattern)?.clone();
        let target = self
            .interface_dispatch_target_for_member(&ty, field)
            .and_then(|view| self.virtual_field_wire_target(&view, field));
        let Some((iface, field_index)) = target else {
            return Err(self.internal_error_here(&format!(
                "TIR admitted the interface pattern field `{field}`, which no field view serves"
            )));
        };
        Ok(VirtualFieldTarget {
            receiver: scrutinee,
            field: field.clone(),
            iface,
            field_index,
        })
    }

    /// Before a loop whose element stands for its place in the list: the local
    /// that counts the passes.
    pub(super) fn count_passes(
        &mut self,
        element: AstPatId,
        collection: AstExprId,
    ) -> Lowered<Option<Local>> {
        if !self.any_names_a_place(&[element]) {
            return Ok(None);
        }
        let ty = self.expr_ty(collection)?;
        if !matches!(self.index_kind_of(&ty), IndexKind::Array) {
            return Err(self.internal_error(
                "assigning to the element of a loop over anything but a list is not built yet",
                collection,
            ));
        }
        let passes = self.temp(RuntimeTy::Int);
        self.assign_constant(Place::local(passes), Constant::Int(-1));
        Ok(Some(passes))
    }

    /// The next pass begins: `element` came from the next place in `list`.
    pub(super) fn note_element(&mut self, passes: Local, list: Local, element: Local) {
        self.count_up(passes);
        let origin = Origin::Place(Place::Index {
            base: Box::new(Place::local(list)),
            index: passes,
            kind: IndexKind::Array,
        });
        let here = self.builder.current_block();
        let source = Source {
            origin,
            blocks: vec![here],
            entry: Some(here),
        };
        self.state.scrutinee_origins.insert(element, vec![source]);
    }

    pub(super) fn count_up(&mut self, count: Local) {
        self.builder.assign(
            Place::local(count),
            Rvalue::BinaryOp {
                op: BinOp::Add,
                kind: OperandKind::Int,
                left: Operand::copy_local(count),
                right: Operand::Constant(Constant::Int(1)),
            },
        );
    }

    pub(super) fn place_type(&self, ty: &Ty) -> RuntimeTy {
        let class = self.baml_decl("sys", "_Place");
        self.convert_tir_ty_for_runtime(&Ty::Class(class, Box::new([ty.clone()])))
    }
}

/// The locals that hold the objects and the index on the way to where a value
/// is and where it goes back to. A name of its own has a value on every path.
fn locals_to_reach<'a>(from: &'a mut Place, origin: &'a mut Origin) -> Vec<&'a mut Local> {
    fn collect<'a>(place: &'a mut Place, locals: &mut Vec<&'a mut Local>) {
        let base = match place {
            Place::Field { base, .. } => base,
            Place::Index { base, index, .. } => {
                locals.push(index);
                base
            }
            Place::Local(_) | Place::Deref(_) | Place::Capture(_) => return,
        };
        if let Place::Local(local) = &mut **base {
            locals.push(local);
        }
    }
    let mut locals = Vec::new();
    collect(from, &mut locals);
    match origin {
        Origin::Place(place) => collect(place, &mut locals),
        Origin::InterfaceField(target) => locals.push(&mut target.receiver),
    }
    locals
}
