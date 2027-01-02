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

class _CollectorState {
    mut source_site: string?,
    mut tests: TestRegistration[],
    mut testsets: TestSetRegistration[],
    mut test_counts: map<string, int>,
    mut testset_counts: map<string, int>,
}

class TestCollector {
    prefix: string,
    _state: baml.sync.Mutex<_CollectorState>,

    function new(prefix: string) -> TestCollector {
        TestCollector {
            prefix: prefix,
            _state: baml.sync.Mutex.new(_CollectorState {
                source_site: null,
                tests: [],
                testsets: [],
                test_counts: {},
                testset_counts: {},
            }),
        }
    }

    function _clone(self) -> TestCollector throws never {
        TestCollector {
            prefix: self.prefix,
            _state: self._state.clone(),
        }
    }

    function _set_source_site(self, site: string?) -> void throws never {
        self._state.with((mut st) -> {
            st.source_site = site;
        });
    }

    function _tests_snapshot(self) -> TestRegistration[] throws never {
        self._state.with((mut st) -> {
            st.tests._slice_raw(0, st.tests.length())
        })
    }

    function _testsets_snapshot(self) -> TestSetRegistration[] throws never {
        self._state.with((mut st) -> {
            st.testsets._slice_raw(0, st.testsets.length())
        })
    }

    function register_test(self, name: string, own body: TestBody, own runner: TestRunner?) -> void {
        self._register_test(name, own body, own runner, null)
    }

    function _register_test(
        self,
        name: string,
        own body: TestBody,
        own runner: TestRunner?,
        declaration_offset: int?,
    ) -> void {
        own full_name = root._qualified_test_name("test", self.prefix, name);
        self._state.with((mut st) -> |own body, own runner| {
            own site = _nested_site(st.source_site, declaration_offset);
            own claimed = root._claim_test_name(mut st.test_counts, full_name);
            own _ = st.tests.push(TestRegistration {
                name: claimed,
                body: own body,
                runner: own runner,
                site: site,
            });
        });
    }

    function register_test_set(
        self,
        name: string,
        own collector: TestSetBody,
        own runner: TestSetRunner?,
    ) -> void {
        self._register_test_set(name, own collector, own runner, null)
    }

    function _register_test_set(
        self,
        name: string,
        own collector: TestSetBody,
        own runner: TestSetRunner?,
        declaration_offset: int?,
    ) -> void {
        own full_name = root._qualified_test_name("testset", self.prefix, name);
        self._state.with((mut st) -> |own collector, own runner| {
            own site = _nested_site(st.source_site, declaration_offset);
            own claimed = root._claim_test_name(mut st.testset_counts, full_name);
            own _ = st.testsets.push(TestSetRegistration {
                name: claimed,
                collector: own collector,
                runner: own runner,
                site: site,
            });
        });
    }

    /// Compiler-only top-level registration entry points. The owner is derived
    /// from the declaring file (`root` plus its BAML namespaces); nested items use
    /// the compiler's nested methods above and inherit this canonical prefix. `site`
    /// names the declaration statically (`<file key>#<index>`).
    function register_test_at(
        self,
        owner: string,
        name: string,
        own body: TestBody,
        own runner: TestRunner?,
        site: string,
    ) -> void {
        own full_name = root._qualified_test_name("test", owner, name);
        self._state.with((mut st) -> |own body, own runner| {
            own claimed = root._claim_test_name(mut st.test_counts, full_name);
            own _ = st.tests.push(TestRegistration {
                name: claimed,
                body: own body,
                runner: own runner,
                site: site,
            });
        });
    }

    function register_test_set_at(
        self,
        owner: string,
        name: string,
        own collector: TestSetBody,
        own runner: TestSetRunner?,
        site: string,
    ) -> void {
        own full_name = root._qualified_test_name("testset", owner, name);
        self._state.with((mut st) -> |own collector, own runner| {
            own claimed = root._claim_test_name(mut st.testset_counts, full_name);
            own _ = st.testsets.push(TestSetRegistration {
                name: claimed,
                collector: own collector,
                runner: own runner,
                site: site,
            });
        });
    }
}

function _nested_site(source_site: string?, declaration_offset: int?) -> string? throws never {
    match ((source_site, declaration_offset)) {
        (borrow base: string, borrow offset: int) => base + "@" + string.from(offset),
        _ => null,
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

/// (internal) Number `full_name` against `counts`, and count the id it takes.
/// An id counts toward itself and toward its prefix before every `#`, so an
/// explicit `name#x` is a duplicate of `name`.
function _claim_test_name(mut counts: map<string, int>, full_name: string) -> string {
    own final_name = root._numbered_test_name(full_name, counts.get(full_name) ?? 0);
    own parts = final_name.split("#");
    own counted = parts[0];
    for (own i = 1; i < parts.length(); i += 1) {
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

    function new(own register: TestSetBody) -> TestFile {
        TestFile { register: own register }
    }
}

implement reflect._TestSource for TestFile {
    function package_tests(self, package: reflect.Package) -> map<string, () -> null throws unknown>
        throws unknown
    {
        own tests: map<string, () -> null throws unknown> = {};
        for (own registered in root.registry(package = package).collector._tests_snapshot()) {
            own TestRegistration { name, body, runner: _, site: _ } = registered;
            tests.set(name, own body);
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
    own collector = TestCollector.new("");
    borrow globals = package.globals();
    for (own name in globals.keys()) {
        if (name.ends_with(".$tests")) {
            if borrow sources: reflect._TestSource[] = globals[name] {
                for (own i = 0; i < sources.length(); i += 1) {
                    if borrow file: TestFile = sources[i] {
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
    expansions: baml.sync.Mutex<map<string, TestRegistry>>,
    loading_time_ms: int,

    function new(collector: TestCollector) -> TestRegistry {
        TestRegistry {
            collector: collector._clone(),
            expansions: baml.sync.Mutex.new<map<string, TestRegistry>>({}),
            loading_time_ms: 0,
        }
    }

    function _clone(self) -> TestRegistry throws never {
        TestRegistry {
            collector: self.collector._clone(),
            expansions: self.expansions.clone(),
            loading_time_ms: self.loading_time_ms,
        }
    }

    function _get_expansion(self, name: string) -> TestRegistry? throws never {
        self.expansions.with((mut exps) -> {
            match (exps.get(name)) {
                borrow sub: TestRegistry => sub._clone(),
                null => null,
            }
        })
    }

    function _find_expansion_for_descendant(self, name: string) -> TestRegistry? throws never {
        self.expansions.with((mut exps) -> {
            for (own k in exps.keys()) {
                if (name.starts_with(k + "::")) {
                    if borrow sub: TestRegistry = exps.get(k) {
                        return sub._clone();
                    }
                }
            }
            null
        })
    }

    /// Serialize registry to pure-data list for the UI.
    /// Checks expansions map to determine lazy vs expanded for each testset.
    ///
    /// Tests are serialized before testsets by design — tests are leaf items,
    /// testsets are containers.
    function serialize(self) -> SerializedTestDef[] {
        own items: SerializedTestDef[] = [];
        for (own t in self.collector._tests_snapshot()) {
            items.push(SerializedTest {
                type: "test",
                name: t.name,
            })
        }
        for (own ts in self.collector._testsets_snapshot()) {
            own expanded = self._get_expansion(ts.name);
            match (own expanded) {
                own sub: TestRegistry => {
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
        for (own t in self.collector._tests_snapshot()) {
            if (t.name == name) {
                own TestRegistration { name: _, body, runner, site: _ } = t;
                return root._run_test(own body, runner, root._default_test_timeout_ms());
            }
        }
        if own sub: TestRegistry = self._find_expansion_for_descendant(name) {
            return sub.run_test(name);
        }
        throw ("Test not found: " + name);
    }

    function run_testset(self, name: string) -> TestSetReport {
        for (own ts in self.collector._testsets_snapshot()) {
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
        if own sub: TestRegistry = self._find_expansion_for_descendant(name) {
            return sub.run_testset(name);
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
        fail_fast: string,
    ) -> FlatTestReport {
        // Always discover the selected leaf IDs first. Besides supplying canonical
        // console identities, this makes structural registration errors actionable
        // even when the unfiltered execution path preserves run_all semantics.
        own selected_names = root._select_names_layered(
            self,
            profile_include,
            profile_exclude,
            cli_include,
            cli_exclude,
        );
        own run = root._test_run(max_concurrency, timeout_ms, fail_fast = fail_fast);
        own report = if (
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
        root._flatten_with_tolerated(report, selected_names)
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

    /// Expand a lazy testset by name. Searches recursively through expanded
    /// sub-registries so nested testsets can be expanded too.
    function expand_set(self, name: string) -> SerializedTestDef[] {
        for (own ts in self.collector._testsets_snapshot()) {
            if (ts.name == name) {
                own _ = self._expand_testset_registry(ts);
                return self.serialize();
            }
        }
        if own sub: TestRegistry = self._find_expansion_for_descendant(name) {
            return sub.expand_set(name);
        }
        throw ("TestSet not found for expansion: " + name);
    }

    function _expand_testset_registry(self, ts: TestSetRegistration) -> TestRegistry {
        if own existing: TestRegistry = self._get_expansion(ts.name) {
            return existing;
        }
        own start = baml.time.Instant.now();
        own sub_collector = TestCollector.new(ts.name);
        sub_collector._set_source_site(ts.site);
        (ts.collector)(sub_collector);
        own elapsed = start.elapsed().to_milliseconds().to_int() catch (_) {
            baml.errors.InvalidArgument { message } => {
                baml.sys.panic("testing: expansion duration: " + message)
            },
        };
        own sub_registry = TestRegistry {
            collector: own sub_collector,
            expansions: baml.sync.Mutex.new<map<string, TestRegistry>>({}),
            loading_time_ms: elapsed,
        };
        self.expansions.with((mut exps) -> {
            exps.set(ts.name, sub_registry._clone());
        });
        sub_registry
    }
}

function _testset_children(
    registry: TestRegistry,
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild[] {
    own children: TestSetChild[] = [];
    for (own t in registry.collector._tests_snapshot()) {
        children.push(root._test_child(own t, run, under_runner))
    }
    for (own ts in registry.collector._testsets_snapshot()) {
        children.push(root._testset_child(registry, own ts, run, under_runner))
    }
    children
}

function _testset_children_selected(
    registry: TestRegistry,
    names: string[],
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild[] {
    own children: TestSetChild[] = [];
    for (own t in registry.collector._tests_snapshot()) {
        if (names.includes(t.name)) {
            children.push(root._test_child(own t, run, under_runner))
        } else {
            null
        }
    }
    for (own ts in registry.collector._testsets_snapshot()) {
        own prefix = `${ts.name}::`;
        // Select testsets by descendant match only. `names` holds leaf paths, and a
        // testset contributes only "name::..." descendants — never a bare "name" — so
        // an exact ts.name match can happen only when a same-named top-level `test`
        // was selected (tests and testsets dedupe in separate collections, so the
        // names can collide). Honoring that would wrongly run the whole testset.
        if (names.some((n) -> { n.starts_with(prefix) })) {
            children.push(
                root._testset_child_selected(registry, own ts, names, run, under_runner),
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
    own registration: TestRegistration,
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild {
    own name = registration.name;
    own reg_slot: TestRegistration[] = [own registration];
    own schedule = run.schedule._clone();
    own admit_schedule = run.schedule._clone();
    own timeout_ms = run.timeout_ms;
    TestSetChild {
        name: name,
        run: () -> ChildReport |own reg_slot, own schedule| {
            // A custom runner can call `run` without asking `admit`: a test
            // stopped by `--fail-fast` still does not start.
            if (!schedule.admits()) {
                return TestReport {
                    outcome: "skip",
                    runs: [],
                };
            }
            own reg = reg_slot._slice_raw(0, 1).pop()
                ?? baml.sys.panic("testing: missing test registration");
            own TestRegistration { name: _, body, runner, site: _ } = reg;
            own report = root._run_test(own body, runner, timeout_ms);
            if (!under_runner && report.outcome != "pass") {
                schedule.signal()
            } else {
                null
            }
            report
        },
        test_run: run._clone(),
        is_container: false,
        admit: () -> bool |own admit_schedule| { admit_schedule.admits() },
    }
}

function _testset_child(
    registry: TestRegistry,
    own ts: TestSetRegistration,
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild {
    own ts_name = ts.name;
    own inner_under_runner = under_runner || ts.runner != null;
    own reg = registry._clone();
    own ts_copy = ts;
    own run_for_child = run._clone();
    own run_for_closure = run._clone();
    own schedule = run.schedule._clone();
    own admit_schedule = run.schedule._clone();
    TestSetChild {
        name: ts_name,
        test_run: own run_for_child,
        is_container: true,
        run: () -> ChildReport |own reg, own ts_copy, own run_for_closure, own schedule| {
            // A custom runner can call `run` without asking `admit`: a
            // testset stopped by `--fail-fast` does not expand or run its own
            // runner.
            if (!schedule.admits()) {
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
            own expansion_failed = false;
            own report = root._run_testset(
                root._testset_children(
                    reg._expand_testset_registry(ts_copy),
                    run_for_closure,
                    inner_under_runner,
                ),
                ts_copy.runner,
            ) catch_all (e) {
                baml.panics.Panic => {
                    expansion_failed = true;
                    root._expansion_error_report(ts_copy.name)
                },
                _ => {
                    expansion_failed = true;
                    root._expansion_error_report(ts_copy.name)
                },
            };
            root._signal_testset(
                schedule,
                (ts_copy.runner != null || expansion_failed) && !under_runner,
                own report,
            )
        },
        admit: () -> bool |own admit_schedule| { admit_schedule.admits() },
    }
}

function _testset_child_selected(
    registry: TestRegistry,
    own ts: TestSetRegistration,
    names: string[],
    run: _TestRun,
    under_runner: bool,
) -> TestSetChild {
    own ts_name = ts.name;
    own inner_under_runner = under_runner || ts.runner != null;
    own reg = registry._clone();
    own ts_copy = ts;
    own names_copy = names.clone();
    own run_for_child = run._clone();
    own run_for_closure = run._clone();
    own schedule = run.schedule._clone();
    own admit_schedule = run.schedule._clone();
    TestSetChild {
        name: ts_name,
        test_run: own run_for_child,
        is_container: true,
        run: () -> ChildReport |own reg, own ts_copy, own names_copy, own run_for_closure, own schedule| {
            // A custom runner can call `run` without asking `admit`: a
            // testset stopped by `--fail-fast` does not expand or run its own
            // runner.
            if (!schedule.admits()) {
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
            own expansion_failed = false;
            own report = root._run_testset(
                root._testset_children_selected(
                    reg._expand_testset_registry(ts_copy),
                    names_copy,
                    run_for_closure,
                    inner_under_runner,
                ),
                ts_copy.runner,
            ) catch_all (e) {
                baml.panics.Panic => {
                    expansion_failed = true;
                    root._expansion_error_report(ts_copy.name)
                },
                _ => {
                    expansion_failed = true;
                    root._expansion_error_report(ts_copy.name)
                },
            };
            root._signal_testset(
                schedule,
                (ts_copy.runner != null || expansion_failed) && !under_runner,
                own report,
            )
        },
        admit: () -> bool |own admit_schedule| { admit_schedule.admits() },
    }
}

/// (internal) A testset with a runner is judged by its aggregate verdict: when
/// that fails, and no enclosing runner judges it in turn (`signals`), the
/// failure triggers `--fail-fast`.
function _signal_testset(
    schedule: _Schedule,
    signals: bool,
    own report: TestSetReport,
) -> ChildReport {
    if (signals && report.outcome != "pass") {
        schedule.signal()
    } else {
        null
    }
    report
}

function _aggregate_reports(own named_results: _NamedChildReport[]) -> TestSetReport {
    own passed = 0;
    own failed = 0;
    own has_error = false;
    own failed_names: string[] = [];
    own results: ChildReport[] = [];
    own result_names: string[] = [];
    for (own pair in named_results) {
        own (child_name, result) = pair;
        own outcome = match (result) {
            borrow report: TestReport => report.outcome,
            borrow report: TestSetReport => report.outcome,
        };
        // Cut off before it started: in no report, like a refused child.
        if (outcome == "skip") {
            continue;
        }
        if (outcome == "pass") {
            passed += 1;
        } else {
            failed += 1;
            own child_failed_names = match (result) {
                borrow report: TestReport => [child_name],
                borrow report: TestSetReport => {
                    if (report.failed_names.length() > 0) {
                        report.failed_names.clone()
                    } else {
                        [child_name]
                    }
                },
            };
            for (own name in child_failed_names) {
                failed_names.push(name)
            }
            if (outcome == "error") {
                has_error = true;
            } else {
                null
            }
        }
        results.push(own result);
        result_names.push(child_name);
    }
    own outcome: Outcome = if (has_error) {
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
        failed_names: own failed_names,
        results: own results,
        result_names: own result_names,
    }
}

/// (internal) One run's state, created by the run's entry point and passed
/// down to every child it builds: the gate on concurrently RUNNING leaf test
/// bodies, the per-test deadline, and the `--fail-fast` schedule. A test body
/// that starts a run of its own gets a state, and so a budget, of its own.
///
/// A leaf acquires a slot BEFORE its body is spawned, so a gated test costs
/// nothing (no VM thread, no watchdog timer) until a slot frees.
class _TestRunState {
    mut free: int,
    mut waiters: baml.sync.Mutex<_Waiter>[],
}

class _TestRun {
    state: baml.sync.Mutex<_TestRunState>,
    // Per-test deadline in milliseconds. Zero or negative means no deadline.
    timeout_ms: int,
    schedule: _Schedule,

    function _clone(self) -> _TestRun throws never {
        _TestRun {
            state: self.state.clone(),
            timeout_ms: self.timeout_ms,
            schedule: self.schedule._clone(),
        }
    }

    /// Wait for a concurrency slot.
    function acquire(self) -> null throws never {
        own me = baml.sync.Mutex.new(_Waiter { granted: false });
        self.state.with((mut st) -> {
            st.waiters.push(me.clone());
            _grant_waiters(mut st);
        });
        // Park briefly rather than spin. Only a waiting dispatcher polls, and
        // there is at most one per currently-expanding testset, so the wakeup
        // load is bounded by testset nesting, not by test count.
        while (true) {
            own granted = me.with((mut w) -> { w.granted });
            if (granted) {
                break;
            }
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
        }
        null
    }

    function release(self) -> null throws never {
        self.state.with((mut st) -> {
            st.free = st.free + 1;
            _grant_waiters(mut st);
        });
        null
    }
}

// Hand free slots to waiting leaves in FIFO order. Callers hold the run lock.
function _grant_waiters(mut st: _TestRunState) -> null throws never {
    while (st.free > 0 && st.waiters.length() > 0) {
        st.free = st.free - 1;
        if own waiter: baml.sync.Mutex<_Waiter> = st.waiters.remove_at(0) {
            waiter.with((mut w) -> {
                w.granted = true;
            });
        } else {
            null
        }
    }
    null
}

class _Waiter {
    mut granted: bool,
}

class _ScheduleState {
    mut stopped: bool,
}

class _Schedule {
    fail_fast: string,
    state: baml.sync.Mutex<_ScheduleState>,

    function _clone(self) -> _Schedule throws never {
        _Schedule {
            fail_fast: self.fail_fast,
            state: self.state.clone(),
        }
    }

    /// Whether a child may still start.
    function admits(self) -> bool {
        self.state.with((mut st) -> { !st.stopped })
    }

    /// A failure occurred: stop starting further children when `--fail-fast` is on.
    function signal(self) -> null throws never {
        if (self.fail_fast == "off") {
            return null;
        }
        self.state.with((mut st) -> {
            st.stopped = true;
        });
        null
    }
}

function _schedule(fail_fast: string) -> _Schedule {
    _Schedule {
        fail_fast: fail_fast,
        state: baml.sync.Mutex.new(_ScheduleState { stopped: false }),
    }
}

function _default_test_timeout_ms() -> int {
    300000
}

/// (internal) A run admitting `max_concurrency` leaves at once, each with a
/// `timeout_ms` deadline. A zero or negative `max_concurrency` means "no
/// explicit budget": fall back to a bound that keeps a pathological fan-out
/// from creating thousands of live VM threads while staying above any real
/// machine's core count (the CLI always passes an explicit budget).
function _test_run(
    max_concurrency: int,
    timeout_ms: int,
    fail_fast: string = "off",
) -> _TestRun {
    own capacity = if (max_concurrency > 0) {
        max_concurrency
    } else {
        64
    };
    _TestRun {
        state: baml.sync.Mutex.new(_TestRunState {
            free: capacity,
            waiters: [],
        }),
        timeout_ms: timeout_ms,
        schedule: root._schedule(fail_fast),
    }
}

function _run_children_parallel(children: TestSetChild[]) -> TestSetReport throws never {
    own named_results = scope {
        own futures: baml.future.Future<_NamedChildReport, never>[] = [];
        for (own i = 0; i < children.length(); i += 1) {
            borrow child = children[i];
            borrow run = child.test_run;
            if (child.is_container) {
                if (!(child.admit)()) {
                    continue;
                }
                // Containers only spawn and await; admitting them freely cannot
                // oversubscribe the machine, and gating them could deadlock the
                // slots their own leaves need.
                own idx = i;
                futures.push(spawn |own idx| { (children[idx].name, (children[idx].run)()) })
            } else {
                if (!run.schedule.admits()) {
                    continue;
                }
                // Acquire on the dispatcher, before the spawn exists: the whole
                // point is that an inadmissible leaf has no thread yet.
                run.acquire();
                // `--fail-fast` may have fired while this leaf waited for a slot.
                if (!(child.admit)()) {
                    run.release();
                    continue;
                }
                own idx = i;
                own run_handle = run._clone();
                futures.push(spawn |own idx, own run_handle| {
                    own named = (children[idx].name, (children[idx].run)());
                    // `run` is total: a leaf is `run_test`, whose runner arm
                    // catches middleware panics precisely so this release is
                    // reached on every outcome.
                    run_handle.release();
                    named
                })
            }
        }
        await baml.future.all(own futures)
    };
    root._aggregate_reports(own named_results)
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
        borrow p: baml.panics.UserPanic => {
            RunReport {
                outcome: "fail",
                duration_ms: 0,
                message: p.message,
            }
        },
        borrow p: baml.panics.AssertionFailed => {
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
function _run_test(own body: TestBody, runner: TestRunner?, timeout_ms: int) -> TestReport {
    own base_run: TestReportThunk = () -> TestReport |own body| {
        own start = baml.time.Instant.now();
        own result = if (timeout_ms > 0) {
            scope {
                own work: baml.future.Future<RunReport, never> =
                    spawn { root._run_body(body) };
                own work_id = work._id();
                own timer: baml.future.Future<RunReport, never> = spawn |own work_id| {
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(timeout_ms));
                    // Read before the race cancels the body: where it is stuck,
                    // and every task it is waiting on. Guard with `catch_all_panics`
                    // so native/non-host runtimes that panic with `HostUnavailable`
                    // still surface the timeout message.
                    own report = baml.future._task_report(work_id) catch_all_panics (_) {
                        _ => "",
                    };
                    own stuck = if (report == "") { "" } else { "\n" + report };
                    RunReport {
                        outcome: "fail",
                        duration_ms: 0,
                        message: "test timed out after "
                            + timeout_ms.to_string()
                            + "ms (override with --test-timeout)"
                            + stuck,
                    }
                };
                (await baml.future.race([own work, own timer])) catch_all (e) {
                    _ => {
                        RunReport {
                            outcome: "fail",
                            duration_ms: 0,
                            message: "test task failed unexpectedly",
                        }
                    },
                }
            }
        } else {
            root._run_body(body)
        };
        own duration = start.elapsed().to_milliseconds().to_int() catch (_) {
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
        borrow r: TestRunner => {
            // Runner middleware is user code with no totality contract of its
            // own. Catching here is what makes `run_test` total: a panicking
            // runner becomes a failed report, never a throw that escapes the
            // leaf's task.
            {
                own wrapped: TestReportThunk = r(own base_run);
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
        borrow r: TestSetRunner => r(children),
    }
}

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
    own parts = pattern.split("*");
    own n = parts.length();
    if (n == 1) {
        return subject.index_of(pattern) != null;
    }
    own first = parts[0];
    own last = parts[n - 1];
    if (!subject.starts_with(first)) {
        return false;
    }
    if (!subject.ends_with(last)) {
        return false;
    }
    own start = first.length();
    own end_limit = subject.length() - last.length();
    if (start > end_limit) {
        return false;
    }
    own pos = start;
    for (own i = 1; i < n - 1; i += 1) {
        own part = parts[i];
        if (part != "") {
            if own idx: int = subject.slice(pos, end_limit).index_of(part) {
                pos = pos + idx + part.length();
            } else {
                return false;
            }
        }
    }
    true
}

function _any_pattern_matches(pats: string[], canonical_id: string) -> bool {
    for (own i = 0; i < pats.length(); i += 1) {
        if (root._glob_match(canonical_id, pats[i])) {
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
    own descendant_prefix = prefix + "::";
    for (own i = 0; i < excludes.length(); i += 1) {
        own pattern = excludes[i];
        if (pattern.index_of("*") == null && descendant_prefix.index_of(pattern) != null) {
            return true;
        }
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
    own descendant_prefix = prefix + "::";
    match (pattern.index_of("*")) {
        null => true,
        borrow star: int => {
            own literal = pattern.slice(0, star);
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
    for (own i = 0; i < include.length(); i += 1) {
        if (root._pattern_may_match_descendant(include[i], prefix)) {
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
    own out: string[] = [];
    for (own t in registry.collector._tests_snapshot()) {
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
    for (own ts in registry.collector._testsets_snapshot()) {
        // Each filter layer narrows independently. If either layer proves the
        // subtree cannot contribute a selected leaf, do not execute its collector.
        if (
            root._subtree_may_be_selected(ts.name, profile_include, profile_exclude)
                && root._subtree_may_be_selected(ts.name, cli_include, cli_exclude)
        ) {
            own names = root._collect_subtree_names_layered(
                registry,
                ts,
                profile_include,
                profile_exclude,
                cli_include,
                cli_exclude,
            );
            for (own name in names) {
                out.push(name)
            }
        }
    }
    out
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
        own err: InvalidTestName => throw err,
        baml.panics.Panic => {
            own sentinel = ts.name + "::(failed to expand)";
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
            own sentinel = ts.name + "::(failed to expand)";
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
    mut passed: string[],
    mut failed: string[],
    mut tolerated: string[],
    // Durations in milliseconds, parallel to the arrays above; `-1` for a
    // leaf with no measured run. Left EMPTY by the fallback classifiers,
    // which have names but no reports.
    mut passed_ms: int[],
    mut failed_ms: int[],
    mut tolerated_ms: int[],
}

function _count_leaves(results: ChildReport[], tolerated_by_parent: bool) -> _LeafCounts {
    own passed = 0;
    own failed = 0;
    own tolerated = 0;
    own total = 0;
    for (own i = 0; i < results.length(); i += 1) {
        borrow r = results[i];
        own delta = match (r) {
            borrow tr: TestReport => {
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
            borrow tsr: TestSetReport => {
                own ft = tolerated_by_parent || (tsr.outcome == "pass");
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
    own top_tolerated = report.outcome == "pass";
    own counts = if (report.results.length() > 0) {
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
    own messages: string[] = [];
    root._collect_leaf_messages(report.results, mut messages);
    own all_failed_names: string[] = [];
    root._collect_all_failed_names(report, mut all_failed_names);
    own executed = _LeafIdentities {
        passed: [],
        failed: [],
        tolerated: [],
        passed_ms: [],
        failed_ms: [],
        tolerated_ms: [],
    };
    root._collect_leaf_identities(report, top_tolerated, selected_names, mut executed);
    // Built-in reports carry names parallel to their executed child results.
    // Custom runners written before result_names existed may not; fall back to
    // selection/failure correlation only when the executed partition cannot
    // account for the leaf counts.
    own identities = if (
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
    own verdict_failures = if (report.outcome != "pass" && counts.failed == 0) {
        1
    } else {
        0
    };
    own _LeafIdentities {
        passed,
        failed,
        tolerated,
        passed_ms,
        failed_ms,
        tolerated_ms,
    } = identities;
    own flat = FlatTestReport {
        outcome: report.outcome,
        passed: counts.passed,
        failed: counts.failed,
        tolerated: counts.tolerated,
        total: counts.total,
        passed_names: own passed,
        failed_names: own failed,
        tolerated_names: own tolerated,
        passed_ms: own passed_ms,
        failed_ms: own failed_ms,
        tolerated_ms: own tolerated_ms,
        messages: own messages,
        skipped_names: [],
        skipped_names_known: true,
    };
    // Before the verdict failure, which has no leaf name of its own.
    own skipped_names = root._skipped_names(flat, selected_names);
    FlatTestReport {
        ...flat,
        failed: counts.failed + verdict_failures,
        total: counts.total + verdict_failures,
        skipped_names_known: skipped_names != null,
        skipped_names: skipped_names ?? [],
    }
}

/// (internal) The selected leaves that appear nowhere in `flat`: never run.
/// Null when `flat`'s identities do not account for every counted leaf (an
/// older custom runner), since then a missing name proves nothing.
function _skipped_names(flat: FlatTestReport, selected_names: string[]) -> string[]? {
    own reported =
        flat.passed_names.length() + flat.failed_names.length() + flat.tolerated_names.length();
    if (reported != flat.passed + flat.failed + flat.tolerated) {
        return null;
    }
    own ran: map<string, bool> = {};
    for (own i = 0; i < flat.passed_names.length(); i += 1) {
        ran.set(flat.passed_names[i], true);
    }
    for (own i = 0; i < flat.failed_names.length(); i += 1) {
        ran.set(flat.failed_names[i], true);
    }
    for (own i = 0; i < flat.tolerated_names.length(); i += 1) {
        ran.set(flat.tolerated_names[i], true);
    }
    selected_names.filter((name: string) -> bool { !ran.has(name) })
}

function _classify_selected_names(
    selected_names: string[],
    hard_failed_names: string[],
    all_failed_names: string[],
) -> _LeafIdentities {
    own out = _LeafIdentities {
        passed: [],
        failed: [],
        tolerated: [],
        passed_ms: [],
        failed_ms: [],
        tolerated_ms: [],
    };
    for (own i = 0; i < selected_names.length(); i += 1) {
        own name = selected_names[i];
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
    for (own i = 0; i < names.length(); i += 1) {
        if (names[i] == name) {
            return true;
        }
    }
    false
}

function _failure_matches_selected(selected: string, failed_names: string[]) -> bool {
    if (root._name_in(selected, failed_names)) {
        return true;
    }
    own sentinel_suffix = "::(failed to expand)";
    if (selected.ends_with(sentinel_suffix)) {
        own prefix = selected.slice(0, selected.length() - sentinel_suffix.length()) + "::";
        for (own i = 0; i < failed_names.length(); i += 1) {
            if (failed_names[i].starts_with(prefix)) {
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
    mut out: _LeafIdentities,
) -> void {
    match (report.result_names) {
        null => null,
        borrow names: string[] => {
            own limit = if (names.length() < report.results.length()) {
                names.length()
            } else {
                report.results.length()
            };
            for (own i = 0; i < limit; i += 1) {
                own name = names[i];
                match (report.results[i]) {
                    borrow leaf: TestReport => {
                        own leaf_ms = if (leaf.runs.length() > 0) {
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
                    borrow nested: TestSetReport => {
                        own nested_tolerated = tolerated_by_parent || (nested.outcome == "pass");
                        if (nested.results.length() > 0) {
                            root._collect_leaf_identities(
                                nested,
                                nested_tolerated,
                                selected_names,
                                mut out,
                            )
                        } else if (nested.failed > 0) {
                            own sentinel = name + "::(failed to expand)";
                            own identity = if (root._name_in(sentinel, selected_names)) {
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

function _collect_all_failed_names(report: TestSetReport, mut out: string[]) -> void {
    for (own i = 0; i < report.failed_names.length(); i += 1) {
        own name = report.failed_names[i];
        if (!root._name_in(name, out)) {
            out.push(name)
        }
    }
    for (own i = 0; i < report.results.length(); i += 1) {
        match (report.results[i]) {
            TestReport => null,
            borrow nested: TestSetReport => root._collect_all_failed_names(nested, mut out),
        }
    }
}

function _collect_leaf_messages(results: ChildReport[], mut out: string[]) -> void {
    for (own i = 0; i < results.length(); i += 1) {
        match (results[i]) {
            borrow tr: TestReport => {
                for (own j = 0; j < tr.runs.length(); j += 1) {
                    borrow run = tr.runs[j];
                    if (run.outcome != "pass") {
                        if own m: string = run.message {
                            out.push(m);
                        }
                    }
                }
            },
            borrow tsr: TestSetReport => {
                root._collect_leaf_messages(tsr.results, mut out);
            },
        }
    }
}
