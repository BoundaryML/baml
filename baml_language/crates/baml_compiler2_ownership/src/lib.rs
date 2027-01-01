//! The ownership check: who owns each value, what is borrowed from it, and
//! until when.
//!
//! The rules are in `docs/ownership/ownership.md`. The check walks a body in
//! the order it runs, after its types are known and before it is compiled.
//! It keeps two things ([`state::State`]): which names lost their value, and
//! which places are lent to whom. Every use of a name is held against both.
//! Ownership is never part of a type.

mod call;
mod check;
mod closure;
mod error;
mod expr;
mod lend;
mod literal;
mod pattern;
mod place;
mod state;
mod stmt;

use baml_base::SourceFile;
use baml_compiler2_ast::{ExprId, PatId, StmtId};
use baml_compiler2_hir::{body::BodyOwnerId, scope::FileScopeId};
use baml_type::Ty;
pub use check::At;
pub use error::OwnershipError;
use rustc_hash::{FxHashMap, FxHashSet};

/// The most that may be done with a name on one line, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BindingLevel {
    /// Nothing: it was given away or dropped.
    DoesNotExist,
    /// Nothing, until a borrow of it ends.
    Blocked,
    Borrows,
    BorrowMut,
    Owns,
}

/// The value of one `binding_lifetime x`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingLifetime {
    pub level: BindingLevel,
    /// The places `x` borrows from.
    pub depends_on: Vec<String>,
    /// What is in the way, when something is.
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipDiagnostic {
    pub at: At,
    pub error: OwnershipError,
}

/// Where a name was declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Declared {
    Pattern(PatId),
    /// The parameter at this index of the function or closure with this scope.
    Parameter(FileScopeId, usize),
}

/// What the check found out about one body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnershipResult {
    pub diagnostics: Vec<OwnershipDiagnostic>,
    /// The value of each `binding_lifetime` expression.
    pub lifetimes: FxHashMap<ExprId, BindingLifetime>,
    /// The arguments for `mut` parameters, each with the parameter's type. What
    /// a method is called on is not one.
    pub lent_for_change: FxHashMap<ExprId, Ty>,
    /// The expressions that lend a place for change: what is assigned to the
    /// borrow is assigned to the place.
    pub places: FxHashSet<ExprId>,
    /// The names that borrow for change and may get another value: an
    /// assignment to one, or a call that may assign to it, is more than a
    /// change inside its value.
    pub replaced: FxHashSet<Declared>,
    /// Who has something lent for change that stays lent after the function that
    /// got it is done: it is what that function lends.
    pub still_lent: FxHashSet<LentTo>,
    /// The names a `drop x;` ends.
    pub dropped: FxHashSet<Declared>,
    pub ends: Ends,
}

/// Who borrows something for change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LentTo {
    Name(Declared),
    /// The function that is called with this argument.
    Argument(ExprId),
}

/// Who has to end which value: every value that may have something with a
/// `drop` in it and whose owner is in this body. Empty in a file that isn't
/// checked yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ends {
    /// The names that own their value.
    pub owners: FxHashSet<Declared>,
    /// The owners that give their value away on some path.
    pub given: FxHashSet<Declared>,
    /// The parameter of a `drop`. What is inside it ends after the body.
    pub last: Option<Declared>,
    /// The expressions that are an owner and give its value away.
    pub gives: FxHashMap<ExprId, Declared>,
    /// The patterns that take the value they are held against.
    pub takes: FxHashMap<PatId, Ended>,
    /// The patterns that take a value apart. What they leave ends right away.
    pub apart: FxHashSet<PatId>,
    /// The patterns with an `else` that are held against a value nobody named:
    /// it ends when they don't fit.
    pub unfit: FxHashSet<PatId>,
    /// The objects a literal takes apart with `...`.
    pub spreads: FxHashSet<ExprId>,
    /// The futures of which nobody gets the result when the task that waits for
    /// it is cancelled.
    pub awaited: FxHashSet<ExprId>,
    /// What a literal replaces again: a field with a `...` after it, or an
    /// entry of the map literals in here.
    pub overwritten: FxHashSet<ExprId>,
    /// What a loop takes the elements of.
    pub loops: FxHashSet<ExprId>,
    /// The values that leave a block for good. A cleanup of that block that
    /// fails is where they end.
    pub passing: FxHashSet<ExprId>,
    /// Whether the errors that were on their way when the cleanup for them
    /// failed end where the new one is caught.
    pub lost_errors: bool,
    /// The names in a `drop x;`.
    pub drops: FxHashMap<ExprId, Ended>,
    /// The assignments that put a value in the place of another one.
    pub replaces: FxHashSet<StmtId>,
    /// The names that borrow something nobody owns, each with the expressions
    /// that made it, in the order the values end.
    pub held: FxHashMap<Declared, Vec<ExprId>>,
    /// What else ends with a statement, a pass of a loop, or the last
    /// expression of a body: the expressions that made the values. They end in
    /// reverse.
    pub frames: FxHashMap<At, Vec<ExprId>>,
    /// The expressions in `frames` whose value goes into a call or a literal.
    /// It ends with the statement only when that never comes to be.
    pub parts: FxHashSet<ExprId>,
    /// The calls that hand back a loan, whose end may have something to do.
    pub loans: FxHashSet<ExprId>,
    /// Those of `loans` that are over right after the call: a copy of what was
    /// lent is enough.
    pub copied: FxHashSet<ExprId>,
    /// The expressions that made what a `lend` keeps alive: it ends with the
    /// loan, not with the statement.
    pub lent: FxHashSet<ExprId>,
    /// The names a closure or a task has a value of its own for.
    pub captures: FxHashMap<ExprId, FxHashMap<Declared, Captured>>,
}

/// How a closure or a task has the value of a name from outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Captured {
    /// It copied the value, so it doesn't see the name change.
    Copied,
    /// It owns the value, which has something to end.
    Owned,
}

/// What a name has, before it is taken or dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ended {
    /// The owner, when the name is one.
    pub owner: Option<Declared>,
    /// The expressions that made what the name keeps alive.
    pub made: Vec<ExprId>,
}

/// The ownership check of one body. Empty for a body with a type error: what
/// its lines do isn't known.
pub fn ownership<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db OwnershipResult {
    ownership_of(db, owner, ())
}

/// The unit argument makes salsa intern the key: a tracked function of one
/// argument needs a salsa struct, which `BodyOwnerId` is not.
#[salsa::tracked(returns(ref))]
fn ownership_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    _unit: (),
) -> OwnershipResult {
    check::Checker::new(db, owner)
        .map(check::Checker::run)
        .unwrap_or_default()
}

/// Whether the bodies of `file` follow the rules yet. Until the library and
/// the tests are moved over, a file says so on a line of its own.
pub fn is_checked(db: &dyn baml_compiler2_hir::Db, file: SourceFile) -> bool {
    file.text(db)
        .lines()
        .any(|line| line == "// ownership: checked")
}
