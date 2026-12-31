//! The interfaces a type can implement because of what it is made of, with no
//! block to say so: no block can name every tuple, every enum or every union.

use borsh::{BorshDeserialize, BorshSerialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Derivable {
    /// `baml.ops.Compare`, for a tuple whose every element has it.
    Compare,
    /// `baml.Clone`, for every enum, and for a union whose every member has it.
    Clone,
}

impl Derivable {
    /// The method of the interface that [`Self::helper`] implements.
    pub const fn method(self) -> &'static str {
        match self {
            Self::Compare => "cmp",
            Self::Clone => baml_words::CLONE_METHOD,
        }
    }

    /// The function in the root of package `baml` that is the method of every
    /// value whose own type derives the interface. A union has no values of its
    /// own, so it needs none.
    pub const fn helper(self) -> &'static str {
        match self {
            Self::Compare => "_compare_structural_default",
            Self::Clone => "_clone_unchanging",
        }
    }

    /// How a program's interface object says it: 0 is an interface that nothing
    /// derives.
    pub fn code(derivable: Option<Self>) -> u8 {
        match derivable {
            None => 0,
            Some(Self::Compare) => 1,
            Some(Self::Clone) => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<Self> {
        [Self::Compare, Self::Clone]
            .into_iter()
            .find(|derivable| Self::code(Some(*derivable)) == code)
    }
}
