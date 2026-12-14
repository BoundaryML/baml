// Self-update operates on fixture copies of candidate executables.

testset "wrapper self update" {
    let candidate = root.harness.Candidate.from_environment();

    test "self-update alias validates output format before updating" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.manage(candidate, ["self-update", "--output-format", "invalid"], success = false, diagnostic = "invalid");
        root.harness.require(!fixture.requests(), "invalid output format downloaded a wrapper");
    }

    if (candidate.supports([root.harness.Capability.NoSelfUpdate])) {
        test "disabled self update reports package manager guidance" {
            let fixture = root.harness.Fixture.start();
            defer { fixture.close(); }
            fixture.manage(
                candidate,
                ["self", "update"],
                success = false,
                diagnostic = "package manager",
            );
            root.harness.require(
                fixture.requests().length() == 0,
                "disabled self-update downloaded",
            );
            fixture.manage(candidate, ["self-update"], success = false, diagnostic = "package manager");
            root.harness.require(!fixture.requests(), "disabled self-update alias downloaded a wrapper");
        }
    }

    if (candidate.supports([root.harness.Capability.SelfUpdate])) {
        test "replaces wrapper copy" {
            let fixture = root.harness.Fixture.start();
            defer { fixture.close(); }
            let config_before = fixture.read(USER_CONFIG_FILE);
            let project_before = fixture.read(PROJECT_MANIFEST_FILE);

            root.harness.require(
                candidate.command.length() == 1,
                "self-update requires a copied executable candidate",
            );
            fixture.copy(candidate.command[0], `wrapper${fixture.suffix}`);
            let copy = root.harness.Candidate {
                label: candidate.label,
                command: [`${fixture.root}/wrapper${fixture.suffix}`],
                self_update: true,
            };
            fixture.wrapper_archive(mode = "valid");
            let state = fixture.read(CHANNEL_STATE_FILE);
            let updated = fixture.manage(
                copy,
                ["self-update", "--output-format", "json"],
                success = true,
            );
            root.harness.require(updated.stdout.to_string() == "", "update report reached stdout");
            root.harness.require(
                updated.stderr.to_string().includes("updated BAML wrapper"),
                "update report was not written to stderr",
            );
            fixture.behavior(REPLACEMENT_WRAPPER_IDENTITY, "replacement\n");
            let attempts = 0;
            while (attempts < 100) {
                let output = fixture.run(copy, ["check"]);
                if (output.stdout.to_string() == "replacement\n") {
                    break;
                }
                attempts += 1;
                baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
            }
            root.harness.require(
                fixture.calls().some((call) -> bool {
                    call.identity == REPLACEMENT_WRAPPER_IDENTITY
                }),
                "replacement wrapper did not take effect",
            );
            root.harness.require(
                fixture.read(CHANNEL_STATE_FILE) == state
                    && fixture.read(USER_CONFIG_FILE) == config_before
                    && fixture.read(PROJECT_MANIFEST_FILE) == project_before,
                "self-update changed toolchain selection",
            );
        }

        test "failed self update download preserves wrapper" {
            let fixture = root.harness.Fixture.start();
            defer { fixture.close(); }
            let config_before = fixture.read(USER_CONFIG_FILE);
            let project_before = fixture.read(PROJECT_MANIFEST_FILE);

            root.harness.require(
                candidate.command.length() == 1,
                "self-update requires a copied executable candidate",
            );
            fixture.copy(candidate.command[0], `wrapper${fixture.suffix}`);
            let copy = root.harness.Candidate {
                label: candidate.label,
                command: [`${fixture.root}/wrapper${fixture.suffix}`],
                self_update: true,
            };
            fixture.wrapper_archive(mode = "valid");
            fixture.write("server/wrapper.json.status", "500");
            let state = fixture.read(CHANNEL_STATE_FILE);
            fixture.manage(copy, ["self", "update"], success = false);
            fixture.check(copy, BASE_VERSION);
            root.harness.require(
                fixture.read(CHANNEL_STATE_FILE) == state
                    && fixture.read(USER_CONFIG_FILE) == config_before
                    && fixture.read(PROJECT_MANIFEST_FILE) == project_before,
                "self-update changed toolchain selection",
            );
        }

        test "failed self update checksum preserves wrapper" {
            let fixture = root.harness.Fixture.start();
            defer { fixture.close(); }
            let config_before = fixture.read(USER_CONFIG_FILE);
            let project_before = fixture.read(PROJECT_MANIFEST_FILE);

            root.harness.require(
                candidate.command.length() == 1,
                "self-update requires a copied executable candidate",
            );
            fixture.copy(candidate.command[0], `wrapper${fixture.suffix}`);
            let copy = root.harness.Candidate {
                label: candidate.label,
                command: [`${fixture.root}/wrapper${fixture.suffix}`],
                self_update: true,
            };
            fixture.wrapper_archive(mode = "checksum");
            let state = fixture.read(CHANNEL_STATE_FILE);
            let result = fixture.manage(copy, ["self", "update"], success = false);
            root.harness.require(
                fixture.requests().includes(
                    if (fixture.windows) {
                        "/wrapper.zip"
                    } else {
                        "/wrapper.tar.gz"
                    },
                ),
                "checksum failure happened before archive download",
            );
            root.harness.require(
                result.stderr.to_string().includes("sha256 mismatch"),
                `unexpected checksum diagnostic: ${result.stderr.to_string()}`,
            );
            fixture.check(copy, BASE_VERSION);
            root.harness.require(
                fixture.read(CHANNEL_STATE_FILE) == state
                    && fixture.read(USER_CONFIG_FILE) == config_before
                    && fixture.read(PROJECT_MANIFEST_FILE) == project_before,
                "self-update changed toolchain selection",
            );
        }

        if (candidate.supports([root.harness.Capability.PosixPermissions])) {
            test "self update restores executable permissions" {
                let fixture = root.harness.Fixture.start();
                defer { fixture.close(); }
                root.harness.require(
                    candidate.command.length() == 1,
                    "self-update requires a copied executable candidate",
                );
                fixture.copy(candidate.command[0], "wrapper");
                let copy = root.harness.Candidate {
                    label: candidate.label,
                    command: [`${fixture.root}/wrapper`],
                    self_update: true,
                };
                fixture.wrapper_archive(mode = "not-executable");
                fixture.manage(copy, ["self", "update"]);
                fixture.behavior(REPLACEMENT_WRAPPER_IDENTITY, "replacement\n");
                let output = fixture.run(copy, ["check"]);
                root.harness.require(
                    output.ok() && output.stdout.to_string() == "replacement\n",
                    "replacement is not executable",
                );
                root.harness.require(
                    fixture.calls()[0].identity == REPLACEMENT_WRAPPER_IDENTITY,
                    "replacement identity changed",
                );
            }

            test "failed self update staging preserves wrapper" {
                let fixture = root.harness.Fixture.start();
                defer { fixture.close(); }
                let config_before = fixture.read(USER_CONFIG_FILE);
                let project_before = fixture.read(PROJECT_MANIFEST_FILE);

                root.harness.require(
                    candidate.command.length() == 1,
                    "self-update requires a copied executable candidate",
                );
                fixture.copy(candidate.command[0], `wrapper${fixture.suffix}`);
                let copy = root.harness.Candidate {
                    label: candidate.label,
                    command: [`${fixture.root}/wrapper${fixture.suffix}`],
                    self_update: true,
                };
                fixture.wrapper_archive(mode = "valid");
                // Block staging in the executable's parent without depending on
                // implementation-specific temporary filenames.
                fixture.chmod(".", "555");
                defer { fixture.chmod(".", "755"); }
                let state = fixture.read(CHANNEL_STATE_FILE);
                fixture.manage(copy, ["self", "update"], success = false);
                root.harness.require(
                    fixture.requests().includes("/wrapper.tar.gz"),
                    "staging failure happened before archive download",
                );
                fixture.chmod(".", "755");
                fixture.check(copy, BASE_VERSION);
                root.harness.require(
                    fixture.read(CHANNEL_STATE_FILE) == state
                        && fixture.read(USER_CONFIG_FILE) == config_before
                        && fixture.read(PROJECT_MANIFEST_FILE) == project_before,
                    "self-update changed toolchain selection",
                );
            }
        }
    }

    if (
        candidate.supports(
            [
                root.harness.Capability.Windows,
                root.harness.Capability.SelfUpdate,
                root.harness.Capability.Posthog,
            ],
        )
    ) {
        test "windows self update replaces wrapper copy while telemetry drains" {
            let fixture = root.harness.Fixture.start();
            defer { fixture.close(); }
            fixture.env["DO_NOT_TRACK"] = "0";
            fixture.env["BAML_WRAPPER_TELEMETRY_HOST"] = fixture.env["BAML_MANIFEST_BASE_URL"];
            fixture.env["CI"] = "true";
            fixture.seed_telemetry();
            // Keep delivery active beyond the updater's five-second deadline.
            for (let batch in [1, 2, 3, 4, 5, 6]) {
                fixture.seed_queue(`sealed_before_update_${batch}.jsonl`);
            }
            fixture.write("telemetry.delay", "1");
            let config_before = fixture.read(USER_CONFIG_FILE);
            let project_before = fixture.read(PROJECT_MANIFEST_FILE);

            root.harness.require(
                candidate.command.length() == 1,
                "self-update requires a copied executable candidate",
            );
            fixture.copy(candidate.command[0], `wrapper${fixture.suffix}`);
            let copy = root.harness.Candidate {
                label: candidate.label,
                command: [`${fixture.root}/wrapper${fixture.suffix}`],
                self_update: true,
            };
            fixture.wrapper_archive(mode = "valid");
            let state = fixture.read(CHANNEL_STATE_FILE);
            fixture.manage(copy, ["self", "update"], success = true);
            fixture.behavior(REPLACEMENT_WRAPPER_IDENTITY, "replacement\n");
            let attempts = 0;
            while (attempts < 100) {
                let output = fixture.run(copy, ["check"]);
                if (output.stdout.to_string() == "replacement\n") {
                    break;
                }
                attempts += 1;
                baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
            }
            root.harness.require(
                fixture.calls().some((call) -> bool {
                    call.identity == REPLACEMENT_WRAPPER_IDENTITY
                }),
                "replacement wrapper did not take effect during telemetry delivery",
            );
            fixture.await_telemetry(6);
            root.harness.require(
                fixture.read(CHANNEL_STATE_FILE) == state
                    && fixture.read(USER_CONFIG_FILE) == config_before
                    && fixture.read(PROJECT_MANIFEST_FILE) == project_before,
                "self-update changed toolchain selection",
            );
        }
    }
}
