//! Who holds a value, as the compiler's layers pass it along. What the words
//! mean is in `docs/ownership/ownership.md`.

use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};

use crate::Name;

/// What a name may do with the value it stands for. Each may do everything
/// the ones before it may.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum Hold {
    /// Look at it. A parameter with no word in front of it.
    Look,
    /// Look at it and change it.
    Mut,
    /// Give it away as well.
    Own,
}

/// Who may call a function. Each stands in for the ones after it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub enum CallKind {
    /// Anyone, many at once.
    Shared,
    /// One caller at a time: a call changes what the function holds.
    Mut,
    /// Its owner, one time: a call uses the function up.
    Once,
}

/// One place in a `lends` clause: a parameter, or a field inside one.
///
/// `R` names the parameter: by name in a declaration, by position in a type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct LentPlace<R> {
    /// The result may change this place.
    pub mutable: bool,
    pub root: R,
    pub fields: Vec<Name>,
}

/// A `lends` clause: what stays borrowed while the caller has the result.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct Lends<R> {
    /// `lends mut`: the caller may change the result.
    pub mutable: bool,
    /// Empty when nothing of the caller's is borrowed.
    pub places: Vec<LentPlace<R>>,
}

impl<R> Lends<R> {
    /// The same clause with its parameters named another way.
    pub fn try_map_roots<S, E>(
        &self,
        mut root: impl FnMut(&R) -> Result<S, E>,
    ) -> Result<Lends<S>, E> {
        Ok(Lends {
            mutable: self.mutable,
            places: self
                .places
                .iter()
                .map(|place| {
                    Ok(LentPlace {
                        mutable: place.mutable,
                        root: root(&place.root)?,
                        fields: place.fields.clone(),
                    })
                })
                .collect::<Result<_, E>>()?,
        })
    }
}

impl<R: fmt::Display> fmt::Display for LentPlace<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.root)?;
        self.fields
            .iter()
            .try_for_each(|field| write!(f, ".{field}"))
    }
}
