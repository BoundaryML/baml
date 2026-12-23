// root.TestCollector: collector for tests and testsets.
// `registry` creates a TestCollector, runs every `TestFile` the package
// declares against it, then reads collector.tests and collector.testsets.

class TestRegistration {
    name: string,
    body: TestBody,
    runner: TestRunner?,
    /// The static declaration this entry was registered from (see
    /// `TestCollector.register_test_at`). Nested tests append their byte offset.
    site: string?,
}

class TestSetRegistration {
    name: string,
    collector: TestSetBody,
    runner: TestSetRunner?,
    /// The static declaration this entry was registered from (see
    /// `TestCollector.register_test_set_at`). Nested testsets append their byte offset.
    site: string?,
}

/// Registration failures are structural discovery errors, not failed tests.
/// Callers must let this typed error escape instead of converting it into a
/// synthetic "(failed to expand)" leaf.
class InvalidTestName {
    message: string,
}

class TestCollector {
    prefix: string,
    source_site: string?,
    tests: TestRegistration[],
    testsets: TestSetRegistration[],
    // How many registered names count as duplicates of each id, for tests
    // and for testsets. Registration keeps them; editing `tests` or
    // `testsets` directly does not.
    test_counts: map<string, int>,
    testset_counts: map<string, int>,

    function new(prefix: string) -> TestCollector {
        TestCollector {
            prefix: prefix,
            source_site: null,
            tests: [],
            testsets: [],
            test_counts: {},
            testset_counts: {},
        }
    }

    function register_test(self, name: string, body: TestBody, runner: TestRunner?) -> void {
        self._register_test(name, body, runner, null)
    }

    function _register_test(
        self,
        name: string,
        body: TestBody,
        runner: TestRunner?,
        declaration_offset: int?,
    ) -> void {
        let full_name = root._qualified_test_name("test", self.prefix, name);
        let _ = self.tests.push(TestRegistration {
            name: root._claim_test_name(self.test_counts, full_name),
            body: body,
            runner: runner,
            site: self._nested_site(declaration_offset),
        });
    }

    function register_test_set(
        self,
        name: string,
        collector: TestSetBody,
        runner: TestSetRunner?,
    ) -> void {
        self._register_test_set(name, collector, runner, null)
    }

    function _register_test_set(
        self,
        name: string,
        collector: TestSetBody,
        runner: TestSetRunner?,
        declaration_offset: int?,
    ) -> void {
        let full_name = root._qualified_test_name("testset", self.prefix, name);
        let _ = self.testsets.push(TestSetRegistration {
            name: root._claim_test_name(self.testset_counts, full_name),
            collector: collector,
            runner: runner,
            site: self._nested_site(declaration_offset),
        });
    }

    function _nested_site(self, declaration_offset: int?) -> string? {
        match ((self.source_site, declaration_offset)) {
            (let base: string, let offset: int) => base + "@" + string.from(offset),
            _ => null,
        }
    }

    /// Compiler-only top-level registration entry points. The owner is derived
    /// from the declaring file (`root` plus its BAML namespaces); nested items use
    /// the compiler's nested methods above and inherit this canonical prefix. `site`
    /// names the declaration statically (`<file key>#<index>`), so a caller can
    /// keep a subset of declarations without knowing their runtime names (see
    /// `TestRegistry.retain_sites`).
    function register_test_at(
        self,
        owner: string,
        name: string,
        body: TestBody,
        runner: TestRunner?,
        site: string,
    ) -> void {
        let full_name = root._qualified_test_name("test", owner, name);
        let _ = self.tests.push(TestRegistration {
            name: root._claim_test_name(self.test_counts, full_name),
            body: body,
            runner: runner,
            site: site,
        });
    }

    function register_test_set_at(
        self,
        owner: string,
        name: string,
        collector: TestSetBody,
        runner: TestSetRunner?,
        site: string,
    ) -> void {
        let full_name = root._qualified_test_name("testset", owner, name);
        let _ = self.testsets.push(TestSetRegistration {
            name: root._claim_test_name(self.testset_counts, full_name),
            collector: collector,
            runner: runner,
            site: site,
        });
    }
}

/// (internal) `name` under `prefix`, the canonical id before any duplicate
/// suffix. `kind` is "test" or "testset", for the error.
function _qualified_test_name(kind: string, prefix: string, name: string) -> string {
    if (name.includes("::")) {
        throw InvalidTestName {
            message: kind + " name may not contain reserved separator `::`: " + name,
        };
    }
    if (prefix == "") {
        name
    } else {
        prefix + "::" + name
    }
}

/// (internal) The id a registration takes when `count` earlier ones already
/// count as duplicates of `full_name`: `name`, then `name#2`, `name#3`, ...
function _numbered_test_name(full_name: string, count: int) -> string {
    if (count > 0) {
        full_name + "#" + string.from(count + 1)
    } else {
        full_name
    }
}

/// (internal) Number `full_name` against `counts`, and count the id it takes.
/// An id counts toward itself and toward its prefix before every `#`, so an
/// explicit `name#x` is a duplicate of `name`.
function _claim_test_name(counts: map<string, int>, full_name: string) -> string {
    let final_name = root._numbered_test_name(full_name, counts.get(full_name) ?? 0);
    let parts = final_name.split("#");
    let counted = parts[0];
    for (let i = 1; i < parts.length(); i += 1) {
        counts.set(counted, (counts.get(counted) ?? 0) + 1);
        counted = counted + "#" + parts[i];
    }
    counts.set(counted, (counts.get(counted) ?? 0) + 1);
    final_name
}

/// One source file's top-level `test` / `testset` blocks. The compiler
/// declares one per file with tests, as a global of the declaring package,
/// and lists them all in that package's `$tests`: `register` registers the
/// file's blocks on the collector it is given.
class TestFile {
    register: TestSetBody,

    function new(register: TestSetBody) -> TestFile {
        TestFile { register: register }
    }
}

implement reflect._TestSource for TestFile {
    function package_tests(self, package: reflect.Package) -> map<string, () -> null throws unknown>
        throws unknown
    {
        let tests: map<string, () -> null throws unknown> = {};
        for (let registered in root.registry(package = package).collector.tests) {
            tests.set(registered.name, registered.body);
        }
        tests
    }
}

/// The tests `package` declares, unexpanded. The compiler lists a package's
/// `TestFile`s in one global named `$tests`, in file order, declared in the
/// namespace of the package's first test file; each listed registrar is run
/// against one collector. A package with no tests has no list. Defaults
/// to the program's root package, which is what a host that runs tests asks
/// for.
function registry(package: reflect.Package = reflect.Package.root()) -> TestRegistry {
    let collector = TestCollector.new("");
    let globals = package.globals();
    for (let name in globals.keys()) {
        if (name.ends_with(".$tests")) {
            if let sources: reflect._TestSource[] = globals[name] {
                for (let source in sources) {
                    if let file: TestFile = source {
                        (file.register)(collector)
                    }
                }
            }
        }
    }
    TestRegistry.new(collector)
}

// --- Serialization wire types ---

class SerializedTest {
    type: string, // "test" | "lazyTestSet"
    name: string,
}

class SerializedTestSet {
    name: string,
    items: SerializedTestDef[],
    loadingTimeMs: int,
}

type SerializedTestDef = SerializedTest | SerializedTestSet;

// --- TestRegistry: wraps a TestCollector with lazy expansion state ---

class TestRegistry {
    collector: TestCollector,
    expansions: map<string, TestRegistry>,
    loading_time_ms: int,
    /// Per-testset `Only(sites)` child filters populated by `retain_site_tree`.
    /// Absent key means `All` (keep every child registered inside that testset).
    nested_only: map<string, string[]>,
    known_sites: map<string, bool>,
    everything_analyzed: bool,

    function new(collector: TestCollector) -> TestRegistry {
        TestRegistry {
            collector: collector,
            expansions: {},
            loading_time_ms: 0,
            nested_only: {},
            known_sites: {},
            everything_analyzed: false,
        }
    }

    /// Serialize registry to pure-data list for the UI.
    /// Checks expansions map to determine lazy vs expanded for each testset.
    ///
    /// Tests are serialized before testsets by design — tests are leaf items,
    /// testsets are containers.
    function serialize(self) -> SerializedTestDef[] {
        let items: SerializedTestDef[] = [];
        for (let t in self.collector.tests) {
            items.push(SerializedTest {
                type: "test",
                name: t.name,
            })
        }
        for (let ts in self.collector.testsets) {
            let expanded = self.expansions.get(ts.name);
            match (expanded) {
                let sub: TestRegistry => {
                    items.push(SerializedTestSet {
                        name: ts.name,
                        items: sub.serialize(),
                        loadingTimeMs: sub.loading_time_ms,
                    })
                },
                null => {
                    items.push(SerializedTest {
                        type: "lazyTestSet",
                        name: ts.name,
                    })
                },
            }
        }
        return items;
    }

    /// Find test by name in root collector, then recurse into expanded sub-registries.
    function run_test(self, name: string) -> TestReport {
        // Check tests in this registry's collector
        for (let t in self.collector.tests) {
            if (t.name == name) {
                return root._run_test(t.body, t.runner, root._default_test_timeout_ms());
            }
        }
        // Recurse into expanded sub-registries
        for (let (let k, let sub) in self.expansions.entries()) {
            // Check if the name could be in this sub-registry (segment-aware prefix match)
            if (name.starts_with(k + "::")) {
                return sub.run_test(name);
            }
        }
        throw ("Test not found: " + name);
    }

    function run_testset(self, name: string) -> TestSetReport {
        for (let ts in self.collector.testsets) {
            if (ts.name == name) {
                return root._run_testset(
                    root._testset_children(
                        self._expand_testset_registry(ts),
                        root._test_run(0, root._default_test_timeout_ms()),
                        ts.runner != null,
                    ),
                    ts.runner,
                );
            }
        }
        for (let (let k, let sub) in self.expansions.entries()) {
            if (name.starts_with(k + "::")) {
                return sub.run_testset(name);
            }
        }
        throw ("TestSet not found: " + name);
    }

    function run_all(self) -> TestSetReport {
        root._run_testset(
            root._testset_children(
                self,
                root._test_run(0, root._default_test_timeout_ms()),
                false,
            ),
            null,
        )
    }

    /// CLI entry point: glob-filter in BAML, run (honoring testset runners), and
    /// flatten into a tolerated-aware flat report the Rust driver prints directly.
    ///   * no filters -> run_all (whole tree)
    ///   * any filter -> glob the leaf names, then run the selection (parent runners
    ///                   still apply to the selected subset)
    function run_filtered(
        self,
        profile_include: string[],
        profile_exclude: string[],
        cli_include: string[],
        cli_exclude: string[],
        max_concurrency: int,
        timeout_ms: int,
        priority_names: string[],
        priority_values: float[],
        fail_fast: string,
        cutoff_ratio: float,
    ) -> FlatTestReport {
        // Always discover the selected leaf IDs first. Besides supplying canonical
        // console identities, this makes structural registration errors actionable
        // even when the unfiltered execution path preserves run_all semantics.
        let selected_names = root._select_names_layered(
            self,
            profile_include,
            profile_exclude,
            cli_include,
            cli_exclude,
        );
        let run = root._test_run(max_concurrency, timeout_ms);
        run.schedule = root._schedule(priority_names, priority_values, fail_fast, cutoff_ratio);
        let report = if (
            profile_include.length() == 0
                && profile_exclude.length() == 0
                && cli_include.length() == 0
                && cli_exclude.length() == 0
        ) {
            root._run_testset(root._testset_children(self, run, false), null)
        } else {
            root._run_testset(
                root._testset_children_selected(self, selected_names, run, false),
                null,
            )
        };
        let flat = root._flatten_with_tolerated(report, selected_names);
        root._collect_priorities(self, run.schedule, flat.priorities);
        flat
    }

    /// Keep only the top-level registrations declared at one of `sites`, before
    /// any testset is expanded. Incremental test selection (`baml test
    /// --since REV --incremental`) uses this: it knows which declarations a change can
    /// affect, but not the names they register at run time. Registration has
    /// already run for every declaration, so names (including `#N` duplicate
    /// suffixes) are the same as in an unpruned run.
    ///
    /// `known` is every site the selection analyzed. A registration without a
    /// site, or with a site not in `known`, is one the selection could not see,
    /// so it is kept. `known` is null only when nothing changed, and then only
    /// `sites` (empty) is kept.
    function retain_sites(self, sites: string[], known: string[]?) -> null {
        self.retain_site_tree(sites, {}, known)
    }

    /// Recursive version of [`Self::retain_sites`]: keeps only top-level
    /// registrations in `sites`, and for any `testset` whose site appears in
    /// `nested_only`, filters its expanded children to only the listed child
    /// sites (recursively at arbitrary nesting depth). A `testset` whose site
    /// is absent from `nested_only` keeps all children it registers (`All`),
    /// while an empty array (`Only({})`) runs the collector for its side
    /// effects and discards all analyzed children.
    function retain_site_tree(
        self,
        sites: string[],
        nested_only: map<string, string[]>,
        known: string[]?,
    ) -> null {
        let analyzed: map<string, bool> = {};
        let everything_analyzed = match (known) {
            let k: string[] => {
                for (let s in k) {
                    let _ = analyzed.set(s, true);
                }
                false
            },
            null => true,
        };
        self.nested_only = nested_only;
        self.known_sites = analyzed;
        self.everything_analyzed = everything_analyzed;
        root._filter_collector_sites(self.collector, sites, analyzed, everything_analyzed);
        self._filter_cached_expansions(nested_only, analyzed, everything_analyzed, known);
        null
    }

    function _filter_cached_expansions(
        self,
        nested_only: map<string, string[]>,
        analyzed: map<string, bool>,
        everything_analyzed: bool,
        known: string[]?,
    ) -> null {
        let kept: map<string, TestRegistry> = {};
        for (let ts in self.collector.testsets) {
            match (self.expansions.get(ts.name)) {
                let sub: TestRegistry => {
                    let filtered = false;
                    match (ts.site) {
                        let parent_site: string => {
                            match (nested_only.get(parent_site)) {
                                let child_sites: string[] => {
                                    sub.retain_site_tree(child_sites, nested_only, known);
                                    filtered = true;
                                },
                                null => {},
                            }
                        },
                        null => {},
                    }
                    if (!filtered) {
                        sub.nested_only = nested_only;
                        sub.known_sites = analyzed;
                        sub.everything_analyzed = everything_analyzed;
                        sub._filter_cached_expansions(
                            nested_only,
                            analyzed,
                            everything_analyzed,
                            known,
                        );
                    }
                    let _ = kept.set(ts.name, sub);
                },
                null => {},
            }
        }
        self.expansions = kept;
        null
    }

    /// CLI `--list` support: the selected leaf names, without running anything.
    function list_filtered(
        self,
        profile_include: string[],
        profile_exclude: string[],
        cli_include: string[],
        cli_exclude: string[],
    ) -> string[] {
        root._select_names_layered(
            self,
            profile_include,
            profile_exclude,
            cli_include,
            cli_exclude,
        )
    }

    /// List selected leaves with their scheduling priorities.
    function list_filtered_ranked(
        self,
        profile_include: string[],
        profile_exclude: string[],
        cli_include: string[],
        cli_exclude: string[],
        priority_names: string[],
        priority_values: float[],
    ) -> (string[], map<string, float>) {
        let names = self.list_filtered(profile_include, profile_exclude, cli_include, cli_exclude);
        let priorities: map<string, float> = {};
        root._collect_priorities(
            self,
            root._schedule(priority_names, priority_values, "off", 0.0),
            priorities,
        );
        (names, priorities)
    }

    /// Expand a lazy testset by name. Searches recursively through expanded
    /// sub-registries so nested testsets can be expanded too.
    function expand_set(self, name: string) -> SerializedTestDef[] {
        // Try root collector first
        for (let ts in self.collector.testsets) {
            if (ts.name == name) {
                self._expand_testset_registry(ts);
                return self.serialize();
            }
        }
        // Search in expanded sub-registries using segment-aware prefix match
        for (let (let k, let sub) in self.expansions.entries()) {
            if (name.starts_with(k + "::")) {
                return sub.expand_set(name);
            }
        }
        throw ("TestSet not found for expansion: " + name);
    }

    function _expand_testset_registry(self, ts: TestSetRegistration) -> TestRegistry {
        match (self.expansions.get(ts.name)) {
            let existing: TestRegistry => existing,
            null => {
                let start = baml.time.Instant.now();
                let sub_collector = TestCollector.new(ts.name);
                sub_collector.source_site = ts.site;
                (ts.collector)(sub_collector);
                match (ts.site) {
                    let parent_site: string => {
                        match (self.nested_only.get(parent_site)) {
                            let child_sites: string[] => {
                                root._filter_collector_sites(
                                    sub_collector,
                                    child_sites,
                                    self.known_sites,
                                    self.everything_analyzed,
                                );
                            },
                            null => {},
                        }
                    },
                    null => {},
                }
                // `loading_time_ms` is an `int`, so narrowing the bigint millisecond
                // count is declared fallible. An expansion would have to run for
                // ~146 million years to leave `int`'s range; there is no honest
                // duration to report if it somehow did.
                let elapsed = start.elapsed().to_milliseconds().to_int() catch (_) {
                    baml.errors.InvalidArgument { message } => {
                        baml.sys.panic("testing: expansion duration: " + message)
                    },
                };
                let sub_registry = TestRegistry {
                    collector: sub_collector,
                    expansions: {},
                    loading_time_ms: elapsed,
                    nested_only: self.nested_only,
                    known_sites: self.known_sites,
                    everything_analyzed: self.everything_analyzed,
                };
                self.expansions.set(ts.name, sub_registry);
                sub_registry
            },
        }
    }
}

function _testset_children(
    registry: TestRegistry,
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild[] {
    let children: TestSetChild[] = [];
    for (let t in registry.collector.tests) {
        children.push(
            root._test_child(t, registry.collector.prefix, run, under_runner),
        )
    }
    for (let ts in registry.collector.testsets) {
        children.push(root._testset_child(registry, ts, run, under_runner))
    }
    children
}

function _testset_children_selected(
    registry: TestRegistry,
    names: string[],
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild[] {
    let children: TestSetChild[] = [];
    for (let t in registry.collector.tests) {
        if (names.includes(t.name)) {
            children.push(
                root._test_child(t, registry.collector.prefix, run, under_runner),
            )
        } else {
            null
        }
    }
    for (let ts in registry.collector.testsets) {
        let prefix = `${ts.name}::`;
        // Select testsets by descendant match only. `names` holds leaf paths, and a
        // testset contributes only "name::..." descendants — never a bare "name" — so
        // an exact ts.name match can happen only when a same-named top-level `test`
        // was selected (tests and testsets dedupe in separate collections, so the
        // names can collide). Honoring that would wrongly run the whole testset.
        if (names.some((n) -> { n.starts_with(prefix) })) {
            children.push(
                root._testset_child_selected(registry, ts, names, run, under_runner),
            )
        } else {
            null
        }
    }
    children
}

/// (internal) A test as a schedulable child. `under_runner`: some enclosing
/// testset has a runner, which judges this test's failure as part of its own
/// verdict, so the failure alone does not trigger `--fail-fast`.
function _test_child(
    registration: TestRegistration,
    parent: string,
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild {
    let name = registration.name;
    let schedule = run.schedule;
    let priority = schedule.priority_of(name, registration.site);
    if (schedule.priorities.length() > 0) {
        run.leaf_parents.set(name, parent);
    }
    TestSetChild {
        name: name,
        run: () -> ChildReport {
            // A custom runner can call `run` without asking `admit`: a test
            // the cutoff has passed still does not start.
            if (!schedule.admits(priority)) {
                return TestReport {
                    outcome: "skip",
                    runs: [],
                };
            }
            let report = root._run_test(registration.body, registration.runner, run.timeout_ms);
            if (!under_runner && report.outcome != "pass") {
                schedule.signal(priority)
            } else {
                null
            }
            report
        },
        test_run: run,
        is_container: false,
        priority: priority,
        admit: () -> bool {
            run.clear(name);
            schedule.admits(priority)
        },
    }
}

function _testset_child(
    registry: TestRegistry,
    ts: TestSetRegistration,
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild {
    let schedule = run.schedule;
    let priority = schedule.testset_priority_of(ts.name, ts.site);
    let inner_under_runner = under_runner || ts.runner != null;
    TestSetChild {
        name: ts.name,
        test_run: run,
        is_container: true,
        run: () -> ChildReport {
            // A custom runner can call `run` without asking `admit`: a
            // testset the cutoff has passed does not expand or run its own
            // runner.
            if (!schedule.admits(priority)) {
                run.unreserve(ts.name);
                return TestSetReport {
                    outcome: "skip",
                    passed: 0,
                    failed: 0,
                    total: 0,
                    failed_names: [],
                    results: [],
                    result_names: [],
                };
            }
            // A collector that throws has no children to signal, so the
            // testset signals for it, as a runner signals its verdict.
            let expansion_failed = false;
            let report = root._run_testset(
                root._testset_children(
                    registry._expand_testset_registry(ts),
                    run,
                    inner_under_runner,
                ),
                ts.runner,
            ) catch_all (e) {
                baml.panics.Panic => {
                    expansion_failed = true;
                    root._expansion_error_report(ts.name)
                },
                _ => {
                    expansion_failed = true;
                    root._expansion_error_report(ts.name)
                },
            };
            // Signal before releasing the reservation, so a waiting
            // lower-priority child sees the raised cutoff.
            let signaled = root._signal_testset(
                schedule,
                priority,
                (ts.runner != null || expansion_failed) && !under_runner,
                report,
            );
            run.unreserve(ts.name);
            signaled
        },
        priority: priority,
        admit: () -> bool {
            run.clear(ts.name);
            schedule.admits(priority)
        },
    }
}

function _testset_child_selected(
    registry: TestRegistry,
    ts: TestSetRegistration,
    names: string[],
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild {
    let schedule = run.schedule;
    let priority = schedule.testset_priority_of(ts.name, ts.site);
    let inner_under_runner = under_runner || ts.runner != null;
    TestSetChild {
        name: ts.name,
        test_run: run,
        is_container: true,
        run: () -> ChildReport {
            // A custom runner can call `run` without asking `admit`: a
            // testset the cutoff has passed does not expand or run its own
            // runner.
            if (!schedule.admits(priority)) {
                run.unreserve(ts.name);
                return TestSetReport {
                    outcome: "skip",
                    passed: 0,
                    failed: 0,
                    total: 0,
                    failed_names: [],
                    results: [],
                    result_names: [],
                };
            }
            // A collector that throws has no children to signal, so the
            // testset signals for it, as a runner signals its verdict.
            let expansion_failed = false;
            let report = root._run_testset(
                root._testset_children_selected(
                    registry._expand_testset_registry(ts),
                    names,
                    run,
                    inner_under_runner,
                ),
                ts.runner,
            ) catch_all (e) {
                baml.panics.Panic => {
                    expansion_failed = true;
                    root._expansion_error_report(ts.name)
                },
                _ => {
                    expansion_failed = true;
                    root._expansion_error_report(ts.name)
                },
            };
            // Signal before releasing the reservation, so a waiting
            // lower-priority child sees the raised cutoff.
            let signaled = root._signal_testset(
                schedule,
                priority,
                (ts.runner != null || expansion_failed) && !under_runner,
                report,
            );
            run.unreserve(ts.name);
            signaled
        },
        priority: priority,
        admit: () -> bool {
            run.clear(ts.name);
            schedule.admits(priority)
        },
    }
}

/// (internal) A testset with a runner is judged by its aggregate verdict: when
/// that fails, and no enclosing runner judges it in turn (`signals`), the
/// failure triggers `--fail-fast` at the testset's priority.
function _signal_testset(
    schedule: _Schedule,
    priority: float,
    signals: bool,
    report: TestSetReport,
) -> ChildReport {
    if (signals && report.outcome != "pass") {
        schedule.signal(priority)
    } else {
        null
    }
    report
}

function _aggregate_reports(named_results: _NamedChildReport[]) -> TestSetReport {
    let passed = 0;
    let failed = 0;
    let has_error = false;
    let failed_names: string[] = [];
    let results: ChildReport[] = [];
    let result_names: string[] = [];
    for (let (let child_name, let result) in named_results) {
        let outcome = match (result) {
            let report: TestReport => report.outcome,
            let report: TestSetReport => report.outcome,
        };
        // Cut off before it started: in no report, like a refused child.
        if (outcome == "skip") {
            continue;
        }
        results.push(result);
        result_names.push(child_name);
        if (outcome == "pass") {
            passed += 1;
        } else {
            failed += 1;
            let child_failed_names = match (result) {
                let report: TestReport => [child_name],
                let report: TestSetReport => {
                    if (report.failed_names.length() > 0) {
                        report.failed_names
                    } else {
                        [child_name]
                    }
                },
            };
            for (let name in child_failed_names) {
                failed_names.push(name)
            }
            if (outcome == "error") {
                has_error = true;
            } else {
                null
            }
        }
    }
    let outcome: Outcome = if (has_error) {
        "error"
    } else if (failed == 0) {
        "pass"
    } else {
        "fail"
    };
    TestSetReport {
        outcome: outcome,
        passed: passed,
        failed: failed,
        total: results.length(),
        failed_names: failed_names,
        results: results,
        result_names: result_names,
    }
}

/// (internal) One run's state, created by the run's entry point and passed
/// down to every child it builds: the gate on concurrently RUNNING leaf test
/// bodies, the per-test deadline, and the change-aware schedule. A test body
/// that starts a run of its own gets a state, and so a budget, of its own.
///
/// A leaf acquires a slot BEFORE its body is spawned, so a gated test costs
/// nothing (no VM thread, no watchdog timer) until a slot frees. A freed slot
/// goes to the highest-priority waiting leaf, earliest first among equals, so
/// `baml test --since` starts the most likely affected tests first across
/// every testset, not only among siblings.
class _TestRun {
    // Free slots.
    free: int,
    // Per-test deadline in milliseconds. Zero or negative means no deadline.
    timeout_ms: int,
    waiters: _Waiter[],
    // Testsets spawned but not yet dispatching, by name, at their priority.
    // A free slot does not go to a lower-priority leaf while one is pending:
    // otherwise a top-level leaf takes it before a higher-priority testset
    // has expanded far enough to ask. Cleared when anything beneath the
    // testset is dispatched, and when it finishes.
    reserved: map<string, float>,
    schedule: _Schedule,
    leaf_parents: map<string, string>,

    /// Wait for a slot for the leaf `name` at `priority`.
    function acquire(self, name: string, priority: float) -> null throws never {
        let me = _Waiter {
            priority: priority,
            granted: false,
        };
        baml.sync.atomic(self, () -> null {
            self._clear_ancestors(name);
            self.waiters.push(me);
            self._grant()
        });
        // Park briefly rather than spin. Only a waiting dispatcher polls, and
        // there is at most one per currently-expanding testset, so the wakeup
        // load is bounded by testset nesting, not by test count.
        while (!me.granted) {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
        }
        null
    }

    function release(self) -> null throws never {
        baml.sync.atomic(self, () -> null {
            self.free = self.free + 1;
            self._grant()
        })
    }

    /// Hold free slots for the testset `name`, just spawned at `priority`.
    function reserve(self, name: string, priority: float) -> null throws never {
        baml.sync.atomic(self, () -> null {
            self._clear_ancestors(name);
            self.reserved.set(name, priority);
            self._grant()
        })
    }

    /// Something beneath `name`'s ancestors is dispatching (`name` itself):
    /// drop their reservations, which it satisfies.
    function clear(self, name: string) -> null throws never {
        if (self.reserved.length() == 0) {
            return null;
        }
        baml.sync.atomic(self, () -> null {
            self._clear_ancestors(name);
            self._grant()
        })
    }

    /// The testset `name` finished, or never started: drop its own
    /// reservation.
    function unreserve(self, name: string) -> null throws never {
        if (self.reserved.length() == 0) {
            return null;
        }
        baml.sync.atomic(self, () -> null {
            self.reserved.delete(name);
            self._grant()
        })
    }

    // Callers hold `atomic(self)`.
    function _clear_ancestors(self, name: string) -> null throws never {
        for (let key in self.reserved.keys()) {
            if (name.starts_with(key + "::")) {
                self.reserved.delete(key);
            } else {
                null
            }
        }
        null
    }

    // Hand free slots to the highest-priority waiters, earliest first among
    // equals, while none is outranked by a pending reservation. Callers hold
    // `atomic(self)`.
    function _grant(self) -> null throws never {
        let floor = -1.0;
        for (let p in self.reserved.values()) {
            if (p > floor) {
                floor = p;
            } else {
                null
            }
        }
        while (self.free > 0 && self.waiters.length() > 0) {
            let best = 0;
            let i = 0;
            for (let waiter in self.waiters) {
                if (waiter.priority > self.waiters[best].priority) {
                    best = i;
                } else {
                    null
                }
                i = i + 1;
            }
            if (self.waiters[best].priority < floor) {
                return null;
            }
            self.free = self.free - 1;
            if let waiter: _Waiter = self.waiters.remove_at(best) {
                waiter.granted = true;
            } else {
                null
            }
        }
        null
    }
}

/// (internal) A leaf waiting for a slot.
class _Waiter {
    priority: float,
    granted: bool,
}

/// (internal) The run's change-aware schedule: each leaf's priority from
/// `baml test --since`, and the `--fail-fast` cutoff. Priorities lie in
/// [0, 1], so a cutoff of -1 admits everything and 2 admits nothing.
class _Schedule {
    priorities: map<string, float>,
    // "off" | "tiered" | "immediate"
    fail_fast: string,
    // `tiered`: after a failure at priority p, children at or above
    // `ratio * p` still start.
    ratio: float,
    cutoff: float,

    /// A leaf's priority by its full name. 0 for a name the change analysis
    /// never saw (one only known at run time), so it starts last and is cut
    /// first.
    function priority_of(self, name: string, site: string?) -> float {
        if (self.priorities.length() == 0) {
            return 0.0;
        }
        if let key: string = site {
            if let p: float = self.priorities.get("@site:" + key) {
                return p;
            }
        }
        if let p: float = self.priorities.get(name) {
            return p;
        }
        // A repeated name registers as `name#<n>`.
        if let at: int = name.last_index_of("#") {
            if let p: float = self.priorities.get(name.slice(0, at)) {
                return p;
            }
        }
        // A name computed at run time: the change analysis files it under a
        // pattern with a `*` segment (`root::*::inner`).
        let best = 0.0;
        for (let key in self.priorities.keys()) {
            if (key.includes("*") && root._pattern_matches(key, name, false)) {
                let p = self.priorities.get(key) ?? 0.0;
                if (p > best) {
                    best = p;
                } else {
                    null
                }
            } else {
                null
            }
        }
        best
    }

    /// A testset's priority: its strongest leaf's, counting leaves filed
    /// under a computed (`*`) segment. Never the exact entry for `name`,
    /// which is a test's when a test shares the testset's name.
    function testset_priority_of(self, name: string, site: string?) -> float {
        if let key: string = site {
            if let p: float = self.priorities.get("@set:" + key) {
                return p;
            }
        }
        let prefix = name + "::";
        let best = 0.0;
        for (let key in self.priorities.keys()) {
            let beneath = key.starts_with(prefix)
                || (key.includes("*") && root._pattern_matches(key, name, true));
            if (beneath) {
                let p = self.priorities.get(key) ?? 0.0;
                if (p > best) {
                    best = p;
                } else {
                    null
                }
            } else {
                null
            }
        }
        best
    }

    /// Whether a child at `priority` may still start.
    function admits(self, priority: float) -> bool {
        priority >= self.cutoff
    }

    /// A failure at `priority`: raise the cutoff. With no priorities, `tiered`
    /// has nothing to rank by and stops like `immediate`.
    function signal(self, priority: float) -> null throws never {
        if (self.fail_fast == "off") {
            return null;
        }
        let next = if (self.fail_fast == "immediate" || self.priorities.length() == 0) {
            2.0
        } else {
            self.ratio * priority
        };
        baml.sync.atomic(self, () -> null {
            if (next > self.cutoff) {
                self.cutoff = next;
            } else {
                null
            }
            null
        })
    }
}

/// (internal) Whether the change analysis's id `pattern` names the runtime id
/// `name`: segment by segment (`::`), where `*` stands for any one computed
/// name and `x` also matches a repeat `x#<n>`. With `beneath`, `pattern` need
/// only extend `name` (a leaf beneath the testset `name`).
function _pattern_matches(pattern: string, name: string, beneath: bool) -> bool {
    let want = pattern.split("::");
    let have = name.split("::");
    let fits = if (beneath) {
        want.length() > have.length()
    } else {
        want.length() == have.length()
    };
    if (!fits) {
        return false;
    }
    for (let i = 0; i < have.length(); i += 1) {
        let w = want[i];
        let h = have[i];
        if (w != "*" && w != h && !h.starts_with(w + "#")) {
            return false;
        }
    }
    true
}

/// (internal) A schedule from the CLI's parallel priority arrays.
function _schedule(names: string[], values: float[], fail_fast: string, ratio: float) -> _Schedule {
    let priorities: map<string, float> = {};
    let i = 0;
    for (let name in names) {
        if let value: float = values.at(i) {
            priorities.set(name, value);
        } else {
            null
        }
        i = i + 1;
    }
    _Schedule {
        priorities: priorities,
        fail_fast: fail_fast,
        ratio: ratio,
        cutoff: -1.0,
    }
}

/// (internal) The per-test deadline when the caller does not choose one: 5 minutes.
function _default_test_timeout_ms() -> int {
    300000
}

/// (internal) A run admitting `max_concurrency` leaves at once, each with a
/// `timeout_ms` deadline. A zero or negative `max_concurrency` means "no
/// explicit budget": fall back to a bound that keeps a pathological fan-out
/// from creating thousands of live VM threads while staying above any real
/// machine's core count (the CLI always passes an explicit budget).
function _test_run(max_concurrency: int, timeout_ms: int) -> _TestRun {
    let capacity = if (max_concurrency > 0) {
        max_concurrency
    } else {
        64
    };
    _TestRun {
        free: capacity,
        timeout_ms: timeout_ms,
        waiters: [],
        reserved: {},
        leaf_parents: {},
        schedule: root._schedule([], [], "off", 0.0),
    }
}

function _run_children_parallel(children: TestSetChild[]) -> TestSetReport throws never {
    let futures: baml.future.Future<_NamedChildReport, never>[] = [];
    // Highest priority first; stable, so without `--since` (every priority 0)
    // children start in registration order.
    let ordered = children
        .slice(0, children.length())
        .sort_by_key((child: TestSetChild) -> float { 0.0 - child.priority });
    for (let child in ordered) {
        let run = child.test_run;
        // A child `--fail-fast` has cut off is left out of the report. Each
        // check runs only once the child holds its place in the shared order
        // (a reservation, or a slot): `admit` releases the parent testset's
        // reservation, and doing that first would let a lower-priority leaf
        // already waiting elsewhere take the slot this child is owed.
        if (child.is_container) {
            // Without priorities there is no order to hold a place in.
            if (run.schedule.priorities.length() > 0) {
                run.reserve(child.name, child.priority)
            } else {
                null
            }
            if (!(child.admit)()) {
                run.unreserve(child.name);
                continue;
            }
            // Containers only spawn and await; admitting them freely cannot
            // oversubscribe the machine, and gating them could deadlock the
            // slots their own leaves need.
            futures.push(spawn { (child.name, (child.run)()) })
        } else {
            // Already cut off: skip without waiting for a slot.
            if (!run.schedule.admits(child.priority)) {
                continue;
            }
            // Acquire on the dispatcher, before the spawn exists: the whole
            // point is that an inadmissible leaf has no thread yet.
            run.acquire(child.name, child.priority);
            // The cutoff may have risen while this leaf waited for a slot.
            if (!(child.admit)()) {
                run.release();
                continue;
            }
            futures.push(spawn {
                let named = (child.name, (child.run)());
                // `run` is total: a leaf is `run_test`, whose runner arm
                // catches middleware panics precisely so this release is
                // reached on every outcome.
                run.release();
                named
            })
        }
    }
    // No catch: the children's bodies cannot throw, so the futures are
    // `Future<_NamedChildReport, never>` and awaiting them is infallible.
    let named_results = await baml.future.all(futures);
    root._aggregate_reports(named_results)
}

/// (internal) Run a test body once, turning every way it can end into a report.
function _run_body(body: TestBody) -> RunReport throws never {
    {
        body();
        RunReport {
            outcome: "pass",
            duration_ms: 0,
            message: null,
        }
    } catch_all (e, ctx) {
        let p: baml.panics.UserPanic => {
            RunReport {
                outcome: "fail",
                duration_ms: 0,
                message: p.message,
            }
        },
        let p: baml.panics.AssertionFailed => {
            RunReport {
                outcome: "fail",
                duration_ms: 0,
                message: p.message,
            }
        },
        baml.panics.Panic => {
            RunReport {
                outcome: "fail",
                duration_ms: 0,
                message: ctx.to_string(),
            }
        },
        _ => {
            RunReport {
                outcome: "fail",
                duration_ms: 0,
                message: ctx.to_string(),
            }
        },
    }
}

/// (internal) Run a single test with error handling and optional runner middleware.
/// With a positive `timeout_ms` the body runs in a task of its own, raced
/// against that deadline (the CLI defaults it to 5 minutes and
/// `--test-timeout` overrides): a hung test (a stalled network read, a
/// deadlocked await) becomes a FAIL with a "timed out" message instead of
/// hanging the whole run. A non-positive value means no deadline: the body is
/// called directly, in this task, with no spawn, timer, race or cancellation.
function _run_test(body: TestBody, runner: TestRunner?, timeout_ms: int) -> TestReport {
    let base_run: TestReportThunk = () -> TestReport {
        let start = baml.time.Instant.now();
        let result = if (timeout_ms > 0) {
            let work: baml.future.Future<RunReport, never> = spawn { root._run_body(body) };
            let timer: baml.future.Future<RunReport, never> = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(timeout_ms));
                // Read before the race cancels the body: where it is stuck,
                // and every task it is waiting on. Guard with `catch_all_panics`
                // so native/non-host runtimes that panic with `HostUnavailable`
                // still surface the timeout message.
                let report = baml.future._task_report(work._id()) catch_all_panics (_) {
                    _ => "",
                };
                let stuck = if (report == "") { "" } else { "\n" + report };
                RunReport {
                    outcome: "fail",
                    duration_ms: 0,
                    message: "test timed out after "
                        + timeout_ms.to_string()
                        + "ms (override with --test-timeout)"
                        + stuck,
                }
            };
            // `race` cancels the loser when one side settles, so a timed-out
            // body is actively cancelled and a finished test's timer does not
            // linger.
            (await baml.future.race([work, timer])) catch_all (e) {
                _ => {
                    RunReport {
                        outcome: "fail",
                        duration_ms: 0,
                        message: "test task failed unexpectedly",
                    }
                },
            }
        } else {
            root._run_body(body)
        };
        // `duration_ms` is an `int`; see the note in expand_testset_registry for
        // why narrowing the bigint millisecond count cannot fail here.
        let duration = start.elapsed().to_milliseconds().to_int() catch (_) {
            baml.errors.InvalidArgument { message } => {
                baml.sys.panic("testing: test duration: " + message)
            },
        };
        TestReport {
            outcome: result.outcome,
            runs: [
                RunReport {
                    outcome: result.outcome,
                    duration_ms: duration,
                    message: result.message,
                },
            ],
        }
    };
    match (runner) {
        null => base_run(),
        let r: TestRunner => {
            // Runner middleware is user code with no totality contract of its
            // own. Catching here is what makes `run_test` total: a panicking
            // runner becomes a failed report, never a throw that escapes the
            // leaf's task.
            {
                let wrapped: TestReportThunk = r(base_run);
                wrapped()
            } catch_all (e, ctx) {
                _ => {
                    TestReport {
                        outcome: "fail",
                        runs: [
                            RunReport {
                                outcome: "fail",
                                duration_ms: 0,
                                message: "test runner middleware failed: " + ctx.to_string(),
                            },
                        ],
                    }
                },
            }
        },
    }
}

/// (internal) Run all children of a testset with optional runner middleware.
///
/// A custom `TestSetRunner` receives the children as a plain closure and runs
/// them however it likes. The built-in runners are sequential (inherently
/// capped) or share the run's slots (`PassRate`).
function _run_testset(children: TestSetChild[], runner: TestSetRunner?) -> TestSetReport {
    match (runner) {
        null => root._run_children_parallel(children),
        let r: TestSetRunner => r(children),
    }
}

// ---------------------------------------------------------------------------
// CLI runner: BAML-side glob filtering, name collection, and tolerated-aware
// flattening (run_filtered / list_filtered). The Rust driver passes raw
// include/exclude patterns and prints the returned FlatTestReport directly.
// ---------------------------------------------------------------------------

/// (internal) The report for a testset that errored (e.g. its generator threw or panicked
/// during expansion): one error with no per-leaf detail.
function _expansion_error_report(name: string) -> TestSetReport {
    TestSetReport {
        outcome: "error",
        passed: 0,
        failed: 1,
        total: 1,
        // Canonically nested under the testset so filters can still select/exclude
        // it. The catch in testset_child(_selected) routes
        // runner/execution panics here too — not just expansion failures — so the
        // label stays generic ("testset error") rather than claiming an expansion
        // failure specifically. (collect_subtree_names_layered, which is purely an expansion
        // step, keeps the more precise "failed to expand".)
        failed_names: [name + "::(testset error)"],
        results: [],
        result_names: [],
    }
}

/// (internal) Match a CLI selector against a canonical test id. Plain selectors are
/// case-sensitive substrings. A selector containing '*' is an anchored glob
/// where '*' matches any run of characters (including '::').
function _glob_match(subject: string, pattern: string) -> bool {
    let parts = pattern.split("*");
    let n = parts.length();
    if (n == 1) {
        return subject.index_of(pattern) != null;
    }
    let first = parts[0];
    let last = parts[n - 1];
    if (!subject.starts_with(first)) {
        return false;
    }
    if (!subject.ends_with(last)) {
        return false;
    }
    let start = first.length();
    let end_limit = subject.length() - last.length();
    if (start > end_limit) {
        return false;
    }
    let pos = start;
    for (let i = 1; i < n - 1; i += 1) {
        let part = parts[i];
        if (part != "") {
            if let idx: int = subject.slice(pos, end_limit).index_of(part) {
                pos = pos + idx + part.length();
            } else {
                return false;
            }
        }
    }
    true
}

function _any_pattern_matches(pats: string[], canonical_id: string) -> bool {
    for (let p in pats) {
        if (root._glob_match(canonical_id, p)) {
            return true;
        }
    }
    false
}

/// (internal) Replicates TestFilter::includes: exclude wins; with includes present only
/// included leaves are selected; with no includes everything not excluded is.
function _leaf_selected(name: string, include: string[], exclude: string[]) -> bool {
    if (root._any_pattern_matches(exclude, name)) {
        return false;
    }
    if (include.length() == 0) {
        return true;
    }
    root._any_pattern_matches(include, name)
}

/// (internal) Apply a profile and an explicit CLI layer independently. This is deliberately
/// not equivalent to concatenating their include arrays: profile AND CLI is the
/// contract, while includes within either layer remain OR.
function _leaf_selected_layered(
    name: string,
    profile_include: string[],
    profile_exclude: string[],
    cli_include: string[],
    cli_exclude: string[],
) -> bool {
    root._leaf_selected(name, profile_include, profile_exclude)
        && root._leaf_selected(name, cli_include, cli_exclude)
}

/// (internal) A trailing-star exclusion that matches the canonical descendant prefix proves
/// that every leaf below a lazy testset is excluded. This intentionally handles
/// only the provable/common case and otherwise expands conservatively.
function _subtree_excluded(prefix: string, excludes: string[]) -> bool {
    let descendant_prefix = prefix + "::";
    for (let pattern in excludes) {
        // A plain substring already present in the descendant prefix will be
        // present in every leaf below it.
        if (pattern.index_of("*") == null && descendant_prefix.index_of(pattern) != null) {
            return true;
        }
        // Matching the descendant prefix with a trailing-star glob proves every
        // possible suffix is excluded. This includes `*` and `root*`.
        if (pattern.ends_with("*") && root._glob_match(descendant_prefix, pattern)) {
            return true;
        }
    }
    false
}

/// (internal) Whether an include selector could match at least one leaf below `prefix`.
/// A plain substring can always occur in a future leaf name, so it expands
/// conservatively. For an explicit glob, the literal portion before the first
/// `*` must be compatible with the canonical descendant prefix.
function _pattern_may_match_descendant(pattern: string, prefix: string) -> bool {
    let descendant_prefix = prefix + "::";
    match (pattern.index_of("*")) {
        null => true,
        let star: int => {
            let literal = pattern.slice(0, star);
            descendant_prefix.starts_with(literal) || literal.starts_with(descendant_prefix)
        },
    }
}

function _subtree_may_be_selected(prefix: string, include: string[], exclude: string[]) -> bool {
    if (root._subtree_excluded(prefix, exclude)) {
        return false;
    }
    if (include.length() == 0) {
        return true;
    }
    for (let pattern in include) {
        if (root._pattern_may_match_descendant(pattern, prefix)) {
            return true;
        }
    }
    false
}

/// (internal) Glob-filter the registry while traversing it. Profile-excluded lazy subtrees
/// are pruned before their executable testset collectors are invoked.
function _select_names_layered(
    registry: TestRegistry,
    profile_include: string[],
    profile_exclude: string[],
    cli_include: string[],
    cli_exclude: string[],
) -> string[] {
    let out: string[] = [];
    for (let t in registry.collector.tests) {
        if (
            root._leaf_selected_layered(
                t.name,
                profile_include,
                profile_exclude,
                cli_include,
                cli_exclude,
            )
        ) {
            out.push(t.name)
        }
    }
    for (let ts in registry.collector.testsets) {
        // Each filter layer narrows independently. If either layer proves the
        // subtree cannot contribute a selected leaf, do not execute its collector.
        if (
            root._subtree_may_be_selected(ts.name, profile_include, profile_exclude)
                && root._subtree_may_be_selected(ts.name, cli_include, cli_exclude)
        ) {
            let names = root._collect_subtree_names_layered(
                registry,
                ts,
                profile_include,
                profile_exclude,
                cli_include,
                cli_exclude,
            );
            for (let name in names) {
                out.push(name)
            }
        }
    }
    out
}

// Discovery expanded the selected testsets, including those cut off before
// execution. Read the cached registrations without invoking collectors again.
function _collect_priorities(
    registry: TestRegistry,
    schedule: _Schedule,
    priorities: map<string, float>,
) -> null {
    if (schedule.priorities.length() == 0) {
        return null;
    }
    for (let registration in registry.collector.tests) {
        priorities.set(
            registration.name,
            schedule.priority_of(registration.name, registration.site),
        );
    }
    for (let child in registry.expansions.values()) {
        root._collect_priorities(child, schedule, priorities);
    }
    null
}

function _collect_subtree_names_layered(
    registry: TestRegistry,
    ts: TestSetRegistration,
    profile_include: string[],
    profile_exclude: string[],
    cli_include: string[],
    cli_exclude: string[],
) -> string[] {
    root._select_names_layered(
        registry._expand_testset_registry(ts),
        profile_include,
        profile_exclude,
        cli_include,
        cli_exclude,
    ) catch_all (e) {
        let err: InvalidTestName => throw err,
        baml.panics.Panic => {
            let sentinel = ts.name + "::(failed to expand)";
            if (
                root._leaf_selected_layered(
                    sentinel,
                    profile_include,
                    profile_exclude,
                    cli_include,
                    cli_exclude,
                )
            ) {
                [sentinel]
            } else {
                []
            }
        },
        _ => {
            let sentinel = ts.name + "::(failed to expand)";
            if (
                root._leaf_selected_layered(
                    sentinel,
                    profile_include,
                    profile_exclude,
                    cli_include,
                    cli_exclude,
                )
            ) {
                [sentinel]
            } else {
                []
            }
        },
    }
}

/// (internal) Leaf tallies split into hard failures vs. runner-tolerated failures.
class _LeafCounts {
    passed: int,
    failed: int,
    tolerated: int,
    total: int,
}

class _LeafIdentities {
    passed: string[],
    failed: string[],
    tolerated: string[],
    // Durations in milliseconds, parallel to the arrays above; `-1` for a
    // leaf with no measured run. Left EMPTY by the fallback classifiers,
    // which have names but no reports.
    passed_ms: int[],
    failed_ms: int[],
    tolerated_ms: int[],
}

/// (internal) Classify each leaf in a child-report list as passed / hard-failed /
/// tolerated. A failing leaf is tolerated iff some enclosing testset's runner
/// passed (tolerated_by_parent flows down). Replaces the Rust extract_leaf_summary.
function _count_leaves(results: ChildReport[], tolerated_by_parent: bool) -> _LeafCounts {
    let passed = 0;
    let failed = 0;
    let tolerated = 0;
    let total = 0;
    for (let r in results) {
        let delta = match (r) {
            let tr: TestReport => {
                if (tr.outcome == "skip") {
                    _LeafCounts {
                        passed: 0,
                        failed: 0,
                        tolerated: 0,
                        total: 0,
                    }
                } else if (tr.outcome == "pass") {
                    _LeafCounts {
                        passed: 1,
                        failed: 0,
                        tolerated: 0,
                        total: 1,
                    }
                } else if (tolerated_by_parent) {
                    _LeafCounts {
                        passed: 0,
                        failed: 0,
                        tolerated: 1,
                        total: 1,
                    }
                } else {
                    _LeafCounts {
                        passed: 0,
                        failed: 1,
                        tolerated: 0,
                        total: 1,
                    }
                }
            },
            let tsr: TestSetReport => {
                let ft = tolerated_by_parent || (tsr.outcome == "pass");
                if (tsr.results.length() > 0) {
                    root._count_leaves(tsr.results, ft)
                } else if (ft) {
                    _LeafCounts {
                        passed: tsr.passed,
                        failed: 0,
                        tolerated: tsr.failed,
                        total: tsr.total,
                    }
                } else {
                    _LeafCounts {
                        passed: tsr.passed,
                        failed: tsr.failed,
                        tolerated: 0,
                        total: tsr.total,
                    }
                }
            },
        };
        passed += delta.passed;
        failed += delta.failed;
        tolerated += delta.tolerated;
        total += delta.total;
    }
    _LeafCounts {
        passed: passed,
        failed: failed,
        tolerated: tolerated,
        total: total,
    }
}

/// (internal) Flatten a whole-tree or selected-run TestSetReport into the CLI flat report.
/// Aggregate outcome is preserved (honoring testset runners); counts split hard
/// vs tolerated failures; failed_names are the report's (hard) failed names; and
/// failure messages are gathered from every failing run.
function _flatten_with_tolerated(
    report: TestSetReport,
    selected_names: string[],
) -> FlatTestReport {
    let top_tolerated = report.outcome == "pass";
    let counts = if (report.results.length() > 0) {
        root._count_leaves(report.results, top_tolerated)
    } else if (top_tolerated) {
        _LeafCounts {
            passed: report.passed,
            failed: 0,
            tolerated: report.failed,
            total: report.total,
        }
    } else {
        _LeafCounts {
            passed: report.passed,
            failed: report.failed,
            tolerated: 0,
            total: report.total,
        }
    };
    let messages: string[] = [];
    root._collect_leaf_messages(report.results, messages);
    let all_failed_names: string[] = [];
    root._collect_all_failed_names(report, all_failed_names);
    let executed = _LeafIdentities {
        passed: [],
        failed: [],
        tolerated: [],
        passed_ms: [],
        failed_ms: [],
        tolerated_ms: [],
    };
    root._collect_leaf_identities(report, top_tolerated, selected_names, executed);
    // Built-in reports carry names parallel to their executed child results.
    // Custom runners written before result_names existed may not; fall back to
    // selection/failure correlation only when the executed partition cannot
    // account for the leaf counts.
    let identities = if (
        executed.passed.length() == counts.passed
            && executed.failed.length() == counts.failed
            && executed.tolerated.length() == counts.tolerated
    ) {
        executed
    } else if (selected_names.length() == counts.total) {
        root._classify_selected_names(selected_names, report.failed_names, all_failed_names)
    } else {
        // An older custom runner may execute only part of the selection without
        // returning result_names. In that case the aggregate counts remain valid,
        // but assigning the unexecuted names would fabricate PASS identities.
        _LeafIdentities {
            passed: [],
            failed: [],
            tolerated: [],
            passed_ms: [],
            failed_ms: [],
            tolerated_ms: [],
        }
    };
    // A testset runner can fail the aggregate without marking any child
    // failed. That verdict counts as one failure, so a failed run never
    // reports "0 failed".
    let verdict_failures = if (report.outcome != "pass" && counts.failed == 0) {
        1
    } else {
        0
    };
    let flat = FlatTestReport {
        outcome: report.outcome,
        passed: counts.passed,
        failed: counts.failed,
        tolerated: counts.tolerated,
        total: counts.total,
        passed_names: identities.passed,
        failed_names: identities.failed,
        tolerated_names: identities.tolerated,
        passed_ms: identities.passed_ms,
        failed_ms: identities.failed_ms,
        tolerated_ms: identities.tolerated_ms,
        messages: messages,
        skipped_names: [],
        skipped_names_known: true,
        priorities: {},
    };
    // Before the verdict failure, which has no leaf name of its own.
    let skipped_names = root._skipped_names(flat, selected_names);
    flat.skipped_names_known = skipped_names != null;
    flat.skipped_names = skipped_names ?? [];
    flat.failed = flat.failed + verdict_failures;
    flat.total = flat.total + verdict_failures;
    flat
}

/// (internal) The selected leaves that appear nowhere in `flat`: never run.
/// Null when `flat`'s identities do not account for every counted leaf (an
/// older custom runner), since then a missing name proves nothing.
function _skipped_names(flat: FlatTestReport, selected_names: string[]) -> string[]? {
    let reported =
        flat.passed_names.length() + flat.failed_names.length() + flat.tolerated_names.length();
    if (reported != flat.passed + flat.failed + flat.tolerated) {
        return null;
    }
    let ran: map<string, bool> = {};
    for (let names in [flat.passed_names, flat.failed_names, flat.tolerated_names]) {
        for (let name in names) {
            ran.set(name, true);
        }
    }
    selected_names.filter((name: string) -> bool { !ran.has(name) })
}

function _classify_selected_names(
    selected_names: string[],
    hard_failed_names: string[],
    all_failed_names: string[],
) -> _LeafIdentities {
    let out = _LeafIdentities {
        passed: [],
        failed: [],
        tolerated: [],
        passed_ms: [],
        failed_ms: [],
        tolerated_ms: [],
    };
    for (let name in selected_names) {
        if (root._failure_matches_selected(name, all_failed_names)) {
            if (root._failure_matches_selected(name, hard_failed_names)) {
                out.failed.push(name)
            } else {
                out.tolerated.push(name)
            }
        } else {
            out.passed.push(name)
        }
    }
    out
}

function _name_in(name: string, names: string[]) -> bool {
    for (let candidate in names) {
        if (candidate == name) {
            return true;
        }
    }
    false
}

function _failure_matches_selected(selected: string, failed_names: string[]) -> bool {
    if (root._name_in(selected, failed_names)) {
        return true;
    }
    let sentinel_suffix = "::(failed to expand)";
    if (selected.ends_with(sentinel_suffix)) {
        let prefix = selected.slice(0, selected.length() - sentinel_suffix.length()) + "::";
        for (let failed in failed_names) {
            if (failed.starts_with(prefix)) {
                return true;
            }
        }
    }
    false
}

function _collect_leaf_identities(
    report: TestSetReport,
    tolerated_by_parent: bool,
    selected_names: string[],
    out: _LeafIdentities,
) -> void {
    match (report.result_names) {
        null => null,
        let names: string[] => {
            let limit = if (names.length() < report.results.length()) {
                names.length()
            } else {
                report.results.length()
            };
            for (let i = 0; i < limit; i += 1) {
                let name = names[i];
                match (report.results[i]) {
                    let leaf: TestReport => {
                        let leaf_ms = if (leaf.runs.length() > 0) {
                            leaf.runs[0].duration_ms
                        } else {
                            -1
                        };
                        if (leaf.outcome == "skip") {
                            null
                        } else if (leaf.outcome == "pass") {
                            out.passed.push(name);
                            out.passed_ms.push(leaf_ms)
                        } else if (tolerated_by_parent) {
                            out.tolerated.push(name);
                            out.tolerated_ms.push(leaf_ms)
                        } else {
                            out.failed.push(name);
                            out.failed_ms.push(leaf_ms)
                        }
                    },
                    let nested: TestSetReport => {
                        let nested_tolerated = tolerated_by_parent || (nested.outcome == "pass");
                        if (nested.results.length() > 0) {
                            root._collect_leaf_identities(
                                nested,
                                nested_tolerated,
                                selected_names,
                                out,
                            )
                        } else if (nested.failed > 0) {
                            let sentinel = name + "::(failed to expand)";
                            let identity = if (root._name_in(sentinel, selected_names)) {
                                sentinel
                            } else if (nested.failed_names.length() > 0) {
                                nested.failed_names[0]
                            } else {
                                name + "::(testset error)"
                            };
                            if (nested_tolerated) {
                                out.tolerated.push(identity);
                                out.tolerated_ms.push(-1)
                            } else {
                                out.failed.push(identity);
                                out.failed_ms.push(-1)
                            }
                        } else {
                            null
                        }
                    },
                }
            }
        },
    }
}

/// (internal) Collect failures from every nested report, including failures hidden from a
/// parent aggregate because a testset runner tolerated them.
function _collect_all_failed_names(report: TestSetReport, out: string[]) -> void {
    for (let name in report.failed_names) {
        if (!root._name_in(name, out)) {
            out.push(name)
        }
    }
    for (let child in report.results) {
        match (child) {
            TestReport => null,
            let nested: TestSetReport => root._collect_all_failed_names(nested, out),
        }
    }
}

/// (internal) Gather failure messages from every failing run of every leaf, recursing into
/// nested testsets.
function _collect_leaf_messages(results: ChildReport[], out: string[]) -> void {
    for (let r in results) {
        match (r) {
            let tr: TestReport => {
                for (let run in tr.runs) {
                    if (run.outcome != "pass") {
                        if let m: string = run.message {
                            out.push(m);
                        }
                    }
                }
            },
            let tsr: TestSetReport => {
                root._collect_leaf_messages(tsr.results, out);
            },
        }
    }
}

function _filter_collector_sites(
    collector: TestCollector,
    sites: string[],
    analyzed: map<string, bool>,
    everything_analyzed: bool,
) -> null {
    let wanted: map<string, bool> = {};
    for (let s in sites) {
        let _ = wanted.set(s, true);
    }
    let tests: TestRegistration[] = [];
    for (let t in collector.tests) {
        if (root._site_retained(t.site, wanted, analyzed, everything_analyzed)) {
            tests.push(t);
        }
    }
    let testsets: TestSetRegistration[] = [];
    for (let ts in collector.testsets) {
        if (root._site_retained(ts.site, wanted, analyzed, everything_analyzed)) {
            testsets.push(ts);
        }
    }
    collector.tests = tests;
    collector.testsets = testsets;
    null
}

/// (internal) Whether `retain_sites` keeps a registration declared at `site`:
/// it was selected, or the selection did not analyze it.
function _site_retained(
    site: string?,
    wanted: map<string, bool>,
    analyzed: map<string, bool>,
    everything_analyzed: bool,
) -> bool {
    match (site) {
        let s: string => wanted.has(s) || (!everything_analyzed && !analyzed.has(s)),
        null => !everything_analyzed,
    }
}
