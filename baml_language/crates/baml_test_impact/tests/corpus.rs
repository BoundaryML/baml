//! The analysis over the `baml_tests` corpus: hundreds of files that use every
//! language feature. It must cover the whole corpus (nothing incomplete), be
//! deterministic, and narrow: a typical test reaches a small part of it.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use baml_db::{ProjectDatabase, SourceRootKind, SourceRootSpec};
use baml_test_impact::{ImpactGraph, RootKind};

fn corpus() -> (PathBuf, Vec<(PathBuf, String)>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_tests/baml_src");
    let root = std::fs::canonicalize(root).expect("the corpus exists");
    let mut files = Vec::new();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("a readable directory") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "baml") {
                let text = std::fs::read_to_string(&path).expect("a readable file");
                files.push((path, text));
            }
        }
    }
    files.sort();
    (root, files)
}

/// For each root (by index), the roots `select` adds when that root changes,
/// by its shared-state rule: the roots that read what it can write,
/// transitively, then the writers of what any of those read. The root itself
/// is included.
fn shared_state_selection(roots: &[baml_test_impact::RootSnapshot]) -> Vec<Vec<usize>> {
    use std::collections::{BTreeMap, BTreeSet};

    let mut readers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut writers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, r) in roots.iter().enumerate() {
        for state in &r.reads_mutable {
            readers.entry(state.as_str()).or_default().push(i);
        }
        for state in &r.writes_mutable {
            writers.entry(state.as_str()).or_default().push(i);
        }
    }
    (0..roots.len())
        .map(|start| {
            let mut seen: BTreeSet<usize> = BTreeSet::from([start]);
            let mut queue = vec![start];
            let mut expanded: BTreeSet<&str> = BTreeSet::new();
            while let Some(i) = queue.pop() {
                for state in &roots[i].writes_mutable {
                    if !expanded.insert(state.as_str()) {
                        continue;
                    }
                    for &reader in &readers[state.as_str()] {
                        if seen.insert(reader) {
                            queue.push(reader);
                        }
                    }
                }
            }
            let mut queue: Vec<usize> = seen.iter().copied().collect();
            let mut expanded: BTreeSet<&str> = BTreeSet::new();
            while let Some(i) = queue.pop() {
                for state in &roots[i].reads_mutable {
                    if !expanded.insert(state.as_str()) {
                        continue;
                    }
                    for &writer in writers.get(state.as_str()).into_iter().flatten() {
                        if seen.insert(writer) {
                            queue.push(writer);
                        }
                    }
                }
            }
            seen.into_iter().collect()
        })
        .collect()
}

#[test]
#[allow(clippy::print_stdout)] // The measurements, for `--no-capture`.
fn the_corpus_is_analyzed_completely_and_narrowly() {
    let (root, files) = corpus();
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let package = db
        .add_source_root(SourceRootSpec::new(&root, SourceRootKind::Workspace))
        .expect("a workspace root");
    db.add_or_update_files_in(
        package,
        files
            .iter()
            .map(|(path, text)| (path.as_path(), text.as_str())),
    )
    .unwrap();

    // Type-check first: the command compiles the head anyway, so what the
    // analysis adds is what it costs on top of a checked database.
    let started = Instant::now();
    assert!(baml_db::CheckedWorld::collect(&db, package).is_ok());
    let checked = started.elapsed();
    let started = Instant::now();
    let graph = ImpactGraph::build(&db, package);
    let built = started.elapsed();
    let started = Instant::now();
    let snapshot = graph.snapshot();
    let hashed = started.elapsed();

    assert_eq!(graph.incomplete(), &[] as &[String]);
    assert!(snapshot.incomplete.is_empty());
    assert_eq!(snapshot, ImpactGraph::build(&db, package).snapshot());

    let nodes = graph.keys().len();
    let tests: Vec<_> = snapshot
        .roots
        .iter()
        .filter(|r| matches!(r.kind, RootKind::Test { .. }))
        .collect();
    let mut sizes: Vec<usize> = tests
        .iter()
        .map(|r| graph.closure(&r.key).expect("a root").len())
        .collect();
    sizes.sort_unstable();
    let median = sizes[sizes.len() / 2];
    println!(
        "{} files, {nodes} nodes, {} tests; check {checked:?}, build {built:?}, hash {hashed:?}; \
         closure median {median}, max {}",
        files.len(),
        tests.len(),
        sizes.last().copied().unwrap_or(0),
    );
    // Test keys are unique, and so are their sites.
    let mut sites: Vec<&str> = tests
        .iter()
        .map(|r| r.kind.site().expect("test or testset root has a site"))
        .collect();
    sites.sort_unstable();
    let count = sites.len();
    sites.dedup();
    assert_eq!(sites.len(), count, "two tests share a site");
    // Narrow: the median test reaches under a tenth of the corpus.
    assert!(median * 10 < nodes, "median closure {median} of {nodes}");
}

/// Every user function a corpus test executed is in what selects it: its
/// closure, the whole package through `current()`, or the closures of the
/// roots it shares mutable state with.
///
/// The check is against what actually ran. It reads `BAML_TEST_IMPACT_EXECUTED`,
/// a JSON dump of a telemetry recording of the corpus run: for each test
/// lambda, its source location and the locations of every user function
/// executed under it, spawned tasks included. To make one, from
/// `baml_language/`:
///
/// ```text
/// cp -R crates/baml_tests/baml_src "$TMP/corpus"
/// target/debug/baml-cli test --project-dir "$TMP/corpus"
/// python3 crates/baml_test_impact/scripts/dump_executed.py \
///     "$TMP/corpus/.baml/btel/query.sqlite" "$TMP/executed.json"
/// BAML_TEST_IMPACT_EXECUTED="$TMP/executed.json" cargo nextest run \
///     -p baml_test_impact --run-ignored only -E 'test(executed_functions)'
/// ```
///
/// A function the recording names but does not define (code compiled at run
/// time by `reflect.Package.compile`) has no location, and
/// is counted, not checked: its source is a string inside a declaration the
/// test reaches.
#[test]
#[ignore = "needs BAML_TEST_IMPACT_EXECUTED"]
#[allow(clippy::print_stdout)]
fn executed_functions_are_within_static_reach() {
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    let dump = std::env::var("BAML_TEST_IMPACT_EXECUTED").expect("BAML_TEST_IMPACT_EXECUTED");
    let records: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(dump).expect("the dump")).expect("JSON");

    let (root, files) = corpus();
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let package = db
        .add_source_root(SourceRootSpec::new(&root, SourceRootKind::Workspace))
        .expect("a workspace root");
    db.add_or_update_files_in(
        package,
        files
            .iter()
            .map(|(path, text)| (path.as_path(), text.as_str())),
    )
    .unwrap();
    let graph = ImpactGraph::build(&db, package);
    let snapshot = graph.snapshot();

    // File, to its declarations' spans and keys, sorted by start.
    let mut by_file: HashMap<String, Vec<(u32, u32, String)>> = HashMap::new();
    for (key, span) in graph.spans() {
        let file = key.split("::").next().expect("a file").to_string();
        by_file
            .entry(file)
            .or_default()
            .push((span.start, span.end, key));
    }
    for spans in by_file.values_mut() {
        spans.sort();
    }
    let node_at = |file: &str, offset: u32| -> Option<&str> {
        let spans = by_file.get(file)?;
        let at = spans.partition_point(|(start, _, _)| *start <= offset);
        let (start, end, key) = &spans[at.checked_sub(1)?];
        (*start <= offset && offset < *end).then_some(key.as_str())
    };

    // Each test, to the roots whose change selects it through shared state
    // (itself included), as `select` computes them.
    let mut selected_by: HashMap<&str, Vec<&str>> = HashMap::new();
    for (i, selection) in shared_state_selection(&snapshot.roots)
        .into_iter()
        .enumerate()
    {
        for j in selection {
            selected_by
                .entry(snapshot.roots[j].key.as_str())
                .or_default()
                .push(snapshot.roots[i].key.as_str());
        }
    }
    let mut test_reach: HashMap<&str, BTreeSet<String>> = HashMap::new();

    let all: BTreeSet<String> = graph.keys().into_iter().collect();
    let ambient_files: BTreeSet<String> = graph
        .ambient()
        .into_iter()
        .filter_map(|key| {
            key.split_once("::synthetic:")
                .map(|(file, _)| file.to_owned())
        })
        .collect();
    let mut checked = 0usize;
    let mut unowned = 0usize;
    // Checks an edge decided: the function is in another declaration.
    let mut elsewhere = 0usize;
    // Of those, the ones only `current()` or shared state account for.
    let mut beyond_closure = 0usize;
    let mut own: HashMap<&str, BTreeSet<String>> = HashMap::new();
    let mut beyond: BTreeMap<String, usize> = BTreeMap::new();
    let mut unchecked: BTreeMap<String, usize> = BTreeMap::new();
    let mut unresolved: BTreeSet<String> = BTreeSet::new();
    let mut violations: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for record in &records {
        let lambda = record["lambda"].as_str().unwrap();
        let loc = &record["root"][0];
        let (file, offset) = (
            loc[0].as_str().unwrap(),
            u32::try_from(loc[1].as_u64().unwrap()).unwrap(),
        );
        let test = node_at(file, offset)
            .unwrap_or_else(|| panic!("{lambda} at {file}:{offset} is in no declaration"));
        assert!(
            test.contains("::test:"),
            "{lambda} is in {test}, not a test"
        );
        let reach: &BTreeSet<String> = if graph.reaches_whole_package(test) == Some(true) {
            &all
        } else {
            test_reach.entry(test).or_insert_with(|| {
                selected_by[test]
                    .iter()
                    .flat_map(|root| graph.closure(root).expect("a root"))
                    .collect()
            })
        };
        for executed in record["executed"].as_array().unwrap() {
            let fqn = executed["fqn"].as_str().unwrap();
            let candidates = executed["at"].as_array().unwrap();
            let mut ok = false;
            let mut located = false;
            // Lambda names carry no namespace, so one name can have several
            // locations; the function is accounted for if any of them is.
            let mut nodes: Vec<&str> = Vec::new();
            for at in candidates {
                let (f, o) = (
                    at[0].as_str().unwrap(),
                    u32::try_from(at[1].as_u64().unwrap()).unwrap(),
                );
                if f == "unlocated" || f == "registrar" {
                    continue;
                }
                located = true;
                match node_at(f, o) {
                    // Outside every declaration: the file's unowned node,
                    // which every root reaches.
                    None if ambient_files.contains(f) => {
                        unowned += 1;
                        ok = true;
                    }
                    None => {
                        unresolved.insert(format!("{fqn} at {f}:{o}"));
                    }
                    Some(node) => {
                        ok |= reach.contains(node);
                        nodes.push(node);
                    }
                }
            }
            if ok && !nodes.is_empty() && !nodes.contains(&test) {
                elsewhere += 1;
                let closure = own
                    .entry(test)
                    .or_insert_with(|| graph.closure(test).expect("a root").into_iter().collect());
                if !nodes.iter().any(|n| closure.contains(*n)) {
                    beyond_closure += 1;
                    let why = if graph.reaches_whole_package(test) == Some(true) {
                        "current()"
                    } else {
                        "shared state"
                    };
                    *beyond
                        .entry(format!("{test} -> {nodes:?} via {why}"))
                        .or_default() += 1;
                }
            }
            if !located {
                *unchecked.entry(fqn.to_string()).or_default() += 1;
                continue;
            }
            checked += 1;
            if !ok {
                violations
                    .entry(test.to_string())
                    .or_default()
                    .insert(format!("{fqn} in {nodes:?}"));
            }
        }
    }
    println!("unchecked (no source location): {unchecked:?}");
    println!("unresolved source locations: {unresolved:?}");
    for line in &beyond {
        println!("beyond the closure: {line:?}");
    }
    println!(
        "{} test lambdas, {checked} executed functions checked ({elsewhere} in another \
         declaration, {beyond_closure} of them outside the test's own closure), {unowned} outside \
         declarations, {} tests with violations",
        records.len(),
        violations.len()
    );
    for (test, missing) in &violations {
        println!("{test}:");
        for m in missing {
            println!("    {m}");
        }
    }
    assert!(violations.is_empty());
}

/// How many tests an edit to each declaration of the corpus selects, written
/// as JSON to `BAML_TEST_IMPACT_BLAST`: predicted from the graph for every
/// declaration, and measured with `select` for a sample, by adding a doc
/// comment to the declaration (a change the analysis counts) and comparing
/// snapshots.
#[test]
#[ignore = "needs BAML_TEST_IMPACT_BLAST"]
#[allow(clippy::print_stdout)]
fn blast_radius() {
    use std::collections::{BTreeMap, BTreeSet, HashMap};

    use baml_test_impact::Selection;

    let out = std::env::var("BAML_TEST_IMPACT_BLAST").expect("BAML_TEST_IMPACT_BLAST");
    let (root, files) = corpus();
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let package = db
        .add_source_root(SourceRootSpec::new(&root, SourceRootKind::Workspace))
        .expect("a workspace root");
    db.add_or_update_files_in(
        package,
        files
            .iter()
            .map(|(path, text)| (path.as_path(), text.as_str())),
    )
    .unwrap();
    assert!(baml_db::CheckedWorld::collect(&db, package).is_ok());
    let graph = ImpactGraph::build(&db, package);
    let base = graph.snapshot();

    // Roots connected through shared state, ignoring direction: the clusters
    // the shared-state rule works within.
    let mut readers: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, r) in base.roots.iter().enumerate() {
        for global in &r.reads_mutable {
            readers.entry(global.as_str()).or_default().push(i);
        }
    }
    let mut component = vec![usize::MAX; base.roots.len()];
    let mut members: Vec<Vec<usize>> = Vec::new();
    for start in 0..base.roots.len() {
        if component[start] != usize::MAX {
            continue;
        }
        let id = members.len();
        component[start] = id;
        let mut list = vec![start];
        let mut at = 0;
        while at < list.len() {
            for global in &base.roots[list[at]].reads_mutable {
                for &other in &readers[global.as_str()] {
                    if component[other] == usize::MAX {
                        component[other] = id;
                        list.push(other);
                    }
                }
            }
            at += 1;
        }
        members.push(list);
    }
    let is_test = |i: usize| matches!(base.roots[i].kind, RootKind::Test { .. });
    let tests_in = |id: usize| members[id].iter().filter(|&&i| is_test(i)).count();
    let mut largest: Vec<usize> = (0..members.len()).collect();
    largest.sort_by_key(|&id| std::cmp::Reverse(tests_in(id)));
    let mut components_json = Vec::new();
    for &id in largest.iter().take(5) {
        let mut globals: BTreeMap<&str, usize> = BTreeMap::new();
        for &i in &members[id] {
            for g in &base.roots[i].reads_mutable {
                *globals.entry(g.as_str()).or_default() += 1;
            }
        }
        let mut globals: Vec<_> = globals.into_iter().collect();
        globals.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
        let whole_roots: Vec<&str> = members[id]
            .iter()
            .filter(|&&i| graph.reaches_whole_package(&base.roots[i].key) == Some(true))
            .map(|&i| base.roots[i].key.as_str())
            .collect();
        println!(
            "component: {} tests, {} roots, globals {:?}, whole-package roots {:?}",
            tests_in(id),
            members[id].len(),
            &globals[..globals.len().min(12)],
            &whole_roots[..whole_roots.len().min(8)]
        );
        components_json.push(serde_json::json!({
            "tests": tests_in(id),
            "globals": globals.iter().map(|(g, n)| serde_json::json!([g, n])).collect::<Vec<_>>(),
            "whole_package_roots": whole_roots,
        }));
    }

    // Each root, to the tests a change to it selects, as a bit set over test
    // indices; a node's prediction is the union over the roots that reach it.
    let all_keys = graph.keys();
    let test_index: HashMap<usize, usize> = (0..base.roots.len())
        .filter(|&i| is_test(i))
        .enumerate()
        .map(|(bit, i)| (i, bit))
        .collect();
    let words = test_index.len().div_ceil(64);
    let selects: Vec<Vec<u64>> = shared_state_selection(&base.roots)
        .into_iter()
        .map(|roots| {
            let mut bits = vec![0u64; words];
            for i in roots {
                if let Some(&bit) = test_index.get(&i) {
                    bits[bit / 64] |= 1 << (bit % 64);
                }
            }
            bits
        })
        .collect();
    let mut reached_by: HashMap<String, Vec<u64>> = HashMap::new();
    let mut whole: BTreeSet<usize> = BTreeSet::new();
    let mut direct: HashMap<String, usize> = HashMap::new();
    for (i, r) in base.roots.iter().enumerate() {
        let closure = if graph.reaches_whole_package(&r.key) == Some(true) {
            whole.insert(component[i]);
            all_keys.clone()
        } else {
            graph.closure(&r.key).expect("a root")
        };
        for key in closure {
            if is_test(i) {
                *direct.entry(key.clone()).or_default() += 1;
            }
            let bits = reached_by.entry(key).or_insert_with(|| vec![0u64; words]);
            for (word, add) in bits.iter_mut().zip(&selects[i]) {
                *word |= add;
            }
        }
    }
    let total = base
        .roots
        .iter()
        .filter(|r| matches!(r.kind, RootKind::Test { .. }))
        .count();
    let ambient: BTreeSet<String> = graph.ambient().into_iter().collect();
    // Tests that read external inputs or the project files run on every
    // source edit, with what they share state with.
    let mut always = vec![0u64; words];
    for (i, r) in base.roots.iter().enumerate() {
        if r.io(&std::collections::BTreeSet::new()).reads_environment
            || r.reads_mutable
                .iter()
                .any(|state| state == baml_test_impact::EXTERNAL_STATE)
        {
            for (word, add) in always.iter_mut().zip(&selects[i]) {
                *word |= add;
            }
        }
    }
    let predicted = |key: &str| -> usize {
        if ambient.contains(key) {
            return total;
        }
        let bits = reached_by.get(key).unwrap_or(&always);
        bits.iter()
            .zip(&always)
            .map(|(w, a)| (w | a).count_ones() as usize)
            .sum()
    };

    let spans: HashMap<String, std::ops::Range<u32>> = graph.spans().into_iter().collect();
    let mut nodes = Vec::new();
    for key in &all_keys {
        let kind = key
            .split("::")
            .nth(1)
            .and_then(|rest| rest.split(':').next())
            .unwrap_or("?")
            .to_string();
        nodes.push(serde_json::json!({
            "key": key,
            "kind": kind,
            "reach": direct.get(key).copied().unwrap_or(0),
            "selected": predicted(key),
        }));
    }

    // Measured: a doc comment on a sample of declarations, one at a time.
    let by_rel: HashMap<String, usize> = files
        .iter()
        .enumerate()
        .map(|(i, (path, _))| {
            let rel = path
                .strip_prefix(&root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, i)
        })
        .collect();
    let mut sample: Vec<&String> = all_keys
        .iter()
        .filter(|k| spans.contains_key(*k) && !k.contains("::test:"))
        .collect();
    // Deterministic: every Nth declaration (`BAML_TEST_IMPACT_BLAST_STEP`,
    // 97 by default; 0 measures none).
    let step: usize = std::env::var("BAML_TEST_IMPACT_BLAST_STEP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(97);
    sample = if step == 0 {
        Vec::new()
    } else {
        sample.into_iter().step_by(step).collect()
    };
    let mut measured = Vec::new();
    for key in sample {
        let rel = key.split("::").next().unwrap();
        let Some(&file) = by_rel.get(rel) else {
            continue;
        };
        let (path, text) = &files[file];
        let at = spans[key.as_str()].start as usize;
        let edited = format!("{}/// impact probe\n{}", &text[..at], &text[at..]);
        db.add_or_update_files_in(package, [(path.as_path(), edited.as_str())])
            .unwrap();
        let head = ImpactGraph::build(&db, package).snapshot();
        db.add_or_update_files_in(package, [(path.as_path(), text.as_str())])
            .unwrap();
        let (count, all) =
            match baml_test_impact::select(&base, &head, &baml_test_impact::Assumptions::default())
            {
                Selection::Some(s) => (s.sites.len(), None),
                Selection::All { reasons } => (total, Some(reasons.join("; "))),
            };
        measured.push(serde_json::json!({
            "key": key,
            "predicted": predicted(key),
            "measured": count,
            "all": all,
        }));
    }
    let mismatches = measured
        .iter()
        .filter(|m| m["all"].is_null() && m["predicted"] != m["measured"])
        .count();
    println!(
        "{} nodes, {total} tests, {} measured, {mismatches} mismatches, {} whole-package components",
        nodes.len(),
        measured.len(),
        whole.len()
    );
    std::fs::write(
        out,
        serde_json::to_string(&serde_json::json!({
            "total_tests": total,
            "nodes": nodes,
            "measured": measured,
            "components": components_json,
        }))
        .unwrap(),
    )
    .unwrap();
}

/// The baseline for BEP-91: what each corpus root reads, writes, and whether
/// it reads the environment. Moving the classification of IO builtins onto
/// their declarations, and then onto inferred effects, must leave this
/// unchanged except for listed classification fixes.
#[test]
fn root_flags_baseline() {
    let (root, files) = corpus();
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let package = db
        .add_source_root(SourceRootSpec::new(&root, SourceRootKind::Workspace))
        .expect("a workspace root");
    db.add_or_update_files_in(
        package,
        files
            .iter()
            .map(|(path, text)| (path.as_path(), text.as_str())),
    )
    .unwrap();
    let snapshot = ImpactGraph::build(&db, package).snapshot();
    let lines: Vec<String> = snapshot
        .roots
        .iter()
        .map(|r| {
            let flag = |on: bool, c: char| if on { c } else { '-' };
            let reads = r
                .reads_mutable
                .iter()
                .any(|s| baml_test_impact::is_external_state(s));
            let writes = r
                .writes_mutable
                .iter()
                .any(|s| baml_test_impact::is_external_state(s));
            let globals = r
                .reads_mutable
                .iter()
                .filter(|s| !baml_test_impact::is_external_state(s) && !s.starts_with("$capture:"))
                .count();
            format!(
                "{}{}{} g{globals} {}",
                flag(reads, 'r'),
                flag(writes, 'w'),
                flag(
                    r.io(&std::collections::BTreeSet::new()).reads_environment,
                    'e'
                ),
                r.key
            )
        })
        .collect();
    insta::assert_snapshot!(lines.join("\n"));
}
