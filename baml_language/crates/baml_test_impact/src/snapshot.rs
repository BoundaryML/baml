//! What one revision's analysis records: the roots (tests and global
//! initializers), each with a fingerprint of everything it can reach.
//!
//! A snapshot is plain data: it can be compared with another revision's, and
//! it serializes, so a later run can compare against a stored one.

use serde::{Deserialize, Serialize};

/// A 128-bit content hash.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Fingerprint(pub u128);

impl std::fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

impl Serialize for Fingerprint {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}

impl<'de> Deserialize<'de> for Fingerprint {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        u128::from_str_radix(&text, 16)
            .map(Fingerprint)
            .map_err(serde::de::Error::custom)
    }
}

/// One revision's analysis.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImpactSnapshot {
    /// The compiler that took the snapshot. The standard library is part of
    /// every test's behavior and is not fingerprinted, so snapshots from
    /// different toolchains never compare.
    pub toolchain: String,
    /// The order `$init` runs the package's global initializers in.
    pub init_order: Fingerprint,
    /// A hash of every source file's path and text. A test that reads files
    /// can read the project's own sources.
    #[serde(default)]
    pub sources: Fingerprint,
    /// Every test declaration and global initializer, sorted by key.
    pub roots: Vec<RootSnapshot>,
    /// Why this snapshot cannot vouch for a narrowed selection, if it cannot
    /// (a parse error, a dependency package, …). Empty when it can.
    pub incomplete: Vec<String>,
}

/// A root: something the engine runs on its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootSnapshot {
    /// Identity across revisions: the declaring file, the declaration's kind
    /// and its name (a test's name expression as written), and an ordinal
    /// among declarations that share all three.
    pub key: String,
    pub kind: RootKind,
    /// A human-readable label.
    pub display: String,
    /// A hash of everything the root can reach, and of how it reaches it.
    pub fingerprint: Fingerprint,
    /// The keys of the mutable globals the root can reach, and
    /// `$external-state` if it can read state outside the engine.
    pub reads_mutable: Vec<String>,
    /// The part of `reads_mutable` the root can change.
    #[serde(default)]
    pub writes_mutable: Vec<String>,
    /// The effects the root can reach, by name (`FsRead`, `Clock`, ...),
    /// sorted; [`UNKNOWN_EFFECTS`] when they are unknown. [`Self::io`] reads
    /// them for selection.
    #[serde(default)]
    pub effects: Vec<String>,
    /// User-defined `rust function` / `rust class` methods without an explicit
    /// `//baml:effects` annotation reached by this root, sorted. Unannotated
    /// Rust functions default to all IO effects (`Clock`, `Env`, `FsRead`, ...).
    #[serde(default)]
    pub unannotated_rust: Vec<String>,
    /// Whether this test root is a `testset` container rather than a leaf `test`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub is_testset: bool,
}

/// What [`RootSnapshot::effects`] holds for code whose effects are unknown.
/// It is not an effect's name, so no project can ignore it.
pub const UNKNOWN_EFFECTS: &str = "$unknown";

/// What a root's effects mean for selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Io {
    /// It can read state outside the engine that tests share: files,
    /// processes, the network, named locks.
    pub reads_external: bool,
    /// It can change that state.
    pub writes_external: bool,
    /// It can read input that can differ between runs with no source change:
    /// environment variables, the clock, randomness, standard input,
    /// processes or the network.
    pub reads_environment: bool,
}

impl RootSnapshot {
    /// What the root's effects, less the `ignored` ones, mean for selection.
    pub fn io(&self, ignored: &std::collections::BTreeSet<String>) -> Io {
        io_of_effects(
            self.effects
                .iter()
                .map(String::as_str)
                .filter(|effect| !ignored.contains(*effect)),
        )
    }
}

/// What effects, by name, mean for selection. A tag records what a call
/// does; this is test impact's reading of it.
pub fn io_of_effects<'a>(effects: impl IntoIterator<Item = &'a str>) -> Io {
    let mut io = Io::default();
    for effect in effects {
        match effect {
            "FsRead" => io.reads_external = true,
            "FsWrite" | "Lock" => io.writes_external = true,
            "Net" | "Process" => {
                io.writes_external = true;
                io.reads_environment = true;
            }
            "Env" | "Clock" | "Random" => io.reads_environment = true,
            UNKNOWN_EFFECTS => {
                io.reads_external = true;
                io.writes_external = true;
                io.reads_environment = true;
            }
            _ => {}
        }
    }
    io
}

/// What kind of root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RootKind {
    /// A top-level `test` or `testset`; `site` is the static key it registers
    /// under at run time (`TestRegistry.retain_sites`).
    Test { site: String },
    /// A global variable's (or client's) initializer, run by `$init`.
    Initializer,
}
