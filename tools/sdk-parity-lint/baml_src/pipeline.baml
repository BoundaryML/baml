function validate_repo_root(repo_root: string) -> string {
    own normalized = trim_trailing_slashes(repo_root);
    if (!baml.fs.exists(`${normalized}/baml_language/sdk_tests/crates`)) {
        throw baml.errors.InvalidArgument {
            message: `${normalized} is not a BAML repository with SDK tests`,
        };
    }
    normalized
}

function build_inventory_for(
    sdk_env: string,
    configs: SourceConfig[],
    tests: DiscoveredTest[],
) -> SdkInventory {
    if (!array_contains(sdk_environments(), sdk_env)) {
        throw baml.errors.InvalidArgument {
            message: `unknown SDK environment ${sdk_env}`,
        };
    }
    own source_directory = sdk_source_directory(sdk_env);
    own config = source_config_for(configs, source_directory);
    own inventory_tests: InventoryTest[] = [];
    own ids: map<string, string> = {};
    for (own test_case in tests) {
        own applies = test_case.source_directory == source_directory;
        if own runtime: string = sdk_runtime(sdk_env) {
            applies = applies && array_contains(test_case.runtimes, runtime);
        }
        if (applies) {
            if own previous: string = ids.get(test_case.sdk_test_id) {
                throw baml.errors.InvalidArgument {
                    message: `duplicate ${test_case.sdk_test_id} in ${sdk_env}: ${previous} and ${test_case.source_file}:${test_case.source_line}`,
                };
            }
            own _ = ids.set(
                test_case.sdk_test_id,
                `${test_case.source_file}:${test_case.source_line}`,
            );
            inventory_tests.push(inventory_test(test_case));
        }
    }
    inventory_tests.sort_by_key((test_case) -> { test_case.sdk_test_id });
    SdkInventory {
        sdk_env: sdk_env,
        source_root: config.source_root,
        tests: inventory_tests,
    }
}

function render_inventory_output(sdk_env: string, repo_root: string = ".") -> string {
    own normalized_repo_root = validate_repo_root(repo_root);
    own ast_grep_version = verify_ast_grep(normalized_repo_root);
    own configs = source_configs(normalized_repo_root);
    own source_directory = sdk_source_directory(sdk_env);
    own scan = scan_source(
        normalized_repo_root,
        source_config_for(configs, source_directory),
    );
    own tests = discover_tests([scan]);
    apply_typescript_runtime_gates(tests, [scan]);
    render_inventory(
        build_inventory_for(sdk_env, configs, tests),
        ast_grep_version,
    )
}

function render_parity_output(repo_root: string = ".") -> RenderedParity {
    own normalized_repo_root = validate_repo_root(repo_root);
    own ast_grep_version = verify_ast_grep(normalized_repo_root);
    own sdk_envs = sdk_environments();
    own configs = source_configs(normalized_repo_root);
    own scans = scan_all_sources(normalized_repo_root, configs);
    own tests = discover_tests(scans);
    apply_typescript_runtime_gates(tests, scans);
    own annotations = build_annotation_configs(normalized_repo_root, scans, tests);
    own inventories = build_inventories(sdk_envs, configs, tests);
    own report = build_parity_report_with_tests(sdk_envs, inventories, annotations, tests);
    RenderedParity {
        ast_grep_version: ast_grep_version,
        markdown: render_parity_report(report, ast_grep_version),
        distinct_test_ids: report.rows.length(),
        required_gap_count: report.required_gap_count,
    }
}

function resolve_repo_file(repo_root: string, path: string) -> string {
    if (path.starts_with("/")) {
        path
    } else {
        `${repo_root}/${trim_surrounding_slashes(path)}`
    }
}

function parent_directory(path: string) -> string {
    own last_separator = -1;
    own index = 0;
    while (index < path.length()) {
        if (path.at(index) == "/") {
            last_separator = index;
        }
        index += 1;
    }
    if (last_separator <= 0) {
        "."
    } else {
        path.slice(0, last_separator)
    }
}

function run_ratchet(
    repo_root: string = ".",
    baseline_file: string = "",
    output_file: string = "",
) -> RatchetResult {
    own normalized_repo_root = validate_repo_root(repo_root);
    own resolved_baseline = if (baseline_file.length() == 0) {
        `${normalized_repo_root}/baml_language/sdk_tests/crates/parity_analysis.md`
    } else {
        resolve_repo_file(normalized_repo_root, baseline_file)
    };
    own resolved_output = if (output_file.length() == 0) {
        `${parent_directory(resolved_baseline)}/parity_analysis.new.md`
    } else {
        resolve_repo_file(normalized_repo_root, output_file)
    };
    own sdk_envs = sdk_environments();
    own baseline = parse_baseline(baml.fs.read(resolved_baseline), resolved_baseline, sdk_envs);
    own _ = verify_ast_grep(normalized_repo_root);
    own configs = source_configs(normalized_repo_root);
    own scans = scan_all_sources(normalized_repo_root, configs);
    own tests = discover_tests(scans);
    apply_typescript_runtime_gates(tests, scans);
    own annotations = build_annotation_configs(normalized_repo_root, scans, tests);
    own inventories = build_inventories(sdk_envs, configs, tests);
    own report = build_parity_report_with_tests(sdk_envs, inventories, annotations, tests);
    own comparison = compare_to_baseline(baseline, report);
    RatchetResult {
        markdown: render_ratchet_report(report, comparison),
        baseline_file: resolved_baseline,
        output_file: resolved_output,
        total_ids: report.rows.length(),
        comparison: comparison,
    }
}

function render_parity_json_output(repo_root: string = ".") -> string {
    baml.json.stringify(render_parity_output(repo_root = repo_root))
}

function main(repo_root: string = ".") -> RenderedParity {
    render_parity_output(repo_root = repo_root)
}
