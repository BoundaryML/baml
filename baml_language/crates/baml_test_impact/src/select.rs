use std::collections::{BTreeMap, BTreeSet};

use crate::snapshot::{ImpactSnapshot, Io, RootKind, RootSnapshot, io_of_effects};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    All { reasons: Vec<String> },
    Some(SelectedTests),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SelectedTests {
    pub sites: Vec<String>,
    pub reasons: BTreeMap<String, Reason>,
    pub total: usize,
    pub known: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Reason {
    Added,
    Changed,
    HasEffects { effects: Vec<String> },
    SharedState {
        via: String,
        state: String,
        effects: Vec<String>,
    },
}

impl std::fmt::Display for Reason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Reason::Added => write!(f, "new test"),
            Reason::Changed => write!(f, "code it reaches changed"),
            Reason::HasEffects { effects } => write!(
                f,
                "has effects whose results can change between runs ({})",
                effects.join(", ")
            ),
            Reason::SharedState { via, state, .. } if state == crate::analyze::EXTERNAL_STATE => {
                write!(f, "shares outside state with changed `{via}`")
            }
            Reason::SharedState { via, state, .. } => {
                write!(f, "shares mutable global `{state}` with changed `{via}`")
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Assumptions {
    pub isolated_globals: bool,
    pub ignored_effects: BTreeSet<String>,
}

impl Assumptions {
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

    fn reads_environment(&self, root: &RootSnapshot) -> bool {
        root.io(&self.ignored_effects).reads_environment
    }

    fn effects_where(&self, root: &RootSnapshot, matter: impl Fn(Io) -> bool) -> Vec<String> {
        root.effects
            .iter()
            .filter(|effect| {
                !self.ignored_effects.contains(*effect) && matter(io_of_effects([effect.as_str()]))
            })
            .cloned()
            .collect()
    }

    fn reads<'a>(&self, root: &'a RootSnapshot) -> impl Iterator<Item = &'a String> {
        let io = root.io(&self.ignored_effects);
        let external = io.reads_external || io.writes_external;
        root.reads_mutable
            .iter()
            .filter(move |key| self.tracks(key, external))
    }

    fn writes<'a>(&self, root: &'a RootSnapshot) -> impl Iterator<Item = &'a String> {
        let external = root.io(&self.ignored_effects).writes_external;
        root.writes_mutable
            .iter()
            .filter(move |key| self.tracks(key, external))
    }

    fn tracks(&self, key: &str, external: bool) -> bool {
        if key == crate::analyze::EXTERNAL_STATE {
            external || self.ignored_effects.is_empty()
        } else {
            !self.isolated_globals
        }
    }
}

pub const USES_OTHER_PACKAGES: &str =
    "it uses code of other packages, which is not analyzed for changes";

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

    let environment: BTreeSet<&str> = head
        .roots
        .iter()
        .chain(&base.roots)
        .filter(|r| assumptions.reads_environment(r))
        .map(|r| r.key.as_str())
        .collect();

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
    let mut via: BTreeMap<&str, (&str, &str)> = BTreeMap::new();
    let mut queue: Vec<&str> = Vec::new();
    for &key in changed.iter().chain(&environment).chain(&source_readers) {
        if !via.contains_key(key) {
            via.insert(key, (key, ""));
            queue.push(key);
        }
    }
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
            })
        } else if source_readers.contains(root.key.as_str()) {
            Some(Reason::HasEffects {
                effects: assumptions.effects_where(root, external),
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

fn external(io: Io) -> bool {
    io.reads_external || io.writes_external
}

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
                effects: vec![]
            }
        );
        assert_eq!(
            reason("x"),
            Reason::HasEffects {
                effects: vec!["Clock".into()]
            }
        );
        assert_eq!(
            reason("y"),
            Reason::SharedState {
                via: "x".into(),
                state: crate::analyze::EXTERNAL_STATE.into(),
                effects: vec!["FsRead".into()],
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
