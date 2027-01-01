//! What can be wrong, and what each says to the user.

use std::fmt;

use baml_base::Name;
use baml_compiler_diagnostics::DiagnosticId;
use baml_words::{BORROW, DROP, GLOBAL, LAST, LEND, LENDS, MUT, OWN, SCOPE};

use crate::state::{Borrower, Gone, Taker};

/// An error of the ownership check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnershipError(pub(crate) Problem);

/// Places and names are as the user writes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Problem {
    /// The name has no value any more.
    Gone { name: Name, gone: Gone },
    /// Someone else holds the place, and this use gets in their way.
    Lent {
        place: String,
        to: Borrower,
        for_change: bool,
    },
    /// Giving away what is only borrowed.
    NotOwned { name: Name },
    /// Giving away a part by naming it.
    OwnerKeepsPart { owner: Name, place: String },
    /// Changing something through a look.
    OnlyALook { name: Name },
    /// Changing, giving away or dropping a global.
    Global { name: Name },
    /// Changing a field without `mut`, or something inside one.
    Frozen { place: String },
    /// A result without a name that can only be looked at.
    ResultIsALook,
    /// A part of what may be `null`, lent for change.
    MayBeNowhere,
    /// Something that lives on would hold a borrow.
    KeepsABorrow { taker: Taker },
    /// A list under `borrow mut` can't hold borrows.
    ListOfBorrowsCanChange,
    /// A `mut` field filled from a look, in an object that can change.
    FieldNeedsMut { field: Name, place: Option<String> },
    /// An object whose class has a `drop`, made of borrows.
    DropNeedsAllParts { class: String, part: String },
    /// Taking apart an object whose class has a `drop`.
    TakesApartADrop { class: String },
    /// Keeping a piece of a value without a name.
    NeedsAName,
    /// A borrow would leave the block that owns its source.
    SourceEnds { name: Name },
    /// A loan with cleanup would leave the block that holds it.
    LoanEnds { name: Name },
    /// An argument the function keeps, without `own`.
    WriteOwn { function: String, place: String },
    /// An argument the function changes, without `mut`.
    WriteMut { function: String, place: String },
    /// A word in front of an argument that the function doesn't ask for.
    NeedlessWord {
        function: String,
        word: &'static str,
        place: String,
    },
    /// A pending `defer` uses the name.
    DeferNeeds { name: Name },
    /// The `last self` of a `drop`.
    LastOwner { name: Name },
    /// A closure changes a name it doesn't list.
    ListToChange { place: String },
    /// A closure uses more of a name than the part it lists.
    UsesMoreThanListed { place: String },
    /// A task borrows a name its `scope` ends first.
    EndsBeforeTask { name: Name },
    /// A `spawn` that no `scope` of its function waits for.
    SpawnWithoutScope,
    /// Owning a closure that borrows.
    ClosureBorrows,
    /// Changing what a closure owns.
    OwnedByClosure { name: Name },
    /// Capturing a part of a name with `own`.
    CapturesAPart { name: Name },
    /// Returning from a function with a `lends` clause.
    ReturnsInsteadOfLending,
    /// `lend` in a function without a clause.
    NoClause,
    /// Lending something the clause doesn't list.
    NotInClause { place: String, mutable: bool },
    /// What runs after a loan touches something the clause doesn't list.
    CleanupNotInClause { place: String, mutable: bool },
    /// Lending a look where the clause promises a changeable result.
    LendsALook,
}

impl OwnershipError {
    pub fn id(&self) -> DiagnosticId {
        match self.0 {
            Problem::Gone { .. } => DiagnosticId::GivenAway,
            Problem::Lent { .. } | Problem::DeferNeeds { .. } => DiagnosticId::Lent,
            Problem::NotOwned { .. }
            | Problem::OwnerKeepsPart { .. }
            | Problem::KeepsABorrow { .. }
            | Problem::LastOwner { .. }
            | Problem::ClosureBorrows
            | Problem::CapturesAPart { .. }
            | Problem::DropNeedsAllParts { .. }
            | Problem::TakesApartADrop { .. } => DiagnosticId::NotGiven,
            Problem::OnlyALook { .. }
            | Problem::Global { .. }
            | Problem::Frozen { .. }
            | Problem::ResultIsALook
            | Problem::MayBeNowhere
            | Problem::ListOfBorrowsCanChange
            | Problem::FieldNeedsMut { .. }
            | Problem::ListToChange { .. }
            | Problem::UsesMoreThanListed { .. }
            | Problem::OwnedByClosure { .. } => DiagnosticId::NotChangeable,
            Problem::WriteOwn { .. } | Problem::WriteMut { .. } | Problem::NeedlessWord { .. } => {
                DiagnosticId::ArgumentWord
            }
            Problem::NeedsAName
            | Problem::SourceEnds { .. }
            | Problem::LoanEnds { .. }
            | Problem::EndsBeforeTask { .. } => DiagnosticId::EndsTooSoon,
            Problem::SpawnWithoutScope => DiagnosticId::SpawnWithoutScope,
            Problem::ReturnsInsteadOfLending
            | Problem::NoClause
            | Problem::NotInClause { .. }
            | Problem::CleanupNotInClause { .. }
            | Problem::LendsALook => DiagnosticId::InvalidLend,
        }
    }
}

impl fmt::Display for OwnershipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// `mut ` in front of a place that is lent for change.
fn mut_word(mutable: bool) -> String {
    if mutable {
        format!("{MUT} ")
    } else {
        String::new()
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone { name, gone } => write!(f, "`{name}` {gone}"),
            Self::Lent {
                place,
                to,
                for_change,
            } => {
                let for_change = if *for_change { " for change" } else { "" };
                write!(f, "`{place}` is lent to {to}{for_change}")
            }
            Self::NotOwned { name } => write!(f, "`{name}` is borrowed, not owned"),
            Self::OwnerKeepsPart { owner, place } => {
                write!(f, "`{owner}` still owns `{place}`; remove it, or clone it")
            }
            Self::OnlyALook { name } => {
                write!(f, "`{name}` can only be looked at here; ask for it with `{MUT}`")
            }
            Self::Global { name } => {
                write!(f, "`{name}` is a `{GLOBAL}`, which can only be looked at")
            }
            Self::Frozen { place } => write!(
                f,
                "`{place}` can't change: only a field marked `{MUT}` does, and only inside fields that do"
            ),
            Self::ResultIsALook => f.write_str("this result can only be looked at"),
            Self::MayBeNowhere => f.write_str(
                "there may be nothing here to change; check for `null` before you lend a part",
            ),
            Self::KeepsABorrow { taker } => {
                write!(f, "this is borrowed, and {taker} would keep it; clone it")
            }
            Self::ListOfBorrowsCanChange => write!(
                f,
                "a list that can change owns its elements; write `{OWN}`, or clone this one"
            ),
            Self::FieldNeedsMut { field, place } => {
                write!(f, "`{field}` can change, and this can only be looked at")?;
                place
                    .as_ref()
                    .map_or(Ok(()), |place| write!(f, "; write `{MUT} {place}`"))
            }
            Self::DropNeedsAllParts { class, part } => {
                write!(f, "`{class}` has a `{DROP}`, so it has to own `{part}`")
            }
            Self::TakesApartADrop { class } => write!(
                f,
                "`{class}` has a `{DROP}`, so it can't be taken apart; borrow its parts"
            ),
            Self::NeedsAName => f.write_str(
                "this is a piece of something without a name, which ends on this line; name that first",
            ),
            Self::SourceEnds { name } => write!(
                f,
                "`{name}` ends here, and this value borrows from it; declare `{name}` outside this block"
            ),
            Self::LoanEnds { name } => write!(
                f,
                "what `{name}` holds ends here; declare `{name}` outside this block"
            ),
            Self::WriteOwn { function, place } => {
                write!(f, "`{function}` keeps `{place}`; write `{OWN} {place}`")
            }
            Self::WriteMut { function, place } => {
                write!(f, "`{function}` changes `{place}`; write `{MUT} {place}`")
            }
            Self::NeedlessWord {
                function,
                word,
                place,
            } => {
                let does = if *word == OWN { "keep" } else { "change" };
                write!(f, "`{function}` doesn't {does} `{place}`; leave out `{word}`")
            }
            Self::DeferNeeds { name } => write!(f, "a `defer` above still needs `{name}`"),
            Self::LastOwner { name } => {
                write!(f, "`{LAST} {name}` can't be given away: it ends here")
            }
            Self::ListToChange { place } => {
                write!(f, "a closure lists what it changes; write `|{MUT} {place}|`")
            }
            Self::UsesMoreThanListed { place } => {
                write!(f, "the closure uses `{place}`, which is more than it lists")
            }
            Self::EndsBeforeTask { name } => write!(
                f,
                "`{name}` ends before the task might; give it with `|{OWN} {name}|`, or declare it outside the `{SCOPE}`"
            ),
            Self::SpawnWithoutScope => write!(
                f,
                "nothing here waits for this task; put `{SCOPE} {{ ... }}` around it, in the same function"
            ),
            Self::ClosureBorrows => write!(
                f,
                "this closure borrows, so nothing can own it; name it with `{BORROW}`, or capture with `{OWN}`"
            ),
            Self::OwnedByClosure { name } => write!(
                f,
                "the closure owns `{name}`, which can't change since it may be called again"
            ),
            Self::CapturesAPart { name } => {
                write!(f, "`{OWN}` captures a whole name; write `{OWN} {name}`")
            }
            Self::ReturnsInsteadOfLending => write!(
                f,
                "this function has a `{LENDS}` clause; write `{LEND}` in front of its result"
            ),
            Self::NoClause => write!(
                f,
                "`{LEND}` needs a `{LENDS}` clause in the function's signature"
            ),
            Self::NotInClause { place, mutable } => write!(
                f,
                "this lends `{place}`; add `{}{place}` to `{LENDS}`",
                mut_word(*mutable)
            ),
            Self::CleanupNotInClause { place, mutable } => write!(
                f,
                "this runs after the loan ends; add `{}{place}` to `{LENDS}`",
                mut_word(*mutable)
            ),
            Self::LendsALook => write!(
                f,
                "this can only be looked at, and the signature says `{LENDS} {MUT}`"
            ),
        }
    }
}
