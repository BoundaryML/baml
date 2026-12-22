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
    /// Enclosing `TestSet` collector key for nested `test`/`testset` roots;
    /// `None` for top-level declarations and global initializers.
    #[serde(default)]
    pub parent: Option<String>,
    /// A human-readable label.
    pub display: String,
    /// A hash of everything the root can reach, and of how it reaches it.
    pub fingerprint: Fingerprint,
    /// The keys of the mutable state resources (mutable globals, captured
    /// locals, external resource domains) the root can read.
    pub reads_mutable: Vec<String>,
    /// The subset of mutable state resources the root can modify.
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
#[allow(clippy::struct_excessive_bools)]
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
    /// Split external resource domains (`$external-fs`, `$external-net`,
    /// `$external-lock`, `$external-process`).
    pub reads_fs: bool,
    pub writes_fs: bool,
    pub reads_net: bool,
    pub writes_net: bool,
    pub reads_lock: bool,
    pub writes_lock: bool,
    pub reads_process: bool,
    pub writes_process: bool,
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
            "FsRead" => {
                io.reads_external = true;
                io.reads_fs = true;
            }
            "FsWrite" => {
                io.writes_external = true;
                io.reads_fs = true;
                io.writes_fs = true;
            }
            "Lock" => {
                io.writes_external = true;
                io.reads_lock = true;
                io.writes_lock = true;
            }
            "Net" => {
                io.writes_external = true;
                io.reads_environment = true;
                io.reads_net = true;
                io.writes_net = true;
            }
            "Process" => {
                io.writes_external = true;
                io.reads_environment = true;
                io.reads_fs = true;
                io.writes_fs = true;
                io.reads_net = true;
                io.writes_net = true;
                io.reads_lock = true;
                io.writes_lock = true;
                io.reads_process = true;
                io.writes_process = true;
            }
            "Env" | "Clock" | "Random" => io.reads_environment = true,
            UNKNOWN_EFFECTS => {
                io.reads_external = true;
                io.writes_external = true;
                io.reads_environment = true;
                io.reads_fs = true;
                io.writes_fs = true;
                io.reads_net = true;
                io.writes_net = true;
                io.reads_lock = true;
                io.writes_lock = true;
                io.reads_process = true;
                io.writes_process = true;
            }
            _ => {}
        }
    }
    io
}

/// What kind of root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum RootKind {
    /// A top-level or nested `test` leaf; `site` is the static key it registers
    /// under at run time (`TestRegistry.retain_site_tree`).
    Test {
        site: String,
        /// True when the test's name expression is non-literal or a `with <runner>`
        /// expression is attached — both evaluate during Phase 1 registration,
        /// so writes from this root can be observed by Phase 1 `testset` collectors.
        #[serde(default)]
        dynamic_registration: bool,
    },
    /// A top-level or nested `testset` collector; `site` is its static key.
    TestSet {
        site: String,
        /// A `with <runner>` clause is attached: any dirty/deleted child
        /// taints all siblings so the aggregate runner sees its full input.
        #[serde(default)]
        custom_runner: bool,
        /// The collector passes its `testset` parameter to a helper or invokes
        /// `testing.registry()` directly: children cannot be filtered statically.
        #[serde(default)]
        collector_escapes: bool,
    },
    /// A global variable's (or client's) initializer, run by `$init`.
    Initializer,
}

impl RootKind {
    /// The runtime registration site for a `Test` or `TestSet` root.
    pub fn site(&self) -> Option<&str> {
        match self {
            RootKind::Test { site, .. } | RootKind::TestSet { site, .. } => Some(site.as_str()),
            RootKind::Initializer => None,
        }
    }

    /// True when two `RootKind`s have the same structural shape, ignoring
    /// runtime `site` keys (which change when declarations reorder or byte
    /// offsets shift above a nested test).
    pub fn same_shape(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Initializer, Self::Initializer) => true,
            (
                Self::Test {
                    dynamic_registration: a_dyn,
                    ..
                },
                Self::Test {
                    dynamic_registration: b_dyn,
                    ..
                },
            ) => a_dyn == b_dyn,
            (
                Self::TestSet {
                    custom_runner: a_cr,
                    collector_escapes: a_ce,
                    ..
                },
                Self::TestSet {
                    custom_runner: b_cr,
                    collector_escapes: b_ce,
                    ..
                },
            ) => a_cr == b_cr && a_ce == b_ce,
            _ => false,
        }
    }

    /// Earliest causal execution phase in which this root can perform a write:
    /// `0` for global initializers, `1` for testset collectors and tests whose
    /// `name`/`runner` registration expression executes in Phase 1, `2` for
    /// ordinary leaf tests.
    pub fn min_write_phase(&self) -> u8 {
        match self {
            RootKind::Initializer => 0,
            RootKind::TestSet { .. }
            | RootKind::Test {
                dynamic_registration: true,
                ..
            } => 1,
            RootKind::Test {
                dynamic_registration: false,
                ..
            } => 2,
        }
    }

    /// Latest causal execution phase in which this root can observe a write:
    /// `0` for global initializers, `1` for ordinary testset collectors, `2`
    /// for leaf tests and for testsets with custom runners or escaping
    /// collectors (which execute code in Phase 2).
    pub fn max_read_phase(&self) -> u8 {
        match self {
            RootKind::Initializer => 0,
            RootKind::TestSet {
                custom_runner: false,
                collector_escapes: false,
                ..
            } => 1,
            RootKind::TestSet { .. } | RootKind::Test { .. } => 2,
        }
    }
}
