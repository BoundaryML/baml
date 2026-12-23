//! Selection: which head tests a change between two snapshots can affect.
//!
//! Pure data in, pure data out, so the rule is testable without a database.
//!
//! A test is selected when any of these holds:
//!
//! 1. **Its own closure changed.** Its fingerprint differs from the base
//!    test with the same key, or no base test has its key.
//! 2. **It reads input from outside the source** (environment variables,
//!    the clock, randomness, processes, the network). Its value can change
//!    between runs with no source change, so such a test always runs, and
//!    counts as changed for rule 3. A test that reads files runs, and counts
//!    as changed for rule 3, whenever any source file changed, because the
//!    sources are files it can read.
//! 3. **It shares mutable state with a changed root.** All tests run in one
//!    engine, concurrently, and see one set of globals, so a root (a test or
//!    a global initializer) that can write a piece of state can change what
//!    every root reading it observes. A mutable global counts as read and
//!    written by every root that reaches it; external state (files, network,
//!    processes) is written only by roots that call something other than a
//!    read. Starting from the changed roots (on either side of the change, so
//!    a deleted writer counts), every root that reads what a selected root can
//!    write is selected, transitively. Then, to keep the run faithful, every
//!    root that can write what a selected root reads is selected too, so each
//!    selected test runs beside whatever can change its inputs.
//! 4. **The global initialization order changed** and it shares mutable state
//!    with an initializer. Independent initializers run in source order, so
//!    moving one can change what a later one observes. Likewise, when the
//!    order of a file's tests changes, its tests that touch mutable state
//!    count as changed.
//!
//! A project can vouch for what the analysis cannot prove ([`Assumptions`],
//! `[test.incremental]` in `baml.toml`): with `isolated_globals`, rule 3 tracks
//! only external state, since a global's initializer is part of the
//! fingerprint of every root reaching it; with `ignored_effects`, rules 2 and
//! 3 read a root's effects without the ignored ones.
//!
//! Anything the analysis cannot vouch for makes the selection
//! [`Selection::All`]: a snapshot marked incomplete on either side, or a
//! toolchain mismatch between the snapshots.

use std::collections::{BTreeMap, BTreeSet};

use crate::snapshot::{ImpactSnapshot, Io, RootKind, RootSnapshot, io_of_effects};

/// What to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Run every test; the reasons say why selection could not narrow.
    All { reasons: Vec<String> },
    /// Run exactly these head tests.
    Some(SelectedTests),
}

/// A narrowed selection of head tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectedTests {
    /// The selected tests' runtime site keys, sorted.
    pub sites: Vec<String>,
    /// Why each selected test was selected, keyed by its root key.
    pub reasons: BTreeMap<String, Reason>,
    /// How many test declarations the head declares in total.
    pub total: usize,
    /// Every test site the head declares, sorted; `None` when the change is
    /// empty and no analysis ran. A registration whose site is not here is one
    /// the analysis did not see, and the registry keeps it.
    pub known: Option<Vec<String>>,
    /// Selected root keys that are `testset` containers (rather than leaf `test`s).
    pub testsets: BTreeSet<String>,
    /// Every head test/testset root in `(file, index)` registration order:
    /// `(root_key, is_testset)`. Used by CLI `--why` filtering to assign exact
    /// runtime canonical IDs with separate leaf and testset duplicate counters.
    pub ordered_roots: Vec<(String, bool)>,
}

/// Why a test was selected.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// The test is new: no base test has its key.
    Added,
    /// Something the test can reach changed.
    Changed,
    /// The test has effects whose results can change with no change to the
    /// code it reaches: it reads input from outside the source (environment
    /// variables, the clock, randomness, standard input, processes or the
    /// network), or it reads files and a source file changed (the project's
    /// own sources are files it can read). `effects` names them, and
    /// `unannotated_rust` names any unannotated user `rust function`s the test
    /// reaches (which default to all IO effects).
    HasEffects {
        effects: Vec<String>,
        unannotated_rust: Vec<String>,
    },
    /// The test shares mutable state with a changed root: `via` names one
    /// changed root of its component, `state` the global (or
    /// [`EXTERNAL_STATE`](crate::analyze::EXTERNAL_STATE)) the test was
    /// reached through, `effects` the test's effects that touch external
    /// state when `state` is external state, and `unannotated_rust` any
    /// unannotated user `rust function`s reached when `state` is external state.
    SharedState {
        via: String,
        state: String,
        effects: Vec<String>,
        unannotated_rust: Vec<String>,
    },
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::Added => write!(f, "new test"),
            Reason::Changed => write!(f, "code it reaches changed"),
            Reason::HasEffects {
                unannotated_rust, ..
            } if !unannotated_rust.is_empty() => write!(
                f,
                "calls unannotated rust {} ({}), which default to all IO effects",
                if unannotated_rust.len() == 1 {
                    "function"
                } else {
                    "functions"
                },
                unannotated_rust.join(", ")
            ),
            Reason::HasEffects { effects, .. } => write!(
                f,
                "has effects whose results can change between runs ({})",
                effects.join(", ")
            ),
            Reason::SharedState {
                via,
                state,
                unannotated_rust,
                ..
            } if state == crate::analyze::EXTERNAL_STATE && !unannotated_rust.is_empty() => {
                write!(
                    f,
                    "shares outside state with changed `{via}` via unannotated rust {} ({})",
                    if unannotated_rust.len() == 1 {
                        "function"
                    } else {
                        "functions"
                    },
                    unannotated_rust.join(", ")
                )
            }
            Reason::SharedState { via, state, .. } if state == crate::analyze::EXTERNAL_STATE => {
                write!(f, "shares outside state with changed `{via}`")
            }
            Reason::SharedState { via, state, .. } => {
                write!(f, "shares mutable global `{state}` with changed `{via}`")
            }
        }
    }
}

/// What a project vouches for about its tests (`[test.incremental]` in
/// `baml.toml`), which selection then need not prove. The default assumes
/// nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Assumptions {
    /// Tests never affect each other through globals: each global's value is
    /// what its own initializer built, and nothing changes it afterwards.
    pub isolated_globals: bool,
    /// Effects selection ignores, by name: a test does not run on every run,
    /// share external state, or read the sources because of them.
    pub ignored_effects: BTreeSet<String>,
}

impl Assumptions {
    /// The assumptions, or why a name is not an effect's.
    pub fn new(isolated_globals: bool, ignored_effects: &[String]) -> Result<Self, String> {
        let known: Vec<&str> = baml_compiler2_ast::EffectTag::ALL
            .iter()
            .map(|tag| tag.name())
            .collect();
        for name in ignored_effects {
            if !known.contains(&name.as_str()) {
                return Err(format!(
                    "`{name}` is not an effect (expected one of: {})",
                    known.join(", ")
                ));
            }
        }
        Ok(Self {
            isolated_globals,
            ignored_effects: ignored_effects.iter().cloned().collect(),
        })
    }

    /// A short note of what is assumed, for the selection summary; `None`
    /// when nothing is.
    pub fn describe(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.isolated_globals {
            parts.push("assuming isolated globals".to_string());
        }
        if !self.ignored_effects.is_empty() {
            let names: Vec<&str> = self.ignored_effects.iter().map(String::as_str).collect();
            parts.push(format!("ignoring {}", names.join(", ")));
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    /// Whether `root` reads input that can differ between runs.
    fn reads_environment(&self, root: &RootSnapshot) -> bool {
        root.io(&self.ignored_effects).reads_environment
    }

    /// `root`'s effects, less the ignored ones, that `matter` for selection.
    fn effects_where(&self, root: &RootSnapshot, matter: impl Fn(Io) -> bool) -> Vec<String> {
        root.effects
            .iter()
            .filter(|effect| {
                !self.ignored_effects.contains(*effect) && matter(io_of_effects([effect.as_str()]))
            })
            .cloned()
            .collect()
    }

    /// The pieces of state selection counts `root` as reading.
    fn reads<'a>(&self, root: &'a RootSnapshot) -> impl Iterator<Item = &'a String> {
        let io = root.io(&self.ignored_effects);
        let external = io.reads_external || io.writes_external;
        root.reads_mutable
            .iter()
            .filter(move |key| self.tracks(key, external))
    }

    /// The pieces of state selection counts `root` as writing.
    fn writes<'a>(&self, root: &'a RootSnapshot) -> impl Iterator<Item = &'a String> {
        let external = root.io(&self.ignored_effects).writes_external;
        root.writes_mutable
            .iter()
            .filter(move |key| self.tracks(key, external))
    }

    /// Whether selection tracks the piece of state `key`; `external` is
    /// whether the root's effects, less the ignored ones, touch external state.
    fn tracks(&self, key: &str, external: bool) -> bool {
        if key == crate::analyze::EXTERNAL_STATE {
            external || self.ignored_effects.is_empty()
        } else {
            !self.isolated_globals
        }
    }
}

/// The reason that every test of a package is selected when it uses another
/// package, whatever changed.
pub const USES_OTHER_PACKAGES: &str =
    "it uses code of other packages, which is not analyzed for changes";

/// Select the head tests a change from `base` to `head` can affect, under
/// what the project vouches for.
pub fn select(
    base: &ImpactSnapshot,
    head: &ImpactSnapshot,
    assumptions: &Assumptions,
) -> Selection {
    let mut reasons = Vec::new();
    if base.toolchain != head.toolchain {
        reasons.push(format!(
            "the snapshots were taken by different toolchains ({} and {})",
            base.toolchain, head.toolchain
        ));
    }
    for (side, snapshot) in [("base", base), ("head", head)] {
        for reason in &snapshot.incomplete {
            if reason != USES_OTHER_PACKAGES {
                reasons.push(format!("{side}: {reason}"));
            } else if !reasons.contains(reason) {
                reasons.push(reason.clone());
            }
        }
    }
    if !reasons.is_empty() {
        return Selection::All { reasons };
    }

    let base_by_key: BTreeMap<&str, &RootSnapshot> =
        base.roots.iter().map(|r| (r.key.as_str(), r)).collect();
    let head_by_key: BTreeMap<&str, &RootSnapshot> =
        head.roots.iter().map(|r| (r.key.as_str(), r)).collect();
    let init_order_changed = base.init_order != head.init_order;

    // Changed roots, by key, on either side.
    let mut changed: BTreeSet<&str> = BTreeSet::new();
    for root in &head.roots {
        match base_by_key.get(root.key.as_str()) {
            Some(old) if old.fingerprint == root.fingerprint => {}
            _ => {
                changed.insert(&root.key);
            }
        }
    }
    for root in &base.roots {
        match head_by_key.get(root.key.as_str()) {
            Some(new) if new.fingerprint == root.fingerprint => {}
            _ => {
                changed.insert(&root.key);
            }
        }
    }
    if init_order_changed {
        for root in base.roots.iter().chain(&head.roots) {
            if root.kind == RootKind::Initializer {
                changed.insert(&root.key);
            }
        }
    }

    // Tests are discovered, and testset bodies run, in declaration order
    // within a file, and test bodies start in that order. When the order of
    // a file's tests changes, its tests count as changed, so the state they
    // share selects what the new order can affect.
    // A test that touches no mutable state cannot observe the order, so only
    // the tests that do count.
    let stateful: BTreeSet<&str> = base
        .roots
        .iter()
        .chain(&head.roots)
        .filter(|root| {
            assumptions.reads(root).next().is_some() || assumptions.writes(root).next().is_some()
        })
        .map(|root| root.key.as_str())
        .collect();
    for (key, _) in reordered_tests(base, head) {
        if stateful.contains(key) {
            changed.insert(key);
        }
    }

    // The project's own sources are files too: a test that reads files can
    // read them, so it runs whenever a source file changed, and what it can
    // write affects others the way a changed root's writes do.
    let mut source_readers: BTreeSet<&str> = BTreeSet::new();
    if base.sources != head.sources {
        for root in base.roots.iter().chain(&head.roots) {
            if assumptions
                .reads(root)
                .any(|state| state == crate::analyze::EXTERNAL_STATE)
            {
                source_readers.insert(&root.key);
            }
        }
    }

    // Roots that read environment variables count as changed on every run:
    // a different value can change what they do and what they write.
    let environment: BTreeSet<&str> = head
        .roots
        .iter()
        .chain(&base.roots)
        .filter(|r| assumptions.reads_environment(r))
        .map(|r| r.key.as_str())
        .collect();

    // Who reads and who can write each piece of mutable state, from both
    // sides: a base edge keeps a deleted or rewritten writer connected to the
    // readers it used to affect.
    let mut reads: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut writes: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut readers: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut writers: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for root in base.roots.iter().chain(&head.roots) {
        for state in assumptions.reads(root) {
            reads.entry(&root.key).or_default().insert(state);
            readers.entry(state).or_default().insert(&root.key);
        }
        for state in assumptions.writes(root) {
            writes.entry(&root.key).or_default().insert(state);
            writers.entry(state).or_default().insert(&root.key);
        }
    }
    // Affected: roots that read what a changed root can write, transitively,
    // each with the changed root it was reached from.
    // Each affected root maps to (the changed root it was reached from, the
    // state it was reached through); a changed root reaches itself through
    // no state.
    let mut via: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    let mut queue: Vec<&str> = Vec::new();
    for &key in changed.iter().chain(&environment).chain(&source_readers) {
        if !via.contains_key(key) {
            via.insert(key, (key, ""));
            queue.push(key);
        }
    }
    // Each state's readers (and below, writers) are walked once: after that,
    // all of them are already selected.
    let mut expanded: BTreeSet<&str> = BTreeSet::new();
    while let Some(key) = queue.pop() {
        let (origin, _) = via[key];
        for &state in writes.get(key).into_iter().flatten() {
            if !expanded.insert(state) {
                continue;
            }
            for &reader in readers.get(state).into_iter().flatten() {
                if !via.contains_key(reader) {
                    via.insert(reader, (origin, state));
                    queue.push(reader);
                }
            }
        }
    }
    // Company: the writers of everything an affected root reads, so that
    // each selected test runs beside what can change its inputs, as it would
    // in a full run.
    let mut queue: Vec<&str> = via.keys().copied().collect();
    let mut expanded: BTreeSet<&str> = BTreeSet::new();
    while let Some(key) = queue.pop() {
        let (origin, _) = via[key];
        for &state in reads.get(key).into_iter().flatten() {
            if !expanded.insert(state) {
                continue;
            }
            for &writer in writers.get(state).into_iter().flatten() {
                if !via.contains_key(writer) {
                    via.insert(writer, (origin, state));
                    queue.push(writer);
                }
            }
        }
    }

    let mut selected = SelectedTests::default();
    let mut known = Vec::new();
    for root in &head.roots {
        let RootKind::Test { site } = &root.kind else {
            continue;
        };
        selected.total += 1;
        known.push(site.clone());
        let reason = if !base_by_key.contains_key(root.key.as_str()) {
            Some(Reason::Added)
        } else if changed.contains(root.key.as_str()) {
            Some(Reason::Changed)
        } else if assumptions.reads_environment(root) {
            Some(Reason::HasEffects {
                effects: assumptions.effects_where(root, |io| io.reads_environment),
                unannotated_rust: root.unannotated_rust.clone(),
            })
        } else if source_readers.contains(root.key.as_str()) {
            Some(Reason::HasEffects {
                effects: assumptions.effects_where(root, external),
                unannotated_rust: root.unannotated_rust.clone(),
            })
        } else {
            via.get(root.key.as_str())
                .map(|&(origin, state)| Reason::SharedState {
                    via: origin.to_string(),
                    state: state.to_string(),
                    effects: if state == crate::analyze::EXTERNAL_STATE {
                        assumptions.effects_where(root, external)
                    } else {
                        Vec::new()
                    },
                    unannotated_rust: if state == crate::analyze::EXTERNAL_STATE {
                        root.unannotated_rust.clone()
                    } else {
                        Vec::new()
                    },
                })
        };
        if let Some(reason) = reason {
            selected.sites.push(site.clone());
            if root.is_testset {
                selected.testsets.insert(root.key.clone());
            }
            selected.reasons.insert(root.key.clone(), reason);
        }
    }
    selected.sites.sort();
    selected.sites.dedup();
    let mut ordered: Vec<(&str, usize, &str, bool)> = head
        .roots
        .iter()
        .filter_map(|root| {
            let RootKind::Test { site } = &root.kind else {
                return None;
            };
            let (_, idx) = site.rsplit_once('#')?;
            let idx = idx.parse::<usize>().ok()?;
            // Order by original root-relative source path (matching
            // `baml_compiler2_hir::package_test_files`), NOT by the encoded
            // site key where punctuation escaping can reorder files like
            // `a-b.baml` vs `a0.baml`.
            let (rel_path, _) = root.key.split_once("::test:")?;
            Some((rel_path, idx, root.key.as_str(), root.is_testset))
        })
        .collect();
    ordered.sort_unstable_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
    selected.ordered_roots = ordered
        .into_iter()
        .map(|(_, _, key, is_testset)| (key.to_owned(), is_testset))
        .collect();
    known.sort();
    known.dedup();
    selected.known = Some(known);
    Selection::Some(selected)
}

/// Whether effects with `io` touch state outside the engine.
fn external(io: Io) -> bool {
    io.reads_external || io.writes_external
}

/// The tests on both sides of every file whose tests, among those in both
/// revisions, come in a different order. A test's site is `<file>#<index>`,
/// its position among the file's test declarations.
fn reordered_tests<'a>(
    base: &'a ImpactSnapshot,
    head: &'a ImpactSnapshot,
) -> Vec<(&'a str, &'a str)> {
    fn order(snapshot: &ImpactSnapshot) -> BTreeMap<&str, Vec<(usize, &str)>> {
        let mut files: BTreeMap<&str, Vec<(usize, &str)>> = BTreeMap::new();
        for root in &snapshot.roots {
            if let RootKind::Test { site } = &root.kind
                && let Some((file, index)) = site.rsplit_once('#')
                && let Ok(index) = index.parse::<usize>()
            {
                files
                    .entry(file)
                    .or_default()
                    .push((index, root.key.as_str()));
            }
        }
        for tests in files.values_mut() {
            tests.sort_unstable();
        }
        files
    }
    let before = order(base);
    let after = order(head);
    let mut out = Vec::new();
    for (file, old) in &before {
        let Some(new) = after.get(file) else {
            continue;
        };
        let in_new: BTreeSet<&str> = new.iter().map(|&(_, key)| key).collect();
        let in_old: BTreeSet<&str> = old.iter().map(|&(_, key)| key).collect();
        let old_common = old
            .iter()
            .map(|&(_, key)| key)
            .filter(|key| in_new.contains(key));
        let new_common = new
            .iter()
            .map(|&(_, key)| key)
            .filter(|key| in_old.contains(key));
        if !old_common.eq(new_common) {
            for &(_, key) in old.iter().chain(new) {
                out.push((key, *file));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{Fingerprint, ImpactSnapshot, RootKind, RootSnapshot};

    fn test(key: &str, fp: u128, reads: &[&str]) -> RootSnapshot {
        RootSnapshot {
            key: key.to_string(),
            kind: RootKind::Test {
                site: format!("site:{key}"),
            },
            display: key.to_string(),
            fingerprint: Fingerprint(fp),
            reads_mutable: reads.iter().map(|s| (*s).to_string()).collect(),
            writes_mutable: reads.iter().map(|s| (*s).to_string()).collect(),
            effects: Vec::new(),
            unannotated_rust: Vec::new(),
            is_testset: false,
        }
    }

    fn init(key: &str, fp: u128, reads: &[&str]) -> RootSnapshot {
        RootSnapshot {
            kind: RootKind::Initializer,
            ..test(key, fp, reads)
        }
    }

    fn snap(roots: Vec<RootSnapshot>) -> ImpactSnapshot {
        ImpactSnapshot {
            toolchain: "t".into(),
            init_order: Fingerprint(0),
            sources: Fingerprint(0),
            roots,
            incomplete: Vec::new(),
        }
    }

    fn none() -> Assumptions {
        Assumptions::default()
    }

    fn sites(selection: &Selection) -> Vec<String> {
        match selection {
            Selection::All { reasons } => panic!("expected a narrowed selection: {reasons:?}"),
            Selection::Some(s) => s.sites.clone(),
        }
    }

    #[test]
    fn unchanged_selects_nothing() {
        let a = snap(vec![test("a", 1, &[]), test("b", 2, &["G"])]);
        assert!(sites(&select(&a, &a, &none())).is_empty());
    }

    #[test]
    fn changed_and_added_tests_are_selected() {
        let base = snap(vec![test("a", 1, &[]), test("b", 2, &[])]);
        let head = snap(vec![
            test("a", 1, &[]),
            test("b", 3, &[]),
            test("c", 4, &[]),
        ]);
        assert_eq!(sites(&select(&base, &head, &none())), ["site:b", "site:c"]);
    }

    #[test]
    fn shared_mutable_global_pulls_in_the_component() {
        let base = snap(vec![
            test("a", 1, &["G"]),
            test("b", 2, &["G", "H"]),
            test("c", 3, &["H"]),
            test("d", 4, &["K"]),
        ]);
        let head = snap(vec![
            test("a", 10, &["G"]),
            test("b", 2, &["G", "H"]),
            test("c", 3, &["H"]),
            test("d", 4, &["K"]),
        ]);
        assert_eq!(
            sites(&select(&base, &head, &none())),
            ["site:a", "site:b", "site:c"]
        );
    }

    #[test]
    fn deleted_writer_taints_its_readers() {
        let base = snap(vec![test("writer", 1, &["G"]), test("reader", 2, &["G"])]);
        let head = snap(vec![test("reader", 2, &["G"])]);
        assert_eq!(sites(&select(&base, &head, &none())), ["site:reader"]);
    }

    #[test]
    fn base_only_edge_still_couples() {
        // The changed test no longer reaches G, but used to: readers of G must
        // rerun because the old writes are gone.
        let base = snap(vec![test("a", 1, &["G"]), test("b", 2, &["G"])]);
        let head = snap(vec![test("a", 5, &[]), test("b", 2, &["G"])]);
        assert_eq!(sites(&select(&base, &head, &none())), ["site:a", "site:b"]);
    }

    #[test]
    fn init_order_change_taints_initializer_components() {
        let base = snap(vec![
            init("I", 1, &["G"]),
            test("r", 2, &["G"]),
            test("s", 3, &[]),
        ]);
        let mut head = base.clone();
        head.init_order = Fingerprint(9);
        assert_eq!(sites(&select(&base, &head, &none())), ["site:r"]);
    }

    #[test]
    fn incomplete_or_mismatched_snapshots_select_everything() {
        let base = snap(vec![test("a", 1, &[])]);
        let mut head = base.clone();
        head.incomplete.push("parse error".into());
        assert!(matches!(
            select(&base, &head, &none()),
            Selection::All { .. }
        ));
        let mut head = base.clone();
        head.toolchain = "other".into();
        assert!(matches!(
            select(&base, &head, &none()),
            Selection::All { .. }
        ));
    }

    #[test]
    fn isolated_globals_drop_global_sharing_but_keep_external_state() {
        let mut x = test("x", 3, &["$external-state"]);
        x.effects = vec!["FsWrite".into()];
        let mut y = x.clone();
        y.key = "y".into();
        y.kind = RootKind::Test {
            site: "site:y".into(),
        };
        y.fingerprint = Fingerprint(4);
        let base = snap(vec![test("w", 1, &["G"]), test("r", 2, &["G"]), x, y]);
        let mut head = base.clone();
        head.roots[0].fingerprint = Fingerprint(10);
        head.roots[2].fingerprint = Fingerprint(30);
        let isolated = Assumptions::new(true, &[]).unwrap();
        assert_eq!(
            sites(&select(&base, &head, &isolated)),
            ["site:w", "site:x", "site:y"]
        );
        assert_eq!(
            sites(&select(&base, &head, &none())),
            ["site:r", "site:w", "site:x", "site:y"]
        );
    }

    #[test]
    fn reasons_name_the_effects_and_state_behind_them() {
        let mut x = test("x", 3, &["$external-state"]);
        x.effects = vec!["Clock".into(), "FsWrite".into()];
        let mut y = test("y", 4, &["$external-state"]);
        y.effects = vec!["FsRead".into()];
        let base = snap(vec![test("w", 1, &["G"]), test("r", 2, &["G"]), x, y]);
        let mut head = base.clone();
        head.roots[0].fingerprint = Fingerprint(10);
        let Selection::Some(selected) = select(&base, &head, &none()) else {
            panic!("expected a narrowed selection");
        };
        let reason = |key: &str| selected.reasons[key].clone();
        assert_eq!(reason("w"), Reason::Changed);
        assert_eq!(
            reason("r"),
            Reason::SharedState {
                via: "w".into(),
                state: "G".into(),
                effects: vec![],
                unannotated_rust: vec![],
            }
        );
        assert_eq!(
            reason("x"),
            Reason::HasEffects {
                effects: vec!["Clock".into()],
                unannotated_rust: vec![],
            }
        );
        assert_eq!(
            reason("y"),
            Reason::SharedState {
                via: "x".into(),
                state: crate::analyze::EXTERNAL_STATE.into(),
                effects: vec!["FsRead".into()],
                unannotated_rust: vec![],
            }
        );
    }

    #[test]
    fn ignored_effects_stop_rerunning_environment_readers() {
        let mut process = test("p", 1, &[]);
        process.effects = vec!["Process".into()];
        let mut both = test("q", 2, &[]);
        both.effects = vec!["Clock".into(), "Process".into()];
        let mut unknown = test("u", 3, &[]);
        unknown.effects = vec![crate::snapshot::UNKNOWN_EFFECTS.into()];
        let a = snap(vec![process, both, unknown, test("plain", 4, &[])]);
        let ignoring = Assumptions::new(false, &["Process".into()]).unwrap();
        assert_eq!(sites(&select(&a, &a, &ignoring)), ["site:q", "site:u"]);
        assert_eq!(
            sites(&select(&a, &a, &none())),
            ["site:p", "site:q", "site:u"]
        );
    }

    #[test]
    fn ignored_file_effects_stop_sharing_external_state() {
        // A file reader beside a changed file writer: both run, unless the
        // reader's only external effect is ignored, or the writer's.
        let mut reader = test("reader", 1, &["$external-state"]);
        reader.writes_mutable.clear();
        reader.effects = vec!["FsRead".into()];
        let mut writer = test("writer", 2, &["$external-state"]);
        writer.effects = vec!["FsWrite".into()];
        let base = snap(vec![reader, writer]);
        let mut head = base.clone();
        head.roots[1].fingerprint = Fingerprint(20);
        assert_eq!(
            sites(&select(&base, &head, &none())),
            ["site:reader", "site:writer"]
        );
        for ignored in ["FsRead", "FsWrite"] {
            let ignoring = Assumptions::new(false, &[ignored.into()]).unwrap();
            assert_eq!(
                sites(&select(&base, &head, &ignoring)),
                ["site:writer"],
                "{ignored}"
            );
        }
    }

    #[test]
    fn any_effect_can_be_ignored_but_not_unknown_ones() {
        assert!(Assumptions::new(false, &["FsWrite".into(), "Console".into()]).is_ok());
        assert!(Assumptions::new(false, &["$unknown".into()]).is_err());
        assert!(Assumptions::new(false, &["Clocks".into()]).is_err());
    }
}
