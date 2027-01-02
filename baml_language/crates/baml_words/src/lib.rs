//! The spelling of every BAML word that ownership introduces.
//!
//! None of these words is final, so each is written once, here. The lexer,
//! the type checker and every message use the constant: it works as a match
//! pattern, as `{OWN}` in a format string, and as a named argument of a
//! `thiserror` attribute (`#[error("… `{word}` …", word = OWN)]`).
//! The test in `spelled_once` finds a word that is spelled out elsewhere.

#[cfg(test)]
mod spelled_once;

/// Declares a constant for each word, and the list of them all.
macro_rules! words {
    (
        $(#[$list_doc:meta])*
        $list:ident:
        $($(#[$doc:meta])* $name:ident = $word:literal;)+
    ) => {
        $($(#[$doc])* pub const $name: &str = $word;)+

        $(#[$list_doc])*
        pub const $list: &[&str] = &[$($name),+];
    };
}

words! {
    /// Every keyword. Each is contextual: a name wherever the grammar gives it
    /// no meaning.
    KEYWORDS:
    OWN = "own";
    BORROW = "borrow";
    MUT = "mut";
    LENDS = "lends";
    LEND = "lend";
    LAST = "last";
    SCOPE = "scope";
    GLOBAL = "global";
    GLOBAL_SPAWN = "global_spawn";
    BINDING_LIFETIME = "binding_lifetime";
    DROP = "drop";
    ONCE = "once";
}

words! {
    /// Every name in the `baml` package that the compiler refers to.
    NAMES:
    /// The interface of a class with a finalizer.
    DROP_INTERFACE = "Drop";
    /// The method of [`DROP_INTERFACE`]: the finalizer.
    DROP_METHOD = "drop";
    CLONE_INTERFACE = "Clone";
    /// The method of [`CLONE_INTERFACE`].
    CLONE_METHOD = "clone";
    MUTEX = "Mutex";
    BINDING_LIFETIME_CLASS = "BindingLifetime";
    SHARED_FUNCTION = "SharedFunction";
    MUT_FUNCTION = "MutFunction";
    ONCE_FUNCTION = "OnceFunction";
}
