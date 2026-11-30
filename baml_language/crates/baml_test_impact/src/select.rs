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
//! Anything the analysis cannot vouch for makes the selection
//! [`Selection::All`]: a snapshot marked incomplete on either side, or a
//! toolchain mismatch between the snapshots.

use std::collections::{BTreeMap, BTreeSet};

use crate::snapshot::{ImpactSnapshot, RootKind, RootSnapshot};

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
}

/// Why a test was selected.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// The test is new: no base test has its key.
    Added,
    /// Something the test can reach changed.
    Changed,
    /// The test can read input from outside the source, whose value can
    /// change between runs with no source change: environment variables, the
    /// clock, randomness, standard input, processes or the network.
    ReadsEnvironment,
    /// The test can read files, and a source file changed: the project's own
    /// sources are files the test can read.
    ReadsSources,
    /// The test shares mutable global state with a changed root; `via` names
    /// one changed root of its component.
    SharedState { via: String },
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::Added => write!(f, "new test"),
            Reason::Changed => write!(f, "code it reaches changed"),
            Reason::ReadsEnvironment => write!(f, "reads input from outside the source"),
            Reason::ReadsSources => write!(f, "reads files, and a source file changed"),
            Reason::SharedState { via } => {
                write!(f, "shares mutable global state with changed `{via}`")
            }
        }
    }
}

/// Select the head tests a change from `base` to `head` can affect.
pub fn select(base: &ImpactSnapshot, head: &ImpactSnapshot) -> Selection {
    let mut reasons = Vec::new();
    if base.toolchain != head.toolchain {
        reasons.push(format!(
            "the snapshots were taken by different toolchains ({} and {})",
            base.toolchain, head.toolchain
        ));
    }
    for (side, snapshot) in [("base", base), ("head", head)] {
        for reason in &snapshot.incomplete {
            reasons.push(format!("{side}: {reason}"));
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
        .filter(|root| !root.reads_mutable.is_empty() || !root.writes_mutable.is_empty())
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
            if root
                .reads_mutable
                .iter()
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
        .filter(|r| r.reads_environment)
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
        for state in &root.reads_mutable {
            reads.entry(&root.key).or_default().insert(state);
            readers.entry(state).or_default().insert(&root.key);
        }
        for state in &root.writes_mutable {
            writes.entry(&root.key).or_default().insert(state);
            writers.entry(state).or_default().insert(&root.key);
        }
    }
    // Affected: roots that read what a changed root can write, transitively,
    // each with the changed root it was reached from.
    let mut via: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue: Vec<&str> = Vec::new();
    for &key in changed.iter().chain(&environment).chain(&source_readers) {
        if !via.contains_key(key) {
            via.insert(key, key);
            queue.push(key);
        }
    }
    // Each state's readers (and below, writers) are walked once: after that,
    // all of them are already selected.
    let mut expanded: BTreeSet<&str> = BTreeSet::new();
    while let Some(key) = queue.pop() {
        let origin = via[key];
        for &state in writes.get(key).into_iter().flatten() {
            if !expanded.insert(state) {
                continue;
            }
            for &reader in readers.get(state).into_iter().flatten() {
                if !via.contains_key(reader) {
                    via.insert(reader, origin);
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
        let origin = via[key];
        for &state in reads.get(key).into_iter().flatten() {
            if !expanded.insert(state) {
                continue;
            }
            for &writer in writers.get(state).into_iter().flatten() {
                if !via.contains_key(writer) {
                    via.insert(writer, origin);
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
        } else if root.reads_environment {
            Some(Reason::ReadsEnvironment)
        } else if source_readers.contains(root.key.as_str()) {
            Some(Reason::ReadsSources)
        } else {
            via.get(root.key.as_str())
                .map(|origin| Reason::SharedState {
                    via: (*origin).to_string(),
                })
        };
        if let Some(reason) = reason {
            selected.sites.push(site.clone());
            selected.reasons.insert(root.key.clone(), reason);
        }
    }
    selected.sites.sort();
    selected.sites.dedup();
    known.sort();
    known.dedup();
    selected.known = Some(known);
    Selection::Some(selected)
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
            reads_environment: false,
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

    fn sites(selection: &Selection) -> Vec<String> {
        match selection {
            Selection::All { reasons } => panic!("expected a narrowed selection: {reasons:?}"),
            Selection::Some(s) => s.sites.clone(),
        }
    }

    #[test]
    fn unchanged_selects_nothing() {
        let a = snap(vec![test("a", 1, &[]), test("b", 2, &["G"])]);
        assert!(sites(&select(&a, &a)).is_empty());
    }

    #[test]
    fn changed_and_added_tests_are_selected() {
        let base = snap(vec![test("a", 1, &[]), test("b", 2, &[])]);
        let head = snap(vec![
            test("a", 1, &[]),
            test("b", 3, &[]),
            test("c", 4, &[]),
        ]);
        assert_eq!(sites(&select(&base, &head)), ["site:b", "site:c"]);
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
        assert_eq!(sites(&select(&base, &head)), ["site:a", "site:b", "site:c"]);
    }

    #[test]
    fn deleted_writer_taints_its_readers() {
        let base = snap(vec![test("writer", 1, &["G"]), test("reader", 2, &["G"])]);
        let head = snap(vec![test("reader", 2, &["G"])]);
        assert_eq!(sites(&select(&base, &head)), ["site:reader"]);
    }

    #[test]
    fn base_only_edge_still_couples() {
        // The changed test no longer reaches G, but used to: readers of G must
        // rerun because the old writes are gone.
        let base = snap(vec![test("a", 1, &["G"]), test("b", 2, &["G"])]);
        let head = snap(vec![test("a", 5, &[]), test("b", 2, &["G"])]);
        assert_eq!(sites(&select(&base, &head)), ["site:a", "site:b"]);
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
        assert_eq!(sites(&select(&base, &head)), ["site:r"]);
    }

    #[test]
    fn incomplete_or_mismatched_snapshots_select_everything() {
        let base = snap(vec![test("a", 1, &[])]);
        let mut head = base.clone();
        head.incomplete.push("parse error".into());
        assert!(matches!(select(&base, &head), Selection::All { .. }));
        let mut head = base.clone();
        head.toolchain = "other".into();
        assert!(matches!(select(&base, &head), Selection::All { .. }));
    }
}
