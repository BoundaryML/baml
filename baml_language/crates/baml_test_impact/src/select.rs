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

use crate::{
    analyze::{
        EXTERNAL_FS, EXTERNAL_LOCK, EXTERNAL_NET, EXTERNAL_PROCESS, EXTERNAL_STATE,
        is_external_state,
    },
    snapshot::{ImpactSnapshot, Io, RootKind, RootSnapshot, io_of_effects},
};

/// Prefix for `CapturedLocal` keys in `reads_mutable` / `writes_mutable`.
pub const CAPTURED_LOCAL_PREFIX: &str = "$capture:";

/// What to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// Run every test; the reasons say why selection could not narrow.
    All { reasons: Vec<String> },
    /// Run exactly these head tests.
    Some(SelectedTests),
}

/// Filter for a `testset` collector at runtime (`TestRegistry.retain_site_tree`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunFilter {
    /// Neither this `testset` nor anything inside it needs to run.
    Skip,
    /// The `testset` collector itself is dirty (or its collector escapes):
    /// run the collector and keep every child it registers.
    All,
    /// The `testset` collector itself is clean: run the collector and keep only
    /// the direct children whose static declaration site is in this set.
    /// An empty set (`Only({})`) runs the collector solely for its global write
    /// and discards all of its analyzed children.
    Only(BTreeSet<String>),
}

/// Static declaration identity entry for one `test` or `testset` root in
/// `current`, in runtime registration order (parents before children).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderedRoot {
    /// Analyzer root key (`RootSnapshot::key`).
    pub key: String,
    /// Enclosing `testset`'s analyzer root key (`None` for top-level roots).
    pub parent: Option<String>,
    /// `true` for `testset`, `false` for leaf `test`.
    pub is_testset: bool,
}

/// A narrowed selection of current tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectedTests {
    /// The top-level retained runtime site keys (top-level `test`s and
    /// `testset`s with `should_run == true`), sorted.
    pub sites: Vec<String>,
    /// Per-`testset` `RunFilter::Only` child site filters for
    /// `TestRegistry.retain_site_tree`: maps each clean active `testset`'s
    /// runtime site to its sorted retained direct-child sites. A `testset`
    /// with `RunFilter::All` is omitted from this map.
    pub nested_only: BTreeMap<String, Vec<String>>,
    /// Full `RunFilter` for every `testset` declaration in `current`, keyed by
    /// its runtime site.
    pub site_filters: BTreeMap<String, RunFilter>,
    /// Why each selected test declaration was selected, keyed by its root key.
    pub reasons: BTreeMap<String, Reason>,
    /// How many test declarations (leaf `test`s plus childless `testset`s)
    /// `current` declares in total.
    pub total: usize,
    /// Every test and testset site `current` declares, sorted; `None` when the
    /// change is empty and no analysis ran. A registration whose site is not
    /// here is one the analysis did not see, and the registry keeps it.
    pub known: Option<Vec<String>>,
    /// Selected root keys that are `testset` containers (rather than leaf `test`s).
    pub testsets: BTreeSet<String>,
    /// Every head test/testset root (both top-level and nested) in runtime
    /// registration order (parents before children). Used by CLI `--why`
    /// filtering to assign exact runtime canonical IDs with separate leaf and
    /// testset duplicate counters.
    pub ordered_roots: Vec<OrderedRoot>,
}

impl SelectedTests {
    /// Number of selected test declarations (`reasons.len()`).
    pub fn selected_count(&self) -> usize {
        self.reasons.len()
    }
}

/// Why a test was selected.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    /// The test is new: no baseline test has its key.
    Added,
    /// Something the test can reach changed.
    Changed,
    /// An enclosing `testset` collector changed (or is impure), so all children
    /// inside it must run.
    CollectorChanged { testset: String },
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
    /// Forward interference: a dirty writer `via` can modify mutable state
    /// `state` that this test reads.
    SharedState {
        via: String,
        state: String,
        effects: Vec<String>,
        unannotated_rust: Vec<String>,
    },
    /// Backward faithfulness: this test is clean (`is_dirty == false`), but it
    /// writes mutable state `state` that selected test `for_test` reads.
    RequiredWriter {
        for_test: String,
        state: String,
        effects: Vec<String>,
        unannotated_rust: Vec<String>,
    },
    /// An enclosing `testset` has a custom aggregate `TestSetRunner` and sibling
    /// `via` is dirty (or deleted), so all siblings must run to preserve the
    /// aggregate verdict.
    ContainerRunner { testset: String, via: String },
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::Added => write!(f, "new test"),
            Reason::Changed => write!(f, "code it reaches changed"),
            Reason::CollectorChanged { testset } => {
                write!(f, "enclosing testset `{testset}` collector changed")
            }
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
            } if is_external_state(state) && !unannotated_rust.is_empty() => {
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
            Reason::SharedState { via, state, .. } if is_external_state(state) => {
                write!(f, "shares outside state ({state}) with changed `{via}`")
            }
            Reason::SharedState { via, state, .. } if state.starts_with(CAPTURED_LOCAL_PREFIX) => {
                let local = state.trim_start_matches(CAPTURED_LOCAL_PREFIX);
                write!(
                    f,
                    "shares mutable captured local `{local}` with changed `{via}`"
                )
            }
            Reason::SharedState { via, state, .. } => {
                write!(f, "shares mutable global `{state}` with changed `{via}`")
            }
            Reason::RequiredWriter {
                for_test,
                state,
                unannotated_rust,
                ..
            } if is_external_state(state) && !unannotated_rust.is_empty() => {
                write!(
                    f,
                    "writes outside state read by `{for_test}` via unannotated rust {} ({})",
                    if unannotated_rust.len() == 1 {
                        "function"
                    } else {
                        "functions"
                    },
                    unannotated_rust.join(", ")
                )
            }
            Reason::RequiredWriter {
                for_test, state, ..
            } if is_external_state(state) => {
                write!(f, "writes outside state ({state}) read by `{for_test}`")
            }
            Reason::RequiredWriter {
                for_test, state, ..
            } if state.starts_with(CAPTURED_LOCAL_PREFIX) => {
                let local = state.trim_start_matches(CAPTURED_LOCAL_PREFIX);
                write!(
                    f,
                    "writes mutable captured local `{local}` read by `{for_test}`"
                )
            }
            Reason::RequiredWriter {
                for_test, state, ..
            } => {
                write!(f, "writes mutable global `{state}` read by `{for_test}`")
            }
            Reason::ContainerRunner { testset, via } => write!(
                f,
                "enclosing testset `{testset}` has a custom runner and `{via}` changed"
            ),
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
        root.reads_mutable
            .iter()
            .filter(move |key| self.tracks_read(key, io))
    }

    /// The pieces of state selection counts `root` as writing.
    fn writes<'a>(&self, root: &'a RootSnapshot) -> impl Iterator<Item = &'a String> {
        let io = root.io(&self.ignored_effects);
        root.writes_mutable
            .iter()
            .filter(move |key| self.tracks_write(key, io))
    }

    fn tracks_read(&self, key: &str, io: Io) -> bool {
        match key {
            EXTERNAL_STATE => {
                io.reads_external || io.writes_external || self.ignored_effects.is_empty()
            }
            EXTERNAL_FS => io.reads_fs || io.writes_fs || self.ignored_effects.is_empty(),
            EXTERNAL_NET => io.reads_net || io.writes_net || self.ignored_effects.is_empty(),
            EXTERNAL_LOCK => io.reads_lock || io.writes_lock || self.ignored_effects.is_empty(),
            EXTERNAL_PROCESS => {
                io.reads_process || io.writes_process || self.ignored_effects.is_empty()
            }
            k if k.starts_with(CAPTURED_LOCAL_PREFIX) => true,
            _ => !self.isolated_globals,
        }
    }

    fn tracks_write(&self, key: &str, io: Io) -> bool {
        match key {
            EXTERNAL_STATE => io.writes_external || self.ignored_effects.is_empty(),
            EXTERNAL_FS => io.writes_fs || self.ignored_effects.is_empty(),
            EXTERNAL_NET => io.writes_net || self.ignored_effects.is_empty(),
            EXTERNAL_LOCK => io.writes_lock || self.ignored_effects.is_empty(),
            EXTERNAL_PROCESS => io.writes_process || self.ignored_effects.is_empty(),
            k if k.starts_with(CAPTURED_LOCAL_PREFIX) => true,
            _ => !self.isolated_globals,
        }
    }
}

/// The reason that every test of a package is selected when it uses another
/// package, whatever changed.
pub const USES_OTHER_PACKAGES: &str =
    "it uses code of other packages, which is not analyzed for changes";

/// Why a root became `is_dirty` during Step 1.
#[derive(Clone, Copy)]
enum DirtyCause<'a> {
    /// Direct seed (changed, added, deleted, init-order, `NonDet`, or `FsRead`).
    Direct,
    /// Inherited downward from a dirty enclosing `testset` collector.
    Collector(&'a str),
    /// Reached forward via a dirty writer of shared mutable state.
    SharedState { via: &'a str, state: &'a str },
    /// Sibling of a dirty/deleted leaf inside a custom `TestSetRunner`.
    CustomRunner { testset: &'a str, via: &'a str },
}

/// Select the current tests a change from `base` (baseline) to `head` (current)
/// can affect, under what the project vouches for.
///
/// Two-step algorithm:
/// 1. `is_dirty`: computes which roots' own behavior may differ from `base`
///    (propagating **Down** from dirty testsets to children, **Forward** from
///    dirty writers to readers along causal phases `phase(w) <= phase(r)`, and
///    across custom `TestSetRunner`s).
/// 2. `should_run`: backward search over `head` starting from `is_dirty`,
///    walking **Up** to enclosing parent `testset`s and **Backward** from
///    readers to clean writers (`phase(w) <= phase(r)`) without marking those
///    clean helpers `is_dirty`.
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

    // Parent -> children map across both sides (so deleted/re-parented children
    // still link to every enclosing custom-runner/escaping-collector testset).
    let mut all_children: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut head_children: BTreeMap<&str, Vec<&RootSnapshot>> = BTreeMap::new();
    let mut parents_of: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut min_write_phase: BTreeMap<&str, u8> = BTreeMap::new();
    let mut max_read_phase: BTreeMap<&str, u8> = BTreeMap::new();
    let mut custom_runner_sets: BTreeSet<&str> = BTreeSet::new();
    for root in base.roots.iter().chain(&head.roots) {
        let key = root.key.as_str();
        let wp = root.kind.min_write_phase();
        min_write_phase
            .entry(key)
            .and_modify(|p| *p = (*p).min(wp))
            .or_insert(wp);
        let rp = root.kind.max_read_phase();
        max_read_phase
            .entry(key)
            .and_modify(|p| *p = (*p).max(rp))
            .or_insert(rp);
        if let Some(parent) = root.parent.as_deref() {
            all_children.entry(parent).or_default().insert(key);
            parents_of.entry(key).or_default().insert(parent);
        }
        if matches!(
            root.kind,
            RootKind::TestSet {
                custom_runner: true,
                ..
            } | RootKind::TestSet {
                collector_escapes: true,
                ..
            }
        ) {
            custom_runner_sets.insert(key);
        }
    }
    for root in &head.roots {
        if let Some(parent) = root.parent.as_deref() {
            head_children.entry(parent).or_default().push(root);
        }
    }
    let has_custom_ancestor = |start: &str| -> bool {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        let mut stack: Vec<&str> = parents_of
            .get(start)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        while let Some(anc) = stack.pop() {
            if !seen.insert(anc) {
                continue;
            }
            if custom_runner_sets.contains(anc) {
                return true;
            }
            if let Some(ps) = parents_of.get(anc) {
                stack.extend(ps.iter().copied());
            }
        }
        false
    };

    // Direct changed roots, by key, on either side.
    let mut changed: BTreeSet<&str> = BTreeSet::new();
    for root in &head.roots {
        match base_by_key.get(root.key.as_str()) {
            Some(old)
                if old.fingerprint == root.fingerprint
                    && old.kind.same_shape(&root.kind)
                    && old.parent == root.parent => {}
            _ => {
                changed.insert(&root.key);
            }
        }
    }
    for root in &base.roots {
        match head_by_key.get(root.key.as_str()) {
            Some(new)
                if new.fingerprint == root.fingerprint
                    && new.kind.same_shape(&root.kind)
                    && new.parent == root.parent => {}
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

    // Reordered stateful tests or containers (including wrapper `testset`s whose
    // nested descendants access tracked mutable state), and any reordered sibling
    // under a custom-runner / escaping-collector testset (whose runner can
    // observe child registration order even for pure tests).
    let mut stateful: BTreeSet<&str> = base
        .roots
        .iter()
        .chain(&head.roots)
        .filter(|root| {
            assumptions.reads(root).next().is_some() || assumptions.writes(root).next().is_some()
        })
        .map(|root| root.key.as_str())
        .collect();
    let mut state_stack: Vec<&str> = stateful.iter().copied().collect();
    while let Some(node) = state_stack.pop() {
        for &parent in parents_of.get(node).into_iter().flatten() {
            if stateful.insert(parent) {
                state_stack.push(parent);
            }
        }
    }
    for (key, _) in reordered_tests(base, head) {
        if stateful.contains(key) || has_custom_ancestor(key) {
            changed.insert(key);
        }
    }

    // Source readers: tests/collectors that read files (`$external-fs` or legacy
    // `$external-state`) run whenever a source file changed.
    let mut source_readers: BTreeSet<&str> = BTreeSet::new();
    if base.sources != head.sources {
        for root in base.roots.iter().chain(&head.roots) {
            if assumptions
                .reads(root)
                .any(|state| state == EXTERNAL_FS || state == EXTERNAL_STATE)
            {
                source_readers.insert(&root.key);
            }
        }
    }

    // Non-deterministic environment readers count as dirty on every run.
    let environment: BTreeSet<&str> = head
        .roots
        .iter()
        .chain(&base.roots)
        .filter(|r| assumptions.reads_environment(r))
        .map(|r| r.key.as_str())
        .collect();

    // Who reads and who writes each piece of mutable state (both sides for
    // forward `is_dirty`, `head` only for backward `should_run`).
    let mut writes_both: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut readers_both: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for root in base.roots.iter().chain(&head.roots) {
        for state in assumptions.reads(root) {
            readers_both.entry(state).or_default().insert(&root.key);
        }
        for state in assumptions.writes(root) {
            writes_both.entry(&root.key).or_default().insert(state);
        }
    }
    let mut reads_head: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut writers_head: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for root in &head.roots {
        for state in assumptions.reads(root) {
            reads_head.entry(&root.key).or_default().insert(state);
        }
        for state in assumptions.writes(root) {
            writers_head.entry(state).or_default().insert(&root.key);
        }
    }

    // ── Step 1: `is_dirty` fixpoint (Down + Forward W->R + CustomRunner) ──
    let mut is_dirty: BTreeMap<&str, DirtyCause<'_>> = BTreeMap::new();
    let mut dirty_origin: BTreeMap<&str, &str> = BTreeMap::new();
    let mut queue: Vec<&str> = Vec::new();
    for &key in changed.iter().chain(&environment).chain(&source_readers) {
        if !is_dirty.contains_key(key) {
            is_dirty.insert(key, DirtyCause::Direct);
            dirty_origin.insert(key, key);
            queue.push(key);
        }
    }
    let mut expanded_custom: BTreeSet<&str> = BTreeSet::new();
    while let Some(key) = queue.pop() {
        let origin = dirty_origin[key];
        let w_phase = min_write_phase.get(key).copied().unwrap_or(0);

        // (a) Down: if a `TestSet` collector is dirty, every nested child is dirty.
        if let Some(children) = all_children.get(key) {
            for &child in children {
                if !is_dirty.contains_key(child) {
                    is_dirty.insert(child, DirtyCause::Collector(key));
                    dirty_origin.insert(child, origin);
                    queue.push(child);
                }
            }
        }

        // (b) Forward (causal `min_write_phase(w) <= max_read_phase(r)`):
        //     dirty writer taints readers.
        for &state in writes_both.get(key).into_iter().flatten() {
            for &reader in readers_both.get(state).into_iter().flatten() {
                let r_phase = max_read_phase.get(reader).copied().unwrap_or(2);
                if w_phase <= r_phase && !is_dirty.contains_key(reader) {
                    is_dirty.insert(reader, DirtyCause::SharedState { via: origin, state });
                    dirty_origin.insert(reader, origin);
                    queue.push(reader);
                }
            }
        }

        // (c) Custom aggregate runner / escaping collector: a dirty (or deleted)
        //     descendant taints EVERY enclosing custom-runner ancestor itself,
        //     which in turn marks that ancestor's full subtree dirty via (a).
        let mut anc_seen: BTreeSet<&str> = BTreeSet::new();
        let mut anc_stack: Vec<&str> = parents_of.get(key).into_iter().flatten().copied().collect();
        while let Some(anc) = anc_stack.pop() {
            if !anc_seen.insert(anc) {
                continue;
            }
            if custom_runner_sets.contains(anc) && expanded_custom.insert(anc) {
                if !is_dirty.contains_key(anc) {
                    is_dirty.insert(
                        anc,
                        DirtyCause::CustomRunner {
                            testset: anc,
                            via: origin,
                        },
                    );
                    dirty_origin.insert(anc, origin);
                    queue.push(anc);
                }
                for &child in all_children.get(anc).into_iter().flatten() {
                    if !is_dirty.contains_key(child) {
                        is_dirty.insert(
                            child,
                            DirtyCause::CustomRunner {
                                testset: anc,
                                via: origin,
                            },
                        );
                        dirty_origin.insert(child, origin);
                        queue.push(child);
                    }
                }
            }
            if let Some(ps) = parents_of.get(anc) {
                anc_stack.extend(ps.iter().copied());
            }
        }
    }

    // ── Step 2: `should_run` backward search over `head` (Up + Backward R->W + CustomDown) ──
    // Clean helpers pulled in here do NOT enter `is_dirty`.
    let mut should_run: BTreeSet<&str> = BTreeSet::new();
    // Clean `TestSet`s in `head` that must run with `RunFilter::All` (either
    // they have `custom_runner || collector_escapes`, or they sit under one
    // that entered `should_run`).
    let mut force_all_sets: BTreeSet<&str> = BTreeSet::new();
    // For clean writers pulled in by backward faithfulness: `writer -> (for_reader, state)`.
    let mut required_writer: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    let mut run_queue: Vec<&str> = Vec::new();
    for root in &head.roots {
        let key = root.key.as_str();
        if is_dirty.contains_key(key) {
            should_run.insert(key);
            run_queue.push(key);
        }
    }
    while let Some(key) = run_queue.pop() {
        let r_phase = max_read_phase.get(key).copied().unwrap_or(2);
        // (a) Up: child in `should_run` requires enclosing parent `testset` to collect.
        if let Some(parent) = head_by_key.get(key).and_then(|r| r.parent.as_deref())
            && should_run.insert(parent)
        {
            run_queue.push(parent);
        }
        // (b) CustomDown: if a `head` `TestSet` with `custom_runner || collector_escapes`
        //     (or a `TestSet` inside one) enters `should_run`, runtime executes its
        //     entire subtree (`RunFilter::All`), so every descendant MUST enter
        //     `should_run` to pull in its backward R->W writers as well!
        if matches!(
            head_by_key.get(key).map(|r| &r.kind),
            Some(
                RootKind::TestSet {
                    custom_runner: true,
                    ..
                } | RootKind::TestSet {
                    collector_escapes: true,
                    ..
                }
            )
        ) {
            force_all_sets.insert(key);
        }
        if force_all_sets.contains(key) {
            for child in head_children.get(key).into_iter().flatten() {
                let child_key = child.key.as_str();
                let child_is_set = matches!(child.kind, RootKind::TestSet { .. });
                let newly_forced = child_is_set && force_all_sets.insert(child_key);
                let newly_run = should_run.insert(child_key);
                if newly_run || newly_forced {
                    run_queue.push(child_key);
                }
            }
        }
        // (c) Backward (causal `min_write_phase(w) <= max_read_phase(r)`):
        //     reader requires clean writers.
        for &state in reads_head.get(key).into_iter().flatten() {
            for &writer in writers_head.get(state).into_iter().flatten() {
                let w_phase = min_write_phase.get(writer).copied().unwrap_or(0);
                if w_phase <= r_phase && should_run.insert(writer) {
                    required_writer.entry(writer).or_insert((key, state));
                    run_queue.push(writer);
                }
            }
        }
    }

    // ── Build `SelectedTests` (`sites`, `nested_only`, `site_filters`, `reasons`) ──
    let mut selected = SelectedTests::default();
    let mut known = Vec::new();
    for root in &head.roots {
        let key = root.key.as_str();
        match &root.kind {
            RootKind::Initializer => continue,
            RootKind::Test { site, .. } => {
                known.push(site.clone());
                selected.total += 1;
                if should_run.contains(key) {
                    if root.parent.is_none() {
                        selected.sites.push(site.clone());
                    }
                    let reason = reason_for_root(
                        root,
                        &base_by_key,
                        &changed,
                        &source_readers,
                        &is_dirty,
                        &required_writer,
                        assumptions,
                    );
                    selected.reasons.insert(root.key.clone(), reason);
                }
            }
            RootKind::TestSet {
                site,
                custom_runner,
                collector_escapes,
            } => {
                known.push(site.clone());
                let direct_children = head_children.get(key).map(Vec::as_slice).unwrap_or(&[]);
                let has_static_children = !direct_children.is_empty();
                if !has_static_children {
                    // Empty or imperative-only `testset`: counts as 1 declaration itself.
                    selected.total += 1;
                }
                let filter = if !should_run.contains(key) {
                    RunFilter::Skip
                } else if is_dirty.contains_key(key)
                    || *collector_escapes
                    || *custom_runner
                    || force_all_sets.contains(key)
                {
                    RunFilter::All
                } else {
                    let keep: BTreeSet<String> = direct_children
                        .iter()
                        .filter(|ch| should_run.contains(ch.key.as_str()))
                        .filter_map(|ch| ch.kind.site().map(str::to_owned))
                        .collect();
                    RunFilter::Only(keep)
                };
                if filter != RunFilter::Skip {
                    if root.parent.is_none() {
                        selected.sites.push(site.clone());
                    }
                    if let RunFilter::Only(keep) = &filter {
                        let keep_vec: Vec<String> = keep.iter().cloned().collect();
                        selected.nested_only.insert(site.clone(), keep_vec);
                    }
                    if !has_static_children
                        || matches!(&filter, RunFilter::Only(keep) if keep.is_empty())
                    {
                        let reason = reason_for_root(
                            root,
                            &base_by_key,
                            &changed,
                            &source_readers,
                            &is_dirty,
                            &required_writer,
                            assumptions,
                        );
                        selected.testsets.insert(root.key.clone());
                        selected.reasons.insert(root.key.clone(), reason);
                    }
                }
                selected.site_filters.insert(site.clone(), filter);
            }
        }
    }
    selected.sites.sort();
    selected.sites.dedup();
    selected.ordered_roots = collect_ordered_roots(head);
    known.sort();
    known.dedup();
    selected.known = Some(known);
    Selection::Some(selected)
}

/// Collect every `test` and `testset` root in `head` (both top-level and nested)
/// in runtime registration order (parents before children; top-level ordered by
/// original root-relative source path and declaration index, nested children
/// ordered by source `@offset` within their parent).
fn collect_ordered_roots(head: &ImpactSnapshot) -> Vec<OrderedRoot> {
    fn emit_subtree<'a>(
        key: &'a str,
        parent: Option<&'a str>,
        is_testset: bool,
        children_by_parent: &BTreeMap<&'a str, Vec<(usize, &'a str, bool)>>,
        out: &mut Vec<OrderedRoot>,
    ) {
        out.push(OrderedRoot {
            key: key.to_owned(),
            parent: parent.map(str::to_owned),
            is_testset,
        });
        if let Some(children) = children_by_parent.get(key) {
            for &(_, child_key, child_is_testset) in children {
                emit_subtree(
                    child_key,
                    Some(key),
                    child_is_testset,
                    children_by_parent,
                    out,
                );
            }
        }
    }

    let mut top_level: Vec<(&str, usize, &str, bool)> = Vec::new();
    let mut children_by_parent: BTreeMap<&str, Vec<(usize, &str, bool)>> = BTreeMap::new();
    for root in &head.roots {
        let (site, is_testset) = match &root.kind {
            RootKind::Test { site, .. } => (site.as_str(), false),
            RootKind::TestSet { site, .. } => (site.as_str(), true),
            RootKind::Initializer => continue,
        };
        if let Some(parent) = root.parent.as_deref() {
            let Some((_, offset_str)) = site.rsplit_once('@') else {
                continue;
            };
            let Ok(offset) = offset_str.parse::<usize>() else {
                continue;
            };
            children_by_parent.entry(parent).or_default().push((
                offset,
                root.key.as_str(),
                is_testset,
            ));
        } else {
            let Some((_, idx_str)) = site.rsplit_once('#') else {
                continue;
            };
            let Ok(idx) = idx_str.parse::<usize>() else {
                continue;
            };
            // Order by original root-relative source path (matching
            // `baml_compiler2_hir::package_test_files`), NOT by the encoded
            // site key where punctuation escaping can reorder files like
            // `a-b.baml` vs `a0.baml`.
            let Some((rel_path, _)) = root
                .key
                .split_once("::test:")
                .or_else(|| root.key.split_once("::testset:"))
            else {
                continue;
            };
            top_level.push((rel_path, idx, root.key.as_str(), is_testset));
        }
    }
    top_level.sort_unstable_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
    for children in children_by_parent.values_mut() {
        children.sort_unstable_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    }

    let mut ordered_roots = Vec::with_capacity(head.roots.len());
    for (_, _, key, is_testset) in top_level {
        emit_subtree(
            key,
            None,
            is_testset,
            &children_by_parent,
            &mut ordered_roots,
        );
    }
    ordered_roots
}

fn reason_for_root(
    root: &RootSnapshot,
    base_by_key: &BTreeMap<&str, &RootSnapshot>,
    changed: &BTreeSet<&str>,
    source_readers: &BTreeSet<&str>,
    is_dirty: &BTreeMap<&str, DirtyCause<'_>>,
    required_writer: &BTreeMap<&str, (&str, &str)>,
    assumptions: &Assumptions,
) -> Reason {
    let key = root.key.as_str();
    if !base_by_key.contains_key(key) {
        Reason::Added
    } else if changed.contains(key) {
        Reason::Changed
    } else if assumptions.reads_environment(root) {
        Reason::HasEffects {
            effects: assumptions.effects_where(root, |io| io.reads_environment),
            unannotated_rust: root.unannotated_rust.clone(),
        }
    } else if source_readers.contains(key) {
        Reason::HasEffects {
            effects: assumptions.effects_where(root, external),
            unannotated_rust: root.unannotated_rust.clone(),
        }
    } else if let Some(cause) = is_dirty.get(key) {
        match *cause {
            DirtyCause::Direct => Reason::Changed,
            DirtyCause::Collector(testset) => Reason::CollectorChanged {
                testset: testset.to_string(),
            },
            DirtyCause::SharedState { via, state } => Reason::SharedState {
                via: via.to_string(),
                state: state.to_string(),
                effects: if is_external_state(state) {
                    assumptions.effects_where(root, external)
                } else {
                    Vec::new()
                },
                unannotated_rust: if is_external_state(state) {
                    root.unannotated_rust.clone()
                } else {
                    Vec::new()
                },
            },
            DirtyCause::CustomRunner { testset, via } => Reason::ContainerRunner {
                testset: testset.to_string(),
                via: via.to_string(),
            },
        }
    } else if let Some(&(for_test, state)) = required_writer.get(key) {
        Reason::RequiredWriter {
            for_test: for_test.to_string(),
            state: state.to_string(),
            effects: if is_external_state(state) {
                assumptions.effects_where(root, external)
            } else {
                Vec::new()
            },
            unannotated_rust: if is_external_state(state) {
                root.unannotated_rust.clone()
            } else {
                Vec::new()
            },
        }
    } else {
        Reason::Changed
    }
}

/// Whether effects with `io` touch state outside the engine.
fn external(io: Io) -> bool {
    io.reads_external || io.writes_external
}

/// The tests/testsets on both sides of every container (top-level file or
/// enclosing `testset`) whose common children come in a different order.
///
/// Top-level sites use `<file>#<index>`; nested sites use `<parent>@<offset>`.
fn reordered_tests<'a>(
    base: &'a ImpactSnapshot,
    head: &'a ImpactSnapshot,
) -> Vec<(&'a str, &'a str)> {
    fn order(snapshot: &ImpactSnapshot) -> BTreeMap<(bool, &str), Vec<(usize, &str)>> {
        let mut groups: BTreeMap<(bool, &str), Vec<(usize, &str)>> = BTreeMap::new();
        for root in &snapshot.roots {
            let Some(site) = root.kind.site() else {
                continue;
            };
            if let Some(parent) = root.parent.as_deref() {
                if let Some((_, offset)) = site.rsplit_once('@')
                    && let Ok(offset) = offset.parse::<usize>()
                {
                    groups
                        .entry((true, parent))
                        .or_default()
                        .push((offset, root.key.as_str()));
                }
            } else if let Some((file, index)) = site.rsplit_once('#')
                && let Ok(index) = index.parse::<usize>()
            {
                groups
                    .entry((false, file))
                    .or_default()
                    .push((index, root.key.as_str()));
            }
        }
        for tests in groups.values_mut() {
            tests.sort_unstable();
        }
        groups
    }
    let before = order(base);
    let after = order(head);
    let mut out = Vec::new();
    for (group_key, old) in &before {
        let Some(new) = after.get(group_key) else {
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
                out.push((key, group_key.1));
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
                dynamic_registration: false,
            },
            parent: None,
            display: key.to_string(),
            fingerprint: Fingerprint(fp),
            reads_mutable: reads.iter().map(|s| (*s).to_string()).collect(),
            writes_mutable: reads.iter().map(|s| (*s).to_string()).collect(),
            effects: Vec::new(),
            unannotated_rust: Vec::new(),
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
            dynamic_registration: false,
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
