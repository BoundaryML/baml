//! What is true on one line: which names are gone, and what is lent to whom.

use std::fmt;

use baml_base::Name;
use baml_words::SCOPE;

use crate::place::{NameId, Path};

/// Who a value was given to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Taker {
    Name(Name),
    /// A function, a class or a keyword, as written.
    Written(String),
    List,
    /// A pattern that takes something apart.
    Pattern,
    Loop,
    Closure,
    Caller,
    Error,
    Assignment,
}

impl fmt::Display for Taker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => write!(f, "`{name}`"),
            Self::Written(name) => write!(f, "`{name}`"),
            Self::List => f.write_str("the list"),
            Self::Pattern => f.write_str("this pattern"),
            Self::Loop => f.write_str("the loop"),
            Self::Closure => f.write_str("the closure"),
            Self::Caller => f.write_str("the caller"),
            Self::Error => f.write_str("the error"),
            Self::Assignment => f.write_str("an assignment"),
        }
    }
}

/// How a name lost its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Loss {
    Given(Taker),
    TakenApart,
    Dropped,
    /// Its block ended.
    Ended,
}

/// Why a name can't be used any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Gone {
    pub(crate) loss: Loss,
    /// Only some of the paths to this line lose it.
    pub(crate) maybe: bool,
}

/// "was given to" and who has it now, after the name.
impl fmt::Display for Gone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.maybe { "may have been " } else { "was " })?;
        match &self.loss {
            Loss::Given(taker) => write!(f, "given to {taker}"),
            Loss::TakenApart => f.write_str("taken apart"),
            Loss::Dropped => f.write_str("dropped"),
            Loss::Ended => f.write_str("ended"),
        }
    }
}

/// Who holds a loan, to find the loans that end with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holder {
    Name(NameId),
    /// Something without a name: a call, a loop, the tasks of a scope.
    Unnamed(u32),
}

/// Who a loan is to, for messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Borrower {
    Name(Name),
    Call,
    Object,
    List,
    Loop,
    Task,
    /// The value a block or an operator is about to use.
    Value,
}

impl fmt::Display for Borrower {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(name) => write!(f, "`{name}`"),
            Self::Call => f.write_str("this call"),
            Self::Object => f.write_str("this object"),
            Self::List => f.write_str("this list"),
            Self::Loop => f.write_str("the loop"),
            Self::Task => write!(f, "a task until the `{SCOPE}` ends"),
            Self::Value => f.write_str("the value in front of it"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Loan {
    pub(crate) path: Path,
    pub(crate) mutable: bool,
    pub(crate) holder: Holder,
    pub(crate) to: Borrower,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct State {
    /// By [`NameId`]. A name past the end is not gone.
    pub(crate) gone: Vec<Option<Gone>>,
    pub(crate) loans: Vec<Loan>,
    /// Nothing gets here: an earlier line leaves.
    pub(crate) unreachable: bool,
}

impl State {
    pub(crate) fn gone(&self, name: NameId) -> Option<&Gone> {
        self.gone.get(name.0 as usize)?.as_ref()
    }

    pub(crate) fn lose(&mut self, name: NameId, loss: Loss) {
        let index = name.0 as usize;
        if self.gone.len() <= index {
            self.gone.resize(index + 1, None);
        }
        self.gone[index] = Some(Gone { loss, maybe: false });
    }

    pub(crate) fn end_loans_of(&mut self, holder: Holder) {
        self.loans.retain(|loan| loan.holder != holder);
    }

    /// The loans `holder` has.
    pub(crate) fn loans_of(&self, holder: Holder) -> impl Iterator<Item = &Loan> {
        self.loans.iter().filter(move |loan| loan.holder == holder)
    }

    /// What is true where this path and `other` meet: whatever either lost is
    /// gone, and whatever either lent is lent.
    pub(crate) fn join(&mut self, other: State) {
        if other.unreachable {
            return;
        }
        if self.unreachable {
            *self = other;
            return;
        }
        let len = self.gone.len().max(other.gone.len());
        self.gone.resize(len, None);
        let theirs = other.gone.into_iter().chain(std::iter::repeat(None));
        for (ours, theirs) in self.gone.iter_mut().zip(theirs) {
            match (ours, theirs) {
                (Some(ours), Some(theirs)) => ours.maybe |= theirs.maybe,
                (Some(gone), None) => gone.maybe = true,
                (ours @ None, Some(gone)) => {
                    *ours = Some(Gone {
                        maybe: true,
                        ..gone
                    });
                }
                (None, None) => {}
            }
        }
        self.add_loans(other.loans);
    }

    pub(crate) fn add_loans(&mut self, loans: impl IntoIterator<Item = Loan>) {
        for loan in loans {
            if !self.loans.contains(&loan) {
                self.loans.push(loan);
            }
        }
    }

    /// Whether `other` says nothing new about the first `names` names, and
    /// has no loan this doesn't have.
    pub(crate) fn covers(&self, other: &State, names: usize) -> bool {
        other.unreachable
            || (0..u32::try_from(names).expect("a body's names fit u32"))
                .map(NameId)
                .all(|name| other.gone(name).is_none() || self.gone(name).is_some())
                && other.loans.iter().all(|loan| self.loans.contains(loan))
    }
}
