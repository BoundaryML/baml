//! A library with a program of the same name, which need two versions of one
//! crate, and a module whose file the build script chooses.

#[cfg_attr(chosen, path = "by_script.rs")]
#[cfg_attr(not(chosen), path = "missing.rs")]
mod choice;

pub struct Distances {
    pub old: usize,
    pub new: usize,
}

pub fn distances(a: &str, b: &str) -> Distances {
    Distances {
        old: old::levenshtein(a, b),
        new: strsim::levenshtein(a, b),
    }
}

pub fn chosen() -> &'static str {
    choice::name()
}
