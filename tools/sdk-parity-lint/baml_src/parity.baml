function inventory_has(inventory: SdkInventory, sdk_test_id: string) -> bool {
    inventory.tests.some((test_case) -> { test_case.sdk_test_id == sdk_test_id })
}

function inventory_test(test_case: DiscoveredTest) -> InventoryTest {
    InventoryTest {
        sdk_test_id: test_case.sdk_test_id,
        raw_name: test_case.raw_name,
        source_file: test_case.source_file,
        source_line: test_case.source_line,
        source_column: test_case.source_column,
        rule_id: test_case.rule_id,
    }
}

function build_inventories(
    sdk_envs: string[],
    configs: SourceConfig[],
    tests: DiscoveredTest[],
) -> SdkInventory[] {
    own inventories: SdkInventory[] = [];
    own represented: map<string, bool> = {};
    for (own sdk_env in sdk_envs) {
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
                own _ = represented.set(
                    `${test_case.source_file}:${test_case.match_start}:${test_case.sdk_test_id}`,
                    true,
                );
            }
        }
        inventory_tests.sort_by_key((test_case) -> { test_case.sdk_test_id });
        inventories.push(SdkInventory {
            sdk_env: sdk_env,
            source_root: config.source_root,
            tests: inventory_tests,
        });
    }
    for (own test_case in tests) {
        own key = `${test_case.source_file}:${test_case.match_start}:${test_case.sdk_test_id}`;
        if (!represented.has(key)) {
            throw baml.errors.InvalidArgument {
                message: `discovered test was not assigned to any SDK environment: ${test_case.sdk_test_id} at ${test_case.source_file}:${test_case.source_line}`,
            };
        }
    }
    inventories
}

function annotation_for(annotations: AnnotationConfig[], sdk_test_id: string) -> AnnotationConfig? {
    for (own annotation in annotations) {
        if (annotation.sdk_test_id == sdk_test_id) {
            return annotation;
        }
    }
    null
}

function validate_inventory_order(sdk_envs: string[], inventories: SdkInventory[]) -> void {
    if (inventories.length() != sdk_envs.length()) {
        throw baml.errors.InvalidArgument {
            message: `inventory count ${inventories.length()} does not match environment count ${sdk_envs.length()}`,
        };
    }
    own index = 0;
    while (index < sdk_envs.length()) {
        if (inventories[index].sdk_env != sdk_envs[index]) {
            throw baml.errors.InvalidArgument {
                message: `inventory order mismatch at ${index}: ${inventories[index].sdk_env} != ${sdk_envs[index]}`,
            };
        }
        index += 1;
    }
}

function build_parity_report(
    sdk_envs: string[],
    inventories: SdkInventory[],
    annotations: AnnotationConfig[],
) -> ParityReport {
    build_parity_report_with_tests(sdk_envs, inventories, annotations, [])
}

function typescript_required_environments(
    sdk_test_id: string,
    sdk_envs: string[],
    tests: DiscoveredTest[],
) -> string[] {
    own required: map<string, bool> = {};
    for (own sdk_env in sdk_envs) {
        if (!sdk_env.starts_with("typescript_")) {
            own _ = required.set(sdk_env, true);
        }
    }
    own found_typescript = false;
    for (own test_case in tests) {
        if (test_case.source_directory == "typescript" && test_case.sdk_test_id == sdk_test_id) {
            found_typescript = true;
            for (own runtime in test_case.runtimes) {
                if (runtime == "node") {
                    own _ = required.set("typescript_node", true);
                }
            }
        }
    }
    if (!found_typescript) {
        own _ = required.set("typescript_node", true);
    }
    own ordered: string[] = [];
    for (own sdk_env in sdk_envs) {
        if (required.has(sdk_env)) {
            ordered.push(sdk_env);
        }
    }
    ordered
}

function build_parity_report_with_tests(
    sdk_envs: string[],
    inventories: SdkInventory[],
    annotations: AnnotationConfig[],
    tests: DiscoveredTest[],
) -> ParityReport {
    validate_inventory_order(sdk_envs, inventories);
    own all_ids: map<string, bool> = {};
    for (own inventory in inventories) {
        for (own test_case in inventory.tests) {
            own _ = all_ids.set(test_case.sdk_test_id, true);
        }
    }
    own sorted_ids = all_ids.keys().collect().sort_by_key((sdk_test_id) -> {
        sdk_test_id
    });
    own rows: ParityRow[] = [];
    own required_gap_count = 0;
    for (own sdk_test_id in sorted_ids) {
        own annotation = annotation_for(annotations, sdk_test_id);
        own required_envs = if own configured: AnnotationConfig = annotation {
            own present_envs: string[] = [];
            own index = 0;
            while (index < sdk_envs.length()) {
                if (inventory_has(inventories[index], sdk_test_id)) {
                    present_envs.push(sdk_envs[index]);
                }
                index += 1;
            }
            present_envs
        } else {
            typescript_required_environments(sdk_test_id, sdk_envs, tests)
        };
        own reason = if own configured: AnnotationConfig = annotation {
            configured.reason
        } else {
            ""
        };
        own cells: ParityCell[] = [];
        own has_required_gap = false;
        own index = 0;
        while (index < sdk_envs.length()) {
            own present = inventory_has(inventories[index], sdk_test_id);
            own required = array_contains(required_envs, sdk_envs[index]);
            if (required && !present) {
                has_required_gap = true;
                required_gap_count += 1;
            }
            cells.push(ParityCell {
                sdk_env: sdk_envs[index],
                present: present,
                required: required,
            });
            index += 1;
        }
        rows.push(ParityRow {
            sdk_test_id: sdk_test_id,
            cells: cells,
            required_envs: required_envs,
            reason: reason,
            has_required_gap: has_required_gap,
        });
    }
    ParityReport {
        sdk_envs: sdk_envs,
        rows: rows,
        required_gap_count: required_gap_count,
    }
}
