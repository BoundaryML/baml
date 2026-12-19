class TestRegistration {
    name: string,
    body: TestBody,
    runner: TestRunner?,
    site: string?,
}

class TestSetRegistration {
    name: string,
    collector: TestSetBody,
    runner: TestSetRunner?,
    site: string?,
}

class InvalidTestName {
    message: string,
}

class TestCollector {
    prefix: string,
    source_site: string?,
    tests: TestRegistration[],
    testsets: TestSetRegistration[],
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

function _numbered_test_name(full_name: string, count: int) -> string {
    if (count > 0) {
        full_name + "#" + string.from(count + 1)
    } else {
        full_name
    }
}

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

class SerializedTest {
    type: string,
    name: string,
}

class SerializedTestSet {
    name: string,
    items: SerializedTestDef[],
    loadingTimeMs: int,
}

type SerializedTestDef = SerializedTest | SerializedTestSet;

class TestRegistry {
    collector: TestCollector,
    expansions: map<string, TestRegistry>,
    loading_time_ms: int,

    function new(collector: TestCollector) -> TestRegistry {
        TestRegistry {
            collector: collector,
            expansions: {},
            loading_time_ms: 0,
        }
    }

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

    function run_test(self, name: string) -> TestReport {
        for (let t in self.collector.tests) {
            if (t.name == name) {
                return root._run_test(t.body, t.runner, root._default_test_timeout_ms());
            }
        }
        for (let (let k, let sub) in self.expansions.entries()) {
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

    function retain_sites(self, sites: string[], known: string[]?) -> null {
        let wanted: map<string, bool> = {};
        for (let s in sites) {
            let _ = wanted.set(s, true);
        }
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
        let tests: TestRegistration[] = [];
        for (let t in self.collector.tests) {
            if (root._site_retained(t.site, wanted, analyzed, everything_analyzed)) {
                tests.push(t);
            }
        }
        let testsets: TestSetRegistration[] = [];
        for (let ts in self.collector.testsets) {
            if (root._site_retained(ts.site, wanted, analyzed, everything_analyzed)) {
                testsets.push(ts);
            }
        }
        self.collector.tests = tests;
        self.collector.testsets = testsets;
        null
    }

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

    function expand_set(self, name: string) -> SerializedTestDef[] {
        for (let ts in self.collector.testsets) {
            if (ts.name == name) {
                self._expand_testset_registry(ts);
                return self.serialize();
            }
        }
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
                let elapsed = start.elapsed().to_milliseconds().to_int() catch (_) {
                    baml.errors.InvalidArgument { message } => {
                        baml.sys.panic("testing: expansion duration: " + message)
                    },
                };
                let sub_registry = TestRegistry {
                    collector: sub_collector,
                    expansions: {},
                    loading_time_ms: elapsed,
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

class _TestRun {
    free: int,
    timeout_ms: int,
    waiters: _Waiter[],
    reserved: map<string, float>,
    schedule: _Schedule,
    leaf_parents: map<string, string>,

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

    function reserve(self, name: string, priority: float) -> null throws never {
        baml.sync.atomic(self, () -> null {
            self._clear_ancestors(name);
            self.reserved.set(name, priority);
            self._grant()
        })
    }

    function clear(self, name: string) -> null throws never {
        if (self.reserved.length() == 0) {
            return null;
        }
        baml.sync.atomic(self, () -> null {
            self._clear_ancestors(name);
            self._grant()
        })
    }

    function unreserve(self, name: string) -> null throws never {
        if (self.reserved.length() == 0) {
            return null;
        }
        baml.sync.atomic(self, () -> null {
            self.reserved.delete(name);
            self._grant()
        })
    }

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

class _Waiter {
    priority: float,
    granted: bool,
}

class _Schedule {
    priorities: map<string, float>,
    fail_fast: string,
    ratio: float,
    cutoff: float,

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
        if let at: int = name.last_index_of("#") {
            if let p: float = self.priorities.get(name.slice(0, at)) {
                return p;
            }
        }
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

    function admits(self, priority: float) -> bool {
        priority >= self.cutoff
    }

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

function _default_test_timeout_ms() -> int {
    300000
}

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
    let ordered = children
        .slice(0, children.length())
        .sort_by_key((child: TestSetChild) -> float { 0.0 - child.priority });
    for (let child in ordered) {
        let run = child.test_run;
        if (child.is_container) {
            if (run.schedule.priorities.length() > 0) {
                run.reserve(child.name, child.priority)
            } else {
                null
            }
            if (!(child.admit)()) {
                run.unreserve(child.name);
                continue;
            }
            futures.push(spawn { (child.name, (child.run)()) })
        } else {
            if (!run.schedule.admits(child.priority)) {
                continue;
            }
            run.acquire(child.name, child.priority);
            if (!(child.admit)()) {
                run.release();
                continue;
            }
            futures.push(spawn {
                let named = (child.name, (child.run)());
                run.release();
                named
            })
        }
    }
    let named_results = await baml.future.all(futures);
    root._aggregate_reports(named_results)
}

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

function _run_test(body: TestBody, runner: TestRunner?, timeout_ms: int) -> TestReport {
    let base_run: TestReportThunk = () -> TestReport {
        let start = baml.time.Instant.now();
        let result = if (timeout_ms > 0) {
            let work: baml.future.Future<RunReport, never> = spawn { root._run_body(body) };
            let timer: baml.future.Future<RunReport, never> = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(timeout_ms));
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

function _run_testset(children: TestSetChild[], runner: TestSetRunner?) -> TestSetReport {
    match (runner) {
        null => root._run_children_parallel(children),
        let r: TestSetRunner => r(children),
    }
}

function _expansion_error_report(name: string) -> TestSetReport {
    TestSetReport {
        outcome: "error",
        passed: 0,
        failed: 1,
        total: 1,
        failed_names: [name + "::(testset error)"],
        results: [],
        result_names: [],
    }
}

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

function _leaf_selected(name: string, include: string[], exclude: string[]) -> bool {
    if (root._any_pattern_matches(exclude, name)) {
        return false;
    }
    if (include.length() == 0) {
        return true;
    }
    root._any_pattern_matches(include, name)
}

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

function _subtree_excluded(prefix: string, excludes: string[]) -> bool {
    let descendant_prefix = prefix + "::";
    for (let pattern in excludes) {
        if (pattern.index_of("*") == null && descendant_prefix.index_of(pattern) != null) {
            return true;
        }
        if (pattern.ends_with("*") && root._glob_match(descendant_prefix, pattern)) {
            return true;
        }
    }
    false
}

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
    passed_ms: int[],
    failed_ms: int[],
    tolerated_ms: int[],
}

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
    let identities = if (
        executed.passed.length() == counts.passed
            && executed.failed.length() == counts.failed
            && executed.tolerated.length() == counts.tolerated
    ) {
        executed
    } else if (selected_names.length() == counts.total) {
        root._classify_selected_names(selected_names, report.failed_names, all_failed_names)
    } else {
        _LeafIdentities {
            passed: [],
            failed: [],
            tolerated: [],
            passed_ms: [],
            failed_ms: [],
            tolerated_ms: [],
        }
    };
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
    let skipped_names = root._skipped_names(flat, selected_names);
    flat.skipped_names_known = skipped_names != null;
    flat.skipped_names = skipped_names ?? [];
    flat.failed = flat.failed + verdict_failures;
    flat.total = flat.total + verdict_failures;
    flat
}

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
