//! Who holds a value, as the compiler's layers pass it along. What the words
//! mean is in `docs/ownership/ownership.md`.

use std::fmt;

use baml_words::{LENDS, MUT, ONCE, OWN};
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

impl Hold {
    /// The word written in front of a parameter, `None` for a look.
    pub const fn word(self) -> Option<&'static str> {
        match self {
            Self::Look => None,
            Self::Mut => Some(MUT),
            Self::Own => Some(OWN),
        }
    }
}

impl From<Hold> for CallKind {
    /// Who may call a function that keeps a value and does this with it.
    fn from(hold: Hold) -> Self {
        match hold {
            Hold::Look => Self::Shared,
            Hold::Mut => Self::Mut,
            Hold::Own => Self::Once,
        }
    }
}

impl CallKind {
    /// The word written in front of a function type, `None` when anyone may
    /// call it.
    pub const fn word(self) -> Option<&'static str> {
        match self {
            Self::Shared => None,
            Self::Mut => Some(MUT),
            Self::Once => Some(ONCE),
        }
    }
}

/// The word and a space, to write in front of a parameter or a function type.
fn write_word(f: &mut fmt::Formatter<'_>, word: Option<&str>) -> fmt::Result {
    word.map_or(Ok(()), |word| write!(f, "{word} "))
}

impl Hold {
    /// An unnamed parameter of a function type: `mut Item`. The word in
    /// `mut (int) -> void` says who may call that function, so a function type
    /// after a word gets parentheses: `mut ((int) -> void)`.
    pub fn unnamed(self, ty: &str, is_function: bool) -> String {
        if is_function && self != Self::Look {
            format!("{self}({ty})")
        } else {
            format!("{self}{ty}")
        }
    }
}

/// What goes in front of a parameter: nothing for a look.
impl fmt::Display for Hold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_word(f, self.word())
    }
}

/// What goes in front of a function type: nothing when anyone may call it.
impl fmt::Display for CallKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_word(f, self.word())
    }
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

impl<R: Ord> Lends<R> {
    /// The clause in the one order that makes equal clauses compare equal:
    /// what it lists is a set.
    #[must_use]
    pub fn sorted(mut self) -> Self {
        self.places
            .sort_by(|a, b| (&a.root, &a.fields, a.mutable).cmp(&(&b.root, &b.fields, b.mutable)));
        self.places.dedup();
        self
    }
}

impl Lends<u32> {
    /// The clause of the same function with its parameters in another order:
    /// `written_at[new]` is where the parameter now at `new` was.
    #[must_use]
    pub fn reordered(mut self, written_at: &[u32]) -> Self {
        for place in &mut self.places {
            if let Some(new) = (0u32..)
                .zip(written_at)
                .find_map(|(new, old)| (*old == place.root).then_some(new))
            {
                place.root = new;
            }
        }
        self.sorted()
    }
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

/// The clause as it is written: `lends mut { mut cart.items }`.
impl<R: fmt::Display> fmt::Display for Lends<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{LENDS} ")?;
        if self.mutable {
            write!(f, "{MUT} ")?;
        }
        f.write_str("{")?;
        for (index, place) in self.places.iter().enumerate() {
            f.write_str(if index == 0 { " " } else { ", " })?;
            if place.mutable {
                write!(f, "{MUT} ")?;
            }
            place.fmt(f)?;
        }
        f.write_str(if self.places.is_empty() { "}" } else { " }" })
    }
}
