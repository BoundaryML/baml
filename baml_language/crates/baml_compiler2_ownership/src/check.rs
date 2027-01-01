//! The state of the check, and what every kind of expression shares: names,
//! blocks, and using a place.

use baml_base::{Hold, Name};
use baml_compiler2_ast::{
    AstSourceMap, Expr, ExprBody, ExprId, GlobalOrigin, LambdaKind, PatId, StmtId,
};
use baml_compiler2_hir::{
    body::{BodyOwnerId, body, body_scope},
    file_semantic_index,
    scope::FileScopeId,
    semantic_index::{
        BindingId, BindingKind, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        PathResolution,
    },
};
use baml_compiler2_hir_ty::{
    diagnostics::{DiagnosticSeverity, TirDiagnostic},
    extern_loc::{ClassRef, GlobalRef},
    infer::{InferenceResult, MemberResolution, infer_body},
    layout,
    lower::{function_signature, substitute_params},
};
use baml_type::{Lends, Ty, interned};
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::{TextRange, TextSize};

use crate::{
    BindingLevel, BindingLifetime, Captured, Declared, Ended, Ends, OwnershipDiagnostic,
    OwnershipError, OwnershipResult,
    error::Problem,
    place::{NameId, Path, Place, overlap},
    state::{Borrower, Holder, Loan, Loss, State, Taker},
};

/// What an expression's value is needed for.
#[derive(Debug, Clone)]
pub(crate) struct Want {
    pub(crate) hold: Hold,
    /// Who gets the value. Only for [`Hold::Own`].
    pub(crate) taker: Taker,
    /// The value leaves every block from this depth on, so a name declared
    /// there passes on all it has.
    pub(crate) leaves: Option<usize>,
    /// A copy does, where the type has silent ones.
    pub(crate) copies: bool,
}

impl Want {
    pub(crate) fn look() -> Self {
        Self {
            copies: true,
            ..Self::borrow(false)
        }
    }

    /// What is needed for a part of something, or for an argument.
    pub(crate) fn part(mutable: bool) -> Self {
        if mutable {
            Self::borrow(true)
        } else {
            Self::look()
        }
    }

    /// Needed for as long as the borrow lasts.
    pub(crate) fn borrow(mutable: bool) -> Self {
        Self {
            hold: if mutable { Hold::Mut } else { Hold::Look },
            taker: Taker::Caller,
            leaves: None,
            copies: false,
        }
    }

    pub(crate) fn own(taker: Taker) -> Self {
        Self {
            hold: Hold::Own,
            taker,
            leaves: None,
            copies: true,
        }
    }

    pub(crate) fn is_own(&self) -> bool {
        self.hold == Hold::Own
    }
}

/// A place that a value came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) path: Path,
    pub(crate) mutable: bool,
}

/// What an expression made.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Default)]
pub(crate) struct Value {
    /// What it borrows from. Empty for something new.
    pub(crate) sources: Vec<Source>,
    /// It may be changed.
    pub(crate) mutable: bool,
    /// A function lent it, so cleanup may wait for it to end.
    pub(crate) lent: bool,
    /// A piece of something that has no name.
    pub(crate) piece: bool,
    /// The expressions that made what it keeps alive and nobody owns, in the
    /// order it ends.
    pub(crate) made: Vec<ExprId>,
}

impl Value {
    /// Something new, which may be changed.
    pub(crate) fn new() -> Self {
        Self {
            mutable: true,
            ..Self::default()
        }
    }

    pub(crate) fn is_borrow(&self) -> bool {
        self.lent || !self.sources.is_empty()
    }

    /// The value where two paths meet.
    pub(crate) fn join(mut self, other: Value) -> Self {
        for source in other.sources {
            if !self.sources.contains(&source) {
                self.sources.push(source);
            }
        }
        self.mutable &= other.mutable;
        self.lent |= other.lent;
        self.piece |= other.piece;
        add_new(&mut self.made, other.made);
        self
    }
}

/// A name in scope.
#[derive(Debug, Clone)]
pub(crate) struct Var {
    pub(crate) name: Name,
    pub(crate) hold: Hold,
    pub(crate) ty: Ty,
    /// How many blocks are open around its declaration.
    pub(crate) depth: usize,
    pub(crate) role: Role,
    /// Where it was declared, unless nothing in the source refers to it.
    pub(crate) declared: Option<Declared>,
    /// It was declared as a borrow for change: another value for it is one for
    /// the place it borrows.
    pub(crate) stands_for_place: bool,
    /// It holds something a function lent, whose cleanup waits for it.
    pub(crate) holds_loan: bool,
    /// The expressions that made what it keeps alive and nobody else owns.
    pub(crate) made: Vec<ExprId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Role {
    Local,
    Parameter,
    /// The `last self` of a `drop`.
    Last,
    Global,
    /// A name a closure captured, seen from inside. It may change only what
    /// the closure lists.
    Captured {
        may_change: Vec<Vec<Name>>,
    },
    /// A name a closure owns. It can't change, since the closure can be
    /// called again.
    CapturedOwn,
}

/// What a use does with a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Use {
    Look,
    Change,
    /// Give away or drop.
    End,
}

/// How a name is found again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum NameKey<'db> {
    Local(Declared),
    Global(GlobalRef<'db>),
}

/// One thing that ends with its block. Names end and `defer`s run in one
/// reverse order.
#[derive(Debug, Clone)]
pub(crate) enum Pending {
    Name(NameId),
    Defer {
        body: ExprId,
        uses: FxHashSet<NameId>,
    },
}

pub(crate) struct LoopFrame {
    /// How many blocks are open around its body.
    pub(crate) depth: usize,
    pub(crate) breaks: Vec<State>,
    pub(crate) continues: Vec<State>,
}

/// The tasks of an open `scope`: what they borrow stays lent to its end.
#[derive(Clone, Copy)]
pub(crate) struct TaskScope {
    pub(crate) holder: Holder,
    pub(crate) depth: usize,
}

/// Something whose end also ends the values that were made in it and that
/// nobody owns.
pub(crate) struct Frame {
    /// Only what was made for a call or a literal that never came to be: the
    /// rest lasts longer.
    parts_only: bool,
    made: Vec<ExprId>,
}

/// The function or closure whose body is being walked.
#[derive(Clone, Default)]
pub(crate) struct Signature {
    pub(crate) lends: Option<Lends<u32>>,
    pub(crate) params: Vec<NameId>,
    pub(crate) returns_nothing: bool,
}

pub(crate) struct Checker<'db> {
    pub(crate) db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    pub(crate) body: &'db ExprBody,
    pub(crate) types: &'db InferenceResult<'db>,
    index: &'db FileSemanticIndex<'db>,
    /// The arena-owning scope of the expressions being walked.
    pub(crate) scope: ExprMetadataScope,
    pub(crate) vars: Vec<Var>,
    pub(crate) names: FxHashMap<NameKey<'db>, NameId>,
    pub(crate) state: State,
    pub(crate) blocks: Vec<Vec<Pending>>,
    pub(crate) loops: Vec<LoopFrame>,
    pub(crate) task_scopes: Vec<TaskScope>,
    /// For each open `catch`, the state at every line that may throw into it.
    pub(crate) catches: Vec<Vec<State>>,
    pub(crate) frames: Vec<Frame>,
    /// The last expressions of the bodies being walked.
    pub(crate) last_of_body: FxHashSet<ExprId>,
    pub(crate) signature: Signature,
    /// Every name used since this was last taken.
    pub(crate) used: FxHashSet<NameId>,
    pub(crate) unnamed: u32,
    /// Set while what is left after a `lend` is walked: where the clause is
    /// held against each use.
    pub(crate) after_lend: bool,
    reported: FxHashSet<At>,
    pub(crate) result: OwnershipResult,
}

/// Where something is, to report one error for each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum At {
    Expr(ExprId),
    Stmt(StmtId),
    Pat(PatId),
}

impl At {
    pub fn range(self, source_map: &AstSourceMap) -> TextRange {
        match self {
            Self::Expr(id) => source_map.expr_span(id),
            Self::Stmt(id) => source_map.stmt_span(id),
            Self::Pat(id) => source_map.pattern_span(id),
        }
    }
}

impl From<ExprId> for At {
    fn from(id: ExprId) -> Self {
        Self::Expr(id)
    }
}

impl From<StmtId> for At {
    fn from(id: StmtId) -> Self {
        Self::Stmt(id)
    }
}

impl From<PatId> for At {
    fn from(id: PatId) -> Self {
        Self::Pat(id)
    }
}

impl<'db> Checker<'db> {
    /// `None` for an owner without a body, or with a type error, and for the
    /// list of a package's tests, which the compiler wrote.
    pub(crate) fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        owner: BodyOwnerId<'db>,
    ) -> Option<Self> {
        if let BodyOwnerId::Global(global) = owner
            && baml_compiler2_hir::item_data::global_data(db, global).origin
                == GlobalOrigin::TestList
        {
            return None;
        }
        let scope = body_scope(db, owner)?.file_scope_id(db);
        let types = infer_body(db, owner);
        let is_error = |found: &TirDiagnostic<'_>| found.severity == DiagnosticSeverity::Error;
        if types.diagnostics.iter().any(is_error) {
            return None;
        }
        Some(Self {
            db,
            owner,
            body: body(db, owner)?,
            types,
            index: file_semantic_index(db, owner.file(db)),
            scope: match owner {
                BodyOwnerId::Function(_) | BodyOwnerId::Global(_) => ExprMetadataScope::Body(scope),
                BodyOwnerId::ParameterDefaults(_) => ExprMetadataScope::ParameterDefault(scope),
                BodyOwnerId::ClassTags(_)
                | BodyOwnerId::EnumTags(_)
                | BodyOwnerId::FunctionTags(_) => ExprMetadataScope::TagArg(scope),
            },
            vars: Vec::new(),
            names: FxHashMap::default(),
            state: State::default(),
            blocks: Vec::new(),
            loops: Vec::new(),
            task_scopes: Vec::new(),
            catches: Vec::new(),
            frames: Vec::new(),
            last_of_body: FxHashSet::default(),
            signature: Signature::default(),
            used: FxHashSet::default(),
            unnamed: 0,
            after_lend: false,
            reported: FxHashSet::default(),
            result: OwnershipResult::default(),
        })
    }

    pub(crate) fn run(mut self) -> OwnershipResult {
        match self.owner {
            BodyOwnerId::Function(function) => {
                let signature = function_signature(self.db, function);
                let is_drop = layout::is_drop_finalizer(self.db, function);
                let scope = self.file_scope();
                self.signature.returns_nothing = matches!(signature.ret, Ty::Null | Ty::Never);
                self.signature.lends = signature.lends.as_deref().cloned();
                self.blocks.push(Vec::new());
                for (index, param) in signature.params.iter().enumerate() {
                    let role = if is_drop { Role::Last } else { Role::Parameter };
                    let id = self.declare(
                        NameKey::Local(Declared::Parameter(scope, index)),
                        param.name.clone(),
                        param.hold,
                        &param.ty,
                        role,
                    );
                    self.signature.params.push(id);
                }
                self.function_body(self.body.root_expr);
            }
            BodyOwnerId::Global(global) => {
                let name = baml_compiler2_hir::item_data::global_data(self.db, global)
                    .name
                    .clone();
                self.whole_body(self.body.root_expr, &Want::own(Taker::Name(name)));
            }
            // Each default is a body of its own, which sees the parameters
            // before it.
            BodyOwnerId::ParameterDefaults(function) => {
                let signature = function_signature(self.db, function);
                let defaults =
                    baml_compiler2_hir::signature::function_parameter_defaults(self.db, function);
                let scope = self.file_scope();
                self.blocks.push(Vec::new());
                for (index, param) in signature.params.iter().enumerate() {
                    if let Some(default) = defaults.param_default(index) {
                        let want = Want::own(Taker::Name(param.name.clone()));
                        let default = default.expr();
                        self.in_frame(At::Expr(default), false, |checker| {
                            checker.eval(default, &want)
                        });
                    }
                    self.declare(
                        NameKey::Local(Declared::Parameter(scope, index)),
                        param.name.clone(),
                        Hold::Look,
                        &param.ty,
                        Role::Parameter,
                    );
                }
            }
            BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) | BodyOwnerId::FunctionTags(_) => {
                for &value in &self.body.tag_values {
                    self.whole_body(Some(value), &Want::look());
                }
            }
        }
        self.result.ends.lost_errors = true;
        if !crate::is_checked(self.db, self.owner.file(self.db)) {
            self.result.ends = Ends::default();
        }
        self.result
    }

    /// Walks `root` in a block of its own.
    fn whole_body(&mut self, root: Option<ExprId>, want: &Want) {
        if let Some(root) = root {
            self.in_block(At::Expr(root), |checker| checker.eval_body(root, want));
        }
    }

    fn file_scope(&self) -> FileScopeId {
        match self.scope {
            ExprMetadataScope::Body(scope)
            | ExprMetadataScope::ParameterDefault(scope)
            | ExprMetadataScope::TagArg(scope) => scope,
        }
    }

    pub(crate) fn key(&self, expr: ExprId) -> ExprMetadataKey {
        ExprMetadataKey::new(self.scope, expr)
    }

    /// The scope a closure's body is walked in.
    pub(crate) fn closure_scope(&self, closure: ExprId) -> Option<FileScopeId> {
        self.index.lambda_scope(self.key(closure))
    }

    pub(crate) fn report(&mut self, at: impl Into<At>, problem: Problem) {
        let at = at.into();
        // A line nothing gets to can't go wrong. One line, one error: what
        // follows from a mistake is not a second one.
        if self.state.unreachable || !self.reported.insert(at) {
            return;
        }
        self.result.diagnostics.push(OwnershipDiagnostic {
            at,
            error: OwnershipError(problem),
        });
    }

    pub(crate) fn holder(&mut self) -> Holder {
        self.unnamed += 1;
        Holder::Unnamed(self.unnamed)
    }

    // Types

    pub(crate) fn type_of(&self, expr: ExprId) -> Ty {
        self.types
            .type_of_expr
            .get(&expr)
            .cloned()
            .unwrap_or(Ty::Error)
    }

    pub(crate) fn unfold(&self, ty: &Ty) -> Ty {
        layout::unfold_alias(self.db, ty)
    }

    pub(crate) fn copies(&self, ty: &Ty) -> bool {
        layout::is_copied(self.db, ty)
    }

    pub(crate) fn may_have_drop(&self, ty: &Ty) -> bool {
        layout::may_have_drop(self.db, ty)
    }

    pub(crate) fn has_drop(&self, class: ClassRef<'db>) -> bool {
        layout::class_has_drop(self.db, class)
    }

    // Names and blocks

    pub(crate) fn declare(
        &mut self,
        key: NameKey<'db>,
        name: Name,
        hold: Hold,
        ty: &Ty,
        role: Role,
    ) -> NameId {
        let is_last = role == Role::Last;
        let id = self.declare_unkeyed(name, hold, ty, role);
        if let NameKey::Local(declared) = key {
            if is_last {
                self.result.ends.last = Some(declared);
            } else if hold == Hold::Own && self.may_have_drop(ty) {
                self.result.ends.owners.insert(declared);
            }
            let var = self.var_mut(id);
            var.declared = Some(declared);
            var.stands_for_place = hold == Hold::Mut;
        }
        self.names.insert(key, id);
        id
    }

    /// Declares a name nothing in the source refers to.
    pub(crate) fn declare_unkeyed(
        &mut self,
        name: Name,
        hold: Hold,
        ty: &Ty,
        role: Role,
    ) -> NameId {
        let id = self.new_var(name, hold, ty, role);
        if let Some(block) = self.blocks.last_mut() {
            block.push(Pending::Name(id));
        }
        id
    }

    /// A name that no block ends.
    fn new_var(&mut self, name: Name, hold: Hold, ty: &Ty, role: Role) -> NameId {
        let id = NameId(u32::try_from(self.vars.len()).expect("a body's names fit u32"));
        self.vars.push(Var {
            name,
            hold,
            ty: ty.clone(),
            depth: self.blocks.len(),
            role,
            declared: None,
            stands_for_place: false,
            holds_loan: false,
            made: Vec::new(),
        });
        id
    }

    pub(crate) fn var(&self, id: NameId) -> &Var {
        &self.vars[id.0 as usize]
    }

    pub(crate) fn var_mut(&mut self, id: NameId) -> &mut Var {
        &mut self.vars[id.0 as usize]
    }

    /// Where the name `binding` stands for was declared.
    pub(crate) fn name_key(&self, binding: BindingId) -> Option<NameKey<'db>> {
        Some(match binding.kind {
            BindingKind::Parameter(index) => {
                NameKey::Local(Declared::Parameter(binding.scope, index))
            }
            BindingKind::Local(_) => NameKey::Local(Declared::Pattern(
                self.index.local_binding(binding)?.bind_pattern,
            )),
        })
    }

    /// The declaration `path` starts at, when it starts at a name of a body.
    pub(crate) fn local(&self, path: ExprId) -> Option<NameKey<'db>> {
        match self.index.path_resolution(self.key(path))? {
            PathResolution::Local(binding) => self.name_key(binding),
            PathResolution::Item(_) => None,
        }
    }

    /// The name `name` stands for where `closure` is written, which is the
    /// one its capture list means.
    pub(crate) fn visible(
        &self,
        closure: ExprId,
        offset: TextSize,
        name: &Name,
    ) -> Option<NameKey<'db>> {
        let scope = self.index.expression_scope(self.key(closure))?;
        self.name_key(self.index.visible_binding_at(scope, offset, name)?)
    }

    /// The names the closure of `scope` uses from outside.
    pub(crate) fn captured_in(&self, scope: FileScopeId) -> Vec<NameKey<'db>> {
        self.index.scope_bindings[scope.index() as usize]
            .captures
            .iter()
            .filter_map(|(_, binding)| self.name_key(*binding))
            .collect()
    }

    /// Runs `walk` in a block of its own. What its value borrows is traced
    /// back to names outside the block, and the block's names then end while
    /// the value is already on its way out.
    pub(crate) fn in_block(&mut self, at: At, walk: impl FnOnce(&mut Self) -> Value) -> Value {
        let at = self.result_at(at);
        self.blocks.push(Vec::new());
        let mut value = walk(self);
        let depth = self.blocks.len();
        value.sources = self.leave_blocks(std::mem::take(&mut value.sources), depth, at);
        self.while_held(&value.sources, |checker| {
            checker.end_block(at);
        });
        value
    }

    /// The line a block's value is on.
    fn result_at(&self, at: At) -> At {
        match at {
            At::Expr(expr)
                if let Expr::Block {
                    tail_expr: Some(tail),
                    ..
                } = self.body.exprs[expr] =>
            {
                self.result_at(tail.into())
            }
            _ => at,
        }
    }

    /// `sources` once every name declared at `depth` or deeper has ended.
    fn leave_blocks(&mut self, sources: Vec<Source>, depth: usize, at: At) -> Vec<Source> {
        let mut outside = Vec::new();
        for source in sources {
            for source in self.trace(source, at, true, &|var| var.depth < depth) {
                if !outside.contains(&source) {
                    outside.push(source);
                }
            }
        }
        outside
    }

    /// Follows `source` through the names that hold it to one where `stop`
    /// holds. `ends`: the names on the way end now, so it is an error if one
    /// of them owns what is borrowed.
    pub(crate) fn trace(
        &mut self,
        source: Source,
        at: At,
        ends: bool,
        stop: &dyn Fn(&Var) -> bool,
    ) -> Vec<Source> {
        let id = source.path.root;
        let var = self.var(id).clone();
        // A global outlives everything.
        if var.role == Role::Global {
            return Vec::new();
        }
        if stop(&var) {
            return vec![source];
        }
        // A function's own values wait for the loan. A block's don't.
        if var.hold == Hold::Own {
            if ends {
                self.report(at, Problem::SourceEnds { name: var.name });
            }
            return Vec::new();
        }
        if ends && var.holds_loan {
            self.report(at, Problem::LoanEnds { name: var.name });
        } else if ends && !var.made.is_empty() {
            self.report(at, Problem::SourceEnds { name: var.name });
        }
        let held: Vec<Source> = self.sources_of(id);
        held.into_iter()
            .flat_map(|source| self.trace(source, at, ends, stop))
            .collect()
    }

    /// What a borrowed name borrows from.
    pub(crate) fn sources_of(&self, name: NameId) -> Vec<Source> {
        self.state
            .loans_of(Holder::Name(name))
            .map(|loan| Source {
                path: loan.path.clone(),
                mutable: loan.mutable,
            })
            .collect()
    }

    /// Runs `walk` while a value that nobody named yet holds its sources.
    pub(crate) fn while_held(&mut self, sources: &[Source], walk: impl FnOnce(&mut Self)) {
        let holder = self.holder();
        for source in sources {
            self.state.loans.push(Loan {
                path: source.path.clone(),
                mutable: source.mutable,
                holder,
                to: Borrower::Value,
            });
        }
        walk(self);
        self.state.end_loans_of(holder);
    }

    /// Ends the innermost block: its names end and its `defer`s run, newest
    /// first.
    fn end_block(&mut self, at: At) {
        while let Some(pending) = self.blocks.last_mut().and_then(Vec::pop) {
            self.end(&pending, at);
        }
        self.blocks.pop();
    }

    fn end(&mut self, pending: &Pending, at: At) {
        match *pending {
            Pending::Name(name) => self.end_name(name, at, Loss::Ended),
            Pending::Defer { body, .. } => self.run_defer(body),
        }
    }

    /// What is true after leaving every block deeper than `depth`: a `break`,
    /// `continue`, `return` or `lend`. The lines after this one are not
    /// reached.
    pub(crate) fn leave(&mut self, depth: usize, at: At) -> State {
        let here = self.state.clone();
        let blocks = self.blocks.clone();
        while self.blocks.len() > depth {
            self.end_block(at);
            let open = self.blocks.len();
            let ended = self.task_scopes.iter().filter(|tasks| tasks.depth > open);
            for tasks in ended {
                self.state.end_loans_of(tasks.holder);
            }
        }
        self.blocks = blocks;
        let after = std::mem::replace(&mut self.state, here);
        self.state.unreachable = true;
        after
    }

    /// Walks a `defer`'s body where it runs.
    pub(crate) fn run_defer(&mut self, body: ExprId) {
        let unreachable = std::mem::replace(&mut self.state.unreachable, false);
        let loops = std::mem::take(&mut self.loops);
        let task_scopes = std::mem::take(&mut self.task_scopes);
        self.eval_body(body, &Want::look());
        self.loops = loops;
        self.task_scopes = task_scopes;
        self.state.unreachable = unreachable;
    }

    pub(crate) fn end_name(&mut self, name: NameId, at: At, loss: Loss) {
        if self.state.gone(name).is_none() {
            let var = self.var(name).clone();
            let lent = self
                .state
                .loans
                .iter()
                .find(|loan| loan.path.root == name && loan.holder != Holder::Name(name))
                .map(|loan| (loan.to.clone(), loan.mutable));
            if let Some((to, for_change)) = lent {
                self.report(
                    at,
                    Problem::Lent {
                        place: var.name.to_string(),
                        to,
                        for_change,
                    },
                );
            }
            self.state.lose(name, loss);
            self.loans_end(&var.made);
        }
        self.state.end_loans_of(Holder::Name(name));
    }

    /// An error or a cancel may leave from here.
    pub(crate) fn may_throw(&mut self) {
        if self.state.unreachable {
            return;
        }
        let state = &self.state;
        for states in &mut self.catches {
            states.push(state.clone());
        }
    }

    // Places

    /// The place an expression names. `None` when it makes a value instead.
    /// What is inside `[ ]` has to be walked apart from this
    /// ([`Self::indexes`]).
    pub(crate) fn place(&mut self, expr: ExprId) -> Option<Place> {
        let mut place = match &self.body.exprs[expr] {
            Expr::Path(segments) => self.path_place(expr, segments, usize::MAX)?,
            Expr::MemberAccess { base, member } | Expr::OptionalMemberAccess { base, member } => {
                let mut place = self.place(*base)?;
                let resolution = self.types.member_resolutions.get(&expr);
                self.enter_member(&mut place, resolution, member, self.type_of(expr))?;
                place
            }
            Expr::Index { base, .. } | Expr::OptionalIndex { base, .. } => {
                let mut place = self.place(*base)?;
                place.enter_element(Ty::Error);
                place
            }
            Expr::Upcast { base, .. } | Expr::OptionalChain { expr: base } => self.place(*base)?,
            _ => return None,
        };
        place.ty = self.type_of(expr);
        Some(place)
    }

    /// The place the first `members` members of a path lead to.
    pub(crate) fn path_place(
        &mut self,
        path: ExprId,
        segments: &[Name],
        members: usize,
    ) -> Option<Place> {
        let resolved = self.types.path_resolutions.get(&path);
        let id = match self.local(path) {
            Some(key) => *self.names.get(&key)?,
            None => {
                let base = &resolved?.base;
                let name = segments[base.written_segments() - 1].clone();
                self.global(base.global()?, name, &resolved?.base_ty)
            }
        };
        self.used.insert(id);
        let mut place = Place {
            path: Path::name(id),
            ty: resolved.map_or_else(|| self.type_of(path), |resolved| resolved.base_ty.clone()),
            frozen: false,
            written: self.var(id).name.to_string(),
        };
        if let Some(resolved) = resolved {
            let names = &segments[resolved.base.written_segments()..];
            for (member, name) in resolved.members.iter().zip(names).take(members) {
                let resolution = member.resolution.as_ref();
                self.enter_member(&mut place, resolution, name, member.ty.clone())?;
            }
        }
        Some(place)
    }

    /// Every body looks at a global by itself.
    fn global(&mut self, global: GlobalRef<'db>, name: Name, ty: &Ty) -> NameId {
        let key = NameKey::Global(global);
        if let Some(&id) = self.names.get(&key) {
            return id;
        }
        let id = self.new_var(name, Hold::Look, ty, Role::Global);
        self.names.insert(key, id);
        id
    }

    /// Steps into a member. `None` for a method, which is no place.
    fn enter_member(
        &self,
        place: &mut Place,
        resolution: Option<&MemberResolution<'db>>,
        member: &Name,
        ty: Ty,
    ) -> Option<()> {
        let mutable = self.resolved_field_is_mutable(resolution)?;
        place.enter_field(member, mutable, ty);
        Some(())
    }

    /// Whether `expr`, a member access, reads a field that can change.
    pub(crate) fn member_is_mutable(&self, expr: ExprId) -> bool {
        self.resolved_field_is_mutable(self.types.member_resolutions.get(&expr))
            .unwrap_or(false)
    }

    /// Whether a member can change after construction. `None` for a method.
    fn resolved_field_is_mutable(
        &self,
        resolution: Option<&MemberResolution<'db>>,
    ) -> Option<bool> {
        match resolution {
            Some(MemberResolution::Field { class, field }) => {
                Some(layout::class_field_is_mutable(self.db, *class, field))
            }
            Some(MemberResolution::InterfaceVirtualField {
                interface,
                field_index,
                ..
            }) => Some(layout::interface_field_is_mutable(
                self.db,
                *interface,
                *field_index as usize,
            )),
            Some(_) => None,
            // A slot of a tuple, which changes with the tuple as an element
            // does with its list. Or an error that was reported.
            None => Some(true),
        }
    }

    /// Whether the field `field` of a class or an interface can change.
    pub(crate) fn field_is_mutable(&self, ty: &Ty, field: &Name) -> bool {
        match ty {
            Ty::Class(head, _) => layout::class_ref_of(self.db, head)
                .is_some_and(|class| layout::class_field_is_mutable(self.db, class, field)),
            Ty::Interface(head, ..) => layout::interface_ref_of(self.db, head)
                .into_iter()
                .flat_map(|interface| layout::interface_requires_closure(self.db, interface))
                .any(|interface| {
                    let fields = layout::interface_field_names(self.db, interface);
                    let index = fields.iter().position(|declared| declared == field);
                    index.is_some_and(|index| {
                        layout::interface_field_is_mutable(self.db, interface, index)
                    })
                }),
            _ => false,
        }
    }

    /// The field `field` of a class: whether it can change, and its type.
    pub(crate) fn field_of(&self, ty: &Ty, field: &Name) -> (bool, Ty) {
        let Ty::Class(head, args) = self.unfold(ty) else {
            return (true, Ty::Error);
        };
        layout::class_ref_of(self.db, &head)
            .and_then(|class| {
                let ty = layout::class_field_ty(self.db, class, field)?;
                let mutable = layout::class_field_is_mutable(self.db, class, field);
                Some((mutable, instantiate(&ty, &args)))
            })
            .unwrap_or((true, Ty::Error))
    }

    /// Walks what is inside the `[ ]` of a place, each while what is in front
    /// of it is looked at.
    pub(crate) fn indexes(&mut self, expr: ExprId) {
        match &self.body.exprs[expr] {
            Expr::MemberAccess { base, .. }
            | Expr::OptionalMemberAccess { base, .. }
            | Expr::Upcast { base, .. }
            | Expr::OptionalChain { expr: base } => self.indexes(*base),
            Expr::Index { base, index } | Expr::OptionalIndex { base, index } => {
                let (base, index) = (*base, *index);
                self.indexes(base);
                let sources = self.place(base).map(|place| Source {
                    path: place.path,
                    mutable: false,
                });
                self.while_held(sources.as_slice(), |checker| {
                    checker.eval(index, &Want::look());
                });
                self.may_throw();
            }
            _ => {}
        }
    }

    pub(crate) fn may_change(&self, place: &Place) -> bool {
        let var = self.var(place.path.root);
        !place.frozen
            && match &var.role {
                Role::Captured { may_change } => may_change.iter().any(|listed| {
                    overlap(listed, &place.path.fields) && listed.len() <= place.path.fields.len()
                }),
                Role::CapturedOwn | Role::Global => false,
                Role::Local | Role::Parameter | Role::Last => var.hold != Hold::Look,
            }
    }

    /// Holds one use of a place against what is true here.
    pub(crate) fn access(&mut self, place: &Place, does: Use, at: impl Into<At>) {
        let at = at.into();
        let id = place.path.root;
        let name = self.var(id).name.clone();
        if self.after_lend {
            let source = Source {
                path: place.path.clone(),
                mutable: does != Use::Look,
            };
            self.runs_after_lend(source, at);
        }
        if let Some(gone) = self.state.gone(id) {
            let gone = gone.clone();
            self.report(at, Problem::Gone { name, gone });
            return;
        }
        let lent = self
            .state
            .loans
            .iter()
            .find(|loan| (does != Use::Look || loan.mutable) && loan.path.overlaps(&place.path))
            .map(|loan| (loan.to.clone(), loan.mutable));
        if let Some((to, for_change)) = lent {
            let place = place.written.clone();
            self.report(
                at,
                Problem::Lent {
                    place,
                    to,
                    for_change,
                },
            );
            return;
        }
        if does == Use::Change && !self.may_change(place) {
            let var = self.var(id);
            let problem = match &var.role {
                Role::Global => Problem::Global { name },
                _ if place.frozen => Problem::Frozen {
                    place: place.written.clone(),
                },
                Role::Captured { .. } => Problem::ListToChange {
                    place: place.written.clone(),
                },
                Role::CapturedOwn => Problem::OwnedByClosure { name },
                Role::Local | Role::Parameter | Role::Last => Problem::OnlyALook { name },
            };
            self.report(at, problem);
        }
    }

    /// Notes that `expr` lends `place` for change, so that it may get another
    /// value.
    pub(crate) fn lends_place(&mut self, place: &Place, expr: ExprId) {
        self.result.places.insert(expr);
        if let Expr::OptionalChain { expr: inside } = self.body.exprs[expr] {
            self.result.places.insert(inside);
        }
        self.may_replace(place);
    }

    /// What is given another value has to be somewhere, which `x?.y` may not be.
    pub(crate) fn is_somewhere(&mut self, lent: ExprId) {
        if matches!(self.body.exprs[lent], Expr::OptionalChain { .. }) {
            self.report(lent, Problem::MayBeNowhere);
        }
    }

    /// Notes that `place` may get another value, when it is all of a name.
    pub(crate) fn may_replace(&mut self, place: &Place) {
        let var = self.var(place.path.root);
        if place.path.is_whole()
            && var.stands_for_place
            && let Some(declared) = var.declared
        {
            self.result.replaced.insert(declared);
        }
    }

    /// Takes the value out of the name that `expr` is.
    pub(crate) fn give(&mut self, place: &Place, loss: Loss, expr: ExprId) {
        if self.take(place, loss, expr)
            && let Some(declared) = self.var(place.path.root).declared
        {
            self.result.ends.gives.insert(expr, declared);
        }
    }

    /// Takes the value out of a name, for something at `expr`. Whether it did.
    pub(crate) fn take(&mut self, place: &Place, loss: Loss, expr: ExprId) -> bool {
        let id = place.path.root;
        let var = self.var(id).clone();
        let problem = if var.role == Role::Global {
            Problem::Global { name: var.name }
        } else if var.hold != Hold::Own {
            Problem::NotOwned { name: var.name }
        } else if !place.path.is_whole() {
            Problem::OwnerKeepsPart {
                owner: var.name,
                place: place.written.clone(),
            }
        } else {
            self.access(place, Use::End, expr);
            let taken = !self.is_kept(id, expr);
            if taken {
                self.state.lose(id, loss);
                self.result.ends.given.extend(var.declared);
            }
            return taken;
        };
        self.report(expr, problem);
        false
    }

    // What nobody owns

    /// Runs `walk`, and notes which values nobody owns end with `at`.
    pub(crate) fn in_frame<R>(
        &mut self,
        at: At,
        parts_only: bool,
        walk: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.frames.push(Frame {
            parts_only,
            made: Vec::new(),
        });
        let result = walk(self);
        let made = self.frames.pop().expect("the frame opened here").made;
        let made = self.worth_ending(made);
        self.loans_end(&made);
        if !made.is_empty() {
            // A loop or a `defer` is walked more than once.
            add_new(self.result.ends.frames.entry(at).or_default(), made);
        }
        result
    }

    /// The end of a loan may throw, as the `defer`s that waited for it do.
    fn loans_end(&mut self, made: &[ExprId]) {
        let loans = &self.result.ends.loans;
        if made.iter().any(|expr| loans.contains(expr)) {
            self.may_throw();
        }
    }

    /// Those of `made` that may have made something with a `drop`.
    pub(crate) fn worth_ending(&self, mut made: Vec<ExprId>) -> Vec<ExprId> {
        made.retain(|expr| match &self.body.exprs[*expr] {
            _ if self.result.ends.loans.contains(expr) => true,
            // The `scope` ends the body of a task.
            Expr::Lambda(lambda) => {
                let captures = self.result.ends.captures.get(expr);
                let mut kept = captures.into_iter().flat_map(|kept| kept.values());
                lambda.kind == LambdaKind::Anonymous && kept.any(|&kept| kept == Captured::Owned)
            }
            _ => self.may_have_drop(&self.type_of(*expr)),
        });
        made
    }

    /// What ends with the name `id`.
    pub(crate) fn ended_with(&self, id: NameId) -> Ended {
        let var = self.var(id);
        Ended {
            owner: var.declared.filter(|_| var.hold == Hold::Own),
            made: self.worth_ending(var.made.clone()),
        }
    }

    /// Notes that what `made` made, in the order it ends, lasts until the
    /// statement does.
    pub(crate) fn keep(&mut self, made: &[ExprId]) {
        self.forget(made);
        if let Some(frame) = self.frames.iter_mut().rev().find(|frame| !frame.parts_only) {
            frame.made.extend(made.iter().rev());
        }
    }

    /// Someone else ends what `made` made.
    pub(crate) fn forget(&mut self, made: &[ExprId]) {
        for frame in &mut self.frames {
            frame.made.retain(|expr| !made.contains(expr));
        }
        for expr in made {
            self.result.ends.parts.remove(expr);
        }
    }

    /// Notes that the value of `part` goes into something that `rest`, which
    /// runs first, may keep from coming to be.
    pub(crate) fn keep_part_during(&mut self, part: ExprId, rest: &[ExprId]) {
        if rest.iter().all(|&expr| self.cannot_leave(expr)) || self.copies(&self.type_of(part)) {
            return;
        }
        if let Some(frame) = self.frames.last_mut() {
            frame.made.retain(|&expr| expr != part);
            frame.made.push(part);
            self.result.ends.parts.insert(part);
        }
    }

    /// Whether nothing can go wrong in `expr`, and it doesn't jump either.
    fn cannot_leave(&self, expr: ExprId) -> bool {
        match &self.body.exprs[expr] {
            Expr::Literal(_)
            | Expr::ByteStringLiteral(_)
            | Expr::Null
            | Expr::Path(_)
            | Expr::QualifiedPath { .. }
            | Expr::Lambda(_) => true,
            Expr::MemberAccess { base, .. } | Expr::Upcast { base, .. } => self.cannot_leave(*base),
            _ => false,
        }
    }

    /// Whether something still needs the name to the end of its block, which
    /// is then an error.
    pub(crate) fn is_kept(&mut self, id: NameId, at: impl Into<At>) -> bool {
        let var = self.var(id).clone();
        if var.role == Role::Last {
            self.report(at, Problem::LastOwner { name: var.name });
            return true;
        }
        let needed = self.needed_by_defer(id);
        if needed {
            self.report(at, Problem::DeferNeeds { name: var.name });
        }
        needed
    }

    fn needed_by_defer(&self, id: NameId) -> bool {
        self.blocks
            .iter()
            .flatten()
            .any(|pending| matches!(pending, Pending::Defer { uses, .. } if uses.contains(&id)))
    }

    /// Uses a place for what `want` says.
    pub(crate) fn use_place(&mut self, place: &Place, want: &Want, expr: ExprId) -> Value {
        let id = place.path.root;
        let var = self.var(id).clone();
        let is_new = want.is_own() || want.leaves.is_some() && want.hold != Hold::Mut;
        if is_new && self.copies(&place.ty) {
            self.access(place, Use::Look, expr);
            return Value::new();
        }
        let leaves = want.leaves.is_some_and(|depth| var.depth >= depth)
            && place.path.is_whole()
            && var.role == Role::Local;
        if want.is_own() || leaves && var.hold == Hold::Own {
            self.give(place, Loss::Given(want.taker.clone()), expr);
            let mut value = Value::new();
            if !want.is_own() {
                value.made.push(expr);
                self.keep(&value.made);
            }
            return value;
        }
        let mutable = want.hold == Hold::Mut;
        self.access(place, if mutable { Use::Change } else { Use::Look }, expr);
        if mutable {
            self.lends_place(place, expr);
        }
        // Its name ends with the block, so it passes on what it holds.
        if leaves {
            if var.holds_loan {
                self.report(expr, Problem::LoanEnds { name: var.name });
            }
            self.keep(&var.made);
            return Value {
                sources: self.sources_of(id),
                mutable: var.hold == Hold::Mut,
                made: var.made,
                ..Value::default()
            };
        }
        Value {
            sources: vec![Source {
                path: place.path.clone(),
                mutable,
            }],
            mutable,
            ..Value::default()
        }
    }

    /// The want of a block's last expression.
    pub(crate) fn leaving(&self, want: &Want) -> Want {
        Want {
            leaves: want.leaves.or(Some(self.blocks.len())),
            ..want.clone()
        }
    }

    // `binding_lifetime`

    /// What may be done with a place here. Asking doesn't use it.
    pub(crate) fn lifetime(&self, place: &Place) -> BindingLifetime {
        let id = place.path.root;
        let var = self.var(id);
        if let Some(gone) = self.state.gone(id) {
            return BindingLifetime {
                level: BindingLevel::DoesNotExist,
                depends_on: Vec::new(),
                reason: Some(gone.to_string()),
            };
        }
        let kept = var.role == Role::Last || self.needed_by_defer(id);
        let mut level = if !self.may_change(place) {
            BindingLevel::Borrows
        } else if var.hold == Hold::Own && place.path.is_whole() && !kept {
            BindingLevel::Owns
        } else {
            BindingLevel::BorrowMut
        };
        let mut reason = None;
        for loan in &self.state.loans {
            if loan.path.overlaps(&place.path) {
                let most = if loan.mutable {
                    BindingLevel::Blocked
                } else {
                    BindingLevel::Borrows
                };
                let for_change = if loan.mutable { " for change" } else { "" };
                level = level.min(most);
                reason.get_or_insert_with(|| format!("lent to {}{for_change}", loan.to));
            }
        }
        BindingLifetime {
            level,
            depends_on: self
                .state
                .loans_of(Holder::Name(id))
                .map(|loan| self.written(&loan.path))
                .collect(),
            reason,
        }
    }

    /// A path as `depends_on` shows it: `cart.items[..]`.
    pub(crate) fn written(&self, path: &Path) -> String {
        let mut written = self.var(path.root).name.to_string();
        for field in &path.fields {
            written.push('.');
            written.push_str(field);
        }
        if path.element {
            written.push_str("[..]");
        }
        written
    }
}

/// Adds each of `more` that `exprs` doesn't have.
fn add_new(exprs: &mut Vec<ExprId>, more: Vec<ExprId>) {
    for expr in more {
        if !exprs.contains(&expr) {
            exprs.push(expr);
        }
    }
}

/// `ty` as a field of a class, with the class's type arguments filled in.
pub(crate) fn instantiate(ty: &Ty, args: &[Ty]) -> Ty {
    let args: Vec<interned::Ty> = args.iter().map(interned::Ty::from_plain).collect();
    interned::ClosedTy::try_from(substitute_params(&interned::Ty::from_plain(ty), &args))
        .map_or(Ty::Error, |ty| ty.to_plain())
}
