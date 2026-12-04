// Wrapper help, CLI delegation, argument validation, and standard streams.

testset "CLI delegation" {
    let candidate = root.harness.Candidate.from_environment();

    test "delegation preserves arguments stdio and exit code" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.behavior(
            BASE_VERSION,
            "",
            code = 23,
            args = ["check", "--weird", "a b", "ü"],
            stderr = "diagnostic",
            echo_stdin = true,
        );
        fixture.check(
            candidate,
            BASE_VERSION,
            args = ["check", "--weird", "a b", "ü"],
            output = `
                stdin

                no final newline
            `,
            code = 23,
            stdin = `
                stdin

                no final newline
            `,
            expected_stderr = "diagnostic",
        );
    }

    test "removed pin command is rejected" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.manage(candidate, ["toolchain", "pin", BASE_VERSION], success = false);
        root.harness.require(fixture.requests().length() == 0, "removed pin command used network");
    }

    test "invalid management arguments are rejected" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.manage(candidate, ["toolchain", "use", "--unknown", BASE_VERSION], success = false);
        fixture.manage(candidate, ["toolchain", "update", "extra"], success = false);
        root.harness.require(fixture.requests().length() == 0, "invalid wrapper arguments used network");
    }

    test "delegation supports simultaneous binary stdio" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        let payload = "x".repeat(STRESS_PAYLOAD_BYTES);
        fixture.behavior(BASE_VERSION, payload, stderr = payload, echo_stdin = true);
        let child = baml.sys.subprocess(
            candidate.command[0],
            args = candidate.command.slice(1, candidate.command.length()).concat(["check"]),
            cwd = fixture.cwd,
            env = root.harness.process_environment(fixture.env),
            inherit_env = false,
            stdin = "pipe",
            stdout = "pipe",
            stderr = "pipe",
        );
        defer { child.kill(); child.close(); }
        let out = spawn { (child.stdout ?? baml.sys.panic("missing stdout pipe")).upcast<baml.io.Read>().bytes() };
        let err = spawn { (child.stderr ?? baml.sys.panic("missing stderr pipe")).upcast<baml.io.Read>().bytes() };
        let input = payload.to_utf8().concat(uint8array.from_hex("00ff80fe0a"));
        let stdin = child.stdin ?? baml.sys.panic("missing stdin pipe");
        stdin.upcast<baml.io.Write>().write(input);
        stdin.close();
        root.harness.require(child.wait(timeout = baml.time.Duration.from_seconds(15)).ok(), "duplex child failed");
        root.harness.require(
            (await out).to_hex() == payload.to_utf8().concat(input).to_hex(),
            "stdout bytes changed or were truncated",
        );
        root.harness.require(
            (await err).to_hex() == payload.to_utf8().to_hex(),
            "stderr bytes changed or were truncated",
        );
        let calls = fixture.calls();
        root.harness.require(
            calls.length() == 1 && calls[0].identity == BASE_VERSION && calls[0].args == ["check"],
            "unexpected duplex invocation list",
        );
    }

    test "removed manifest option is rejected before installing" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.absent(BASE_VERSION);
        let url = fixture.env["BAML_MANIFEST_BASE_URL"];
        fixture.env["BAML_MANIFEST_BASE_URL"] = "http://127.0.0.1:1";
        fixture.manage(
            candidate,
            ["toolchain", "--manifest-base-url", url, "install", BASE_VERSION],
            success = false,
            diagnostic = "--manifest-base-url",
        );
        root.harness.require(fixture.requests().length() == 0, "removed metadata option was accepted");
        fixture.env["BAML_MANIFEST_BASE_URL"] = url;
        fixture.manage(candidate, ["toolchain", "install", BASE_VERSION]);
        fixture.check(candidate, BASE_VERSION);
    }

    test "channel use ignores old manifest source" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(
            CHANNEL_STATE_FILE,
            `
                [channels.canary]
                active_version = "${BASE_VERSION}"
                resolved_at = "x"
                manifest_path = "x"
                manifest_base_url = "http://127.0.0.1:1"\n
            `,
        );
        fixture.channel("canary", LATEST_VERSION);
        fixture.absent(LATEST_VERSION);
        fixture.manage(candidate, ["toolchain", "use", "canary"]);
        fixture.check(candidate, LATEST_VERSION);
    }

    test "prerelease and build metadata are valid selectors" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        let release = "0.11.1-nightly.20261026.a+build.001";
        fixture.release(release, "valid");
        fixture.behavior(release, `${release}\n`);
        fixture.env["BAML_TOOLCHAIN"] = release;
        fixture.check(candidate, release);
    }

    test "insecure manifest environment is rejected" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        let insecure = "http://releases.invalid/manifest";
        let args = ["toolchain", "install", BASE_VERSION];
        fixture.env["BAML_MANIFEST_BASE_URL"] = insecure;
        let output = fixture.manage(candidate, args, success = false);
        root.harness.require(output.stderr.to_string().includes("HTTPS"), "insecure manifest source was not rejected");
        root.harness.require(fixture.requests().length() == 0, "invalid source contacted the fixture server");
    }

    test "removed manifest override is rejected" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        let insecure = "http://releases.invalid/manifest";
        let args = ["toolchain", "install", BASE_VERSION];
        fixture.manage(
            candidate,
            args.concat(["--manifest-base-url", insecure]),
            success = false,
            diagnostic = "--manifest-base-url",
        );
        root.harness.require(fixture.requests().length() == 0, "removed option used network");
    }

    test "root help lists wrapper commands without installing" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.env["BAML_TOOLCHAIN"] = "not-a-version";
        for (let args in [[], ["--help"], ["-h"], ["help"]]) {
            let result = fixture.manage(candidate, args);
            root.harness.require(
                result.stdout.to_string().includes("toolchain")
                    && result.stdout.to_string().includes("self update")
                    && result.stdout.to_string().includes("self-update"),
                "root help omitted wrapper commands",
            );
            root.harness.require(
                !result.stdout.to_string().includes("__flush-wrapper-telemetry"),
                "hidden helper leaked into help",
            );
        }
        root.harness.require(fixture.requests().length() == 0, "wrapper help downloaded a toolchain");
    }

    test "wrapper command help does not install" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.env["BAML_TOOLCHAIN"] = "not-a-version";
        for (
            let args in [
                ["help", "toolchain"],
                ["help", "toolchain", "status"],
                ["toolchain", "status", "--help"],
                ["toolchain", "help", "status"],
                ["help", "self-update"],
                ["self-update", "--help"],
                ["help", "self", "update"],
                ["self", "update", "--help"],
            ]
        ) {
            fixture.manage(candidate, args);
        }
        root.harness.require(fixture.requests().length() == 0, "wrapper help downloaded a toolchain");
    }

    test "all toolchain subcommand help bypasses an absent active installation" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.absent(BASE_VERSION);
        for (let command in ["use", "install", "update", "status", "list", "uninstall"]) {
            for (
                let args in [
                    ["toolchain", command, "--help"],
                    ["toolchain", command, "-h"],
                    ["help", "toolchain", command],
                ]
            ) {
                fixture.manage(candidate, args);
            }
        }
        root.harness.require(!fixture.requests(), "toolchain subcommand help tried to install the active CLI");
    }

    test "help after toolchain arguments changes nothing" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        // A newer canary release gives update something to advance.
        fixture.config("canary");
        fixture.channel("canary", NEXT_VERSION);
        // File contents also catch rewrites within one timestamp tick.
        let state = () -> string {
            baml.json.stringify(
                fixture.tree("baml").concat(
                    [USER_CONFIG_FILE, CHANNEL_STATE_FILE, PROJECT_MANIFEST_FILE].map((file) -> string {
                        fixture.read(file)
                    }),
                ),
            )
        };
        let before = state();
        for (let flag in ["--help", "-h"]) {
            for (
                let args in [
                    ["toolchain", "use", NEXT_VERSION, flag],
                    ["toolchain", "use", "--global", NEXT_VERSION, flag],
                    ["toolchain", "install", LATEST_VERSION, "--force", flag],
                    ["toolchain", "update", flag],
                    ["toolchain", "uninstall", NEXT_VERSION, flag],
                ]
            ) {
                let command = args.join(" ");
                let output = fixture.manage(candidate, args).stdout.to_string();
                root.harness.require(
                    output.includes(`Usage: baml toolchain ${args[1]}`),
                    `${command} did not print help: ${output}`,
                );
                root.harness.require(
                    state() == before,
                    `${command} changed BAML_HOME or the project`,
                );
                root.harness.require(!fixture.requests(), `${command} contacted the release server`);
            }
        }
    }

    test "telemetry helper bypasses invalid selection and emits no cli calls" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.env["BAML_TOOLCHAIN"] = "not-a-version";
        fixture.write(PROJECT_MANIFEST_FILE, "[invalid");
        fixture.write(USER_CONFIG_FILE, "[invalid");
        fixture.manage(candidate, ["__flush-wrapper-telemetry"]);
        root.harness.require(!fixture.requests(), "telemetry helper resolved a toolchain");
    }

    test "cli command help is forwarded" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.env["BAML_TOOLCHAIN"] = BASE_VERSION;
        for (let args in [["check", "--help"], ["help", "check"], ["help", "generate", "python"]]) {
            fixture.behavior(BASE_VERSION, "CLI help\n", args = args);
            fixture.check(candidate, BASE_VERSION, args = args, output = "CLI help\n");
        }
        root.harness.require(fixture.requests().length() == 0, "wrapper help downloaded a toolchain");
    }

    test "language cli commands and unknown commands are forwarded" {
        let fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.absent(BASE_VERSION);
        for (
            let args in [
                ["update"],
                ["upgrade"],
                ["future-command", "--flag"],
                ["pack", "--unknown"],
                ["run", "main", "--", "--project-dir", "target"],
                ["cloud", "recordings", "query", "--project", "cloud/name"],
            ]
        ) {
            fixture.behavior(BASE_VERSION, "forwarded\n", args = args);
            fixture.check(candidate, BASE_VERSION, args = args, output = "forwarded\n");
        }
        root.harness.require(fixture.requests().length() > 0, "pass-through did not auto-install");
    }
}
