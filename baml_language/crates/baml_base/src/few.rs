//! Names in a message that could have any number of them.

use std::fmt;

/// The first names and how many there are besides: `a, b, c and 12 more`.
///
/// For a message that says what happened. Not for names that the user has to
/// choose from or add, because those have to be complete.
pub fn few<T: fmt::Display>(names: &[T]) -> Few<'_, T> {
    Few { names, shown: 3 }
}

/// See [`few`].
#[derive(Debug, Clone, Copy)]
pub struct Few<'a, T> {
    names: &'a [T],
    shown: usize,
}

impl<T> Few<'_, T> {
    /// Shows up to `shown` names.
    #[must_use]
    pub fn up_to(mut self, shown: usize) -> Self {
        self.shown = shown;
        self
    }
}

impl<T: fmt::Display> fmt::Display for Few<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (shown, more) = self.names.split_at(self.shown.min(self.names.len()));
        for (index, name) in shown.iter().enumerate() {
            if index > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{name}")?;
        }
        if !more.is_empty() {
            write!(f, " and {} more", more.len())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::few;

    #[test]
    fn only_long_lists_are_cut() {
        let names = ["a", "b", "c", "d", "e"];
        assert_eq!(few(&names[..0]).to_string(), "");
        assert_eq!(few(&names[..1]).to_string(), "a");
        assert_eq!(few(&names[..3]).to_string(), "a, b, c");
        assert_eq!(few(&names).to_string(), "a, b, c and 2 more");
        assert_eq!(few(&names).up_to(4).to_string(), "a, b, c, d and 1 more");
    }
}
