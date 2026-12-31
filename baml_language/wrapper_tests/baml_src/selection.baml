testset "toolchain selection" {
    own candidate = root.harness.Candidate.from_environment();

    test "missing home environment keeps parent project discovery" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        own environment: map<string, string> = {};
        for (own key in fixture.env.keys()) {
            if (key != "HOME" && key != "USERPROFILE") {
                environment[key] = fixture.env[key];
            }
        }
        fixture.env = environment;
        fixture.project(NEXT_VERSION);
        fixture.cwd = `${fixture.root}/project/nested/deep`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "global version is used without project selection" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.check_installed_selection(candidate, BASE_VERSION);
    }

    test "global canary uses its recorded version" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.config("canary");

        fixture.check_installed_selection(candidate, BASE_VERSION);
    }

    test "global nightly uses its recorded version" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.config("nightly");

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "global selector is trimmed before validation" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.config(" \tcanary\n");

        fixture.check_installed_selection(candidate, BASE_VERSION);
    }

    test "project version overrides global default" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "environment version overrides project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.env["BAML_TOOLCHAIN"] = NEXT_VERSION;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "environment channel overrides project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.env["BAML_TOOLCHAIN"] = "nightly";

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "environment path overrides project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.env["BAML_TOOLCHAIN"] = `${fixture.root}/project/build/baml-cli${fixture.suffix}`;

        fixture.check_installed_selection(candidate, PROJECT_TOOLCHAIN_IDENTITY);
    }

    test "empty environment falls back to project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);
        fixture.env["BAML_TOOLCHAIN"] = "";

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "whitespace environment falls back to project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);
        fixture.env["BAML_TOOLCHAIN"] = " \t ";

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "environment selector is trimmed" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);
        fixture.env["BAML_TOOLCHAIN"] = ` ${NEXT_VERSION} \n`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "project is discovered from nested directory" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);
        fixture.cwd = `${fixture.root}/project/nested/deep`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "closest project selector wins" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "project/nested/deep/baml.toml",
            `
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        fixture.cwd = `${fixture.root}/project/nested/deep`;
        fixture.config(LATEST_VERSION);

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "unpinned closest project uses global default" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "project/nested/deep/baml.toml",
            `
                [package]
                name = "nearest"\n
            `,
        );
        fixture.cwd = `${fixture.root}/project/nested/deep`;
        fixture.config(NEXT_VERSION);

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "workspace version applies inside its packages" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.workspace(NEXT_VERSION);
        fixture.write(
            "project/desk/packages/auth/baml.toml",
            `
                [package]
                name = "auth"\n
            `,
        );
        fixture.cwd = `${fixture.root}/project/desk/packages/auth`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "workspace version applies at its top" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.workspace(NEXT_VERSION);
        fixture.cwd = `${fixture.root}/project/desk`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "unpinned workspace ignores a project above it" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.desk();
        fixture.config(NEXT_VERSION);
        fixture.cwd = `${fixture.root}/project/desk`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "package version overrides its workspace" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.workspace(BASE_VERSION);
        fixture.write(
            "project/desk/packages/auth/baml.toml",
            `
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        fixture.cwd = `${fixture.root}/project/desk/packages/auth`;

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "absent global default falls back to canary" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.config("canary");

        fixture.write(
            USER_CONFIG_FILE,
            `
                [update]
                auto_check = false\n
            `,
        );
        fixture.check_installed_selection(candidate, BASE_VERSION);
    }

    test "malformed project syntax rejects launch" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(PROJECT_MANIFEST_FILE, "[invalid");
        fixture.failed_check(candidate, diagnostic = "baml.toml");
        root.harness.require(fixture.requests().length() == 0, "invalid project used network");
    }

    test "malformed project selector rejects launch" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(
            PROJECT_MANIFEST_FILE,
            `
                [toolchain]
                version = 42\n
            `,
        );
        fixture.failed_check(candidate, diagnostic = "baml.toml");
        root.harness.require(fixture.requests().length() == 0, "invalid project used network");
    }

    test "version takes priority over other selectors" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(
            PROJECT_MANIFEST_FILE,
            `
                [toolchain]
                version = "${BASE_VERSION}"
                channel = "nightly"
                path = "./build/baml-cli"\n
            `,
        );
        fixture.check_installed_selection(candidate, BASE_VERSION);
    }

    test "unused project selectors are not validated" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(
            PROJECT_MANIFEST_FILE,
            `
                [toolchain]
                version = "${BASE_VERSION}"
                channel = 42
                path = false\n
            `,
        );
        fixture.check_installed_selection(candidate, BASE_VERSION);
    }

    test "environment bypasses malformed project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(PROJECT_MANIFEST_FILE, "[invalid");
        fixture.env["BAML_TOOLCHAIN"] = NEXT_VERSION;
        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "selection is rediscovered after changing directory" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.check(candidate, BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        fixture.cwd = `${fixture.root}/outside`;
        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "unpinned closest project uses default canary" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "project/nested/deep/baml.toml",
            `
                [package]
                name = "nearest"\n
            `,
        );
        fixture.cwd = `${fixture.root}/project/nested/deep`;
        fixture.write(
            USER_CONFIG_FILE,
            `
                [update]
                auto_check = false\n
            `,
        );
        fixture.write(
            CHANNEL_STATE_FILE,
            `
                [channels.canary]
                active_version = "${NEXT_VERSION}"
                resolved_at = "x"
                manifest_path = "x"\n
            `,
        );

        fixture.check_installed_selection(candidate, NEXT_VERSION);
    }

    test "project prefix selects another project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["--project-dir", "../outside", "check"];

        fixture.behavior(NEXT_VERSION, `${NEXT_VERSION}\n`, args = args);
        fixture.check(candidate, NEXT_VERSION, args = args);
    }

    test "a project option given before and after the command takes the later one" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["--project-dir", ".", "check", "--project-dir", "../outside"];

        fixture.behavior(NEXT_VERSION, `${NEXT_VERSION}\n`, args = args);
        fixture.check(candidate, NEXT_VERSION, args = args);
    }

    test "a project option given twice in one place is a usage error" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        for (
            own args in [
                ["--project-dir", ".", "--project-dir", ".", "check"],
                ["toolchain", "list", "--project-dir", ".", "--project-dir", "."],
            ]
        ) {
            own result = fixture.run(candidate, args);
            root.harness.require(
                result.exit_code == 2 && result.stderr.to_string().includes("--project-dir"),
                `${args.join(" ")} exited ${result.exit_code}: ${result.stderr.to_string()}`,
            );
        }
        root.harness.require(fixture.calls().length() == 0, "a rejected invocation launched the CLI");
    }

    test "inline project option selects another project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["check", "--project-dir=../outside"];

        fixture.behavior(NEXT_VERSION, `${NEXT_VERSION}\n`, args = args);
        fixture.check(candidate, NEXT_VERSION, args = args);
    }

    test "removed directory flag is forwarded without changing the selected project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["--directory", "../outside", "check"];

        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
    }

    test "environment overrides explicit project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["--project-dir", "../outside", "check"];
        fixture.env["BAML_TOOLCHAIN"] = BASE_VERSION;

        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
    }

    test "project option after separator is forwarded" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["run", "main", "--", "--project-dir", "../outside"];

        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
    }

    test "query project argument does not select local project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["cloud", "recordings", "query", "--project", "org/cloud-project"];
        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
    }

    test "filesystem project before query is independent of its cloud project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write("outside/baml.toml", `[toolchain]\nversion = "${NEXT_VERSION}"\n`);
        own args = ["--project-dir", "../outside", "cloud", "recordings", "query", "--project", "org/cloud-project"];
        fixture.behavior(NEXT_VERSION, `${NEXT_VERSION}\n`, args = args);
        fixture.check(candidate, NEXT_VERSION, args = args);
        root.harness.require(!fixture.requests(), "installed query selection used the network");
    }

    test "project option is independent of forwarded directory" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );

        own args = ["--directory=../outside", "--project-dir=../project", "check"];
        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
    }

    test "use updates the explicit project" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        own args = ["--project-dir", "../outside", "check"];

        fixture.manage(candidate, ["--project-dir", "../outside", "toolchain", "use", LATEST_VERSION]);
        root.harness.require(fixture.read(PROJECT_MANIFEST_FILE).includes(BASE_VERSION), "use changed cwd project");
        fixture.behavior(LATEST_VERSION, `${LATEST_VERSION}\n`, args = args);
        fixture.check(candidate, LATEST_VERSION, args = args);
    }

    test "query project is forwarded after global options" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );

        own args = ["--output-preset", "agent", "cloud", "recordings", "query", "--project", "org/cloud-project"];
        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
    }

    test "removed directory flag does not rebase an environment path" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(BASE_VERSION);
        fixture.write(
            "outside/baml.toml",
            `
                [package]
                name = "outside"
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );

        own args = ["--directory", "../outside", "check"];
        fixture.env["BAML_TOOLCHAIN"] = "./build/baml-cli";
        fixture.behavior(PROJECT_TOOLCHAIN_IDENTITY, `${PROJECT_TOOLCHAIN_IDENTITY}\n`, args = args);
        fixture.check(candidate, PROJECT_TOOLCHAIN_IDENTITY, args = args);
    }

    test "project search stops at home directory" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.write(
            "baml.toml",
            `
                [toolchain]
                version = "${NEXT_VERSION}"\n
            `,
        );
        fixture.cwd = `${fixture.root}/home/nested/deep`;
        baml.fs.mkdir(fixture.cwd, baml.fs.MkdirOptions { recursive: true });
        if (fixture.windows) {
            fixture.env["HOME"] = `${fixture.root}/home`.replace_all("/", "\\");
            fixture.env["USERPROFILE"] = fixture.env["HOME"];
        }
        fixture.check(candidate, BASE_VERSION);
        own before = fixture.read("baml.toml");
        fixture.manage(candidate, ["toolchain", "use", NEXT_VERSION], success = false);
        root.harness.require(fixture.read("baml.toml") == before, "use crossed the home-directory boundary");
        root.harness.require(fixture.requests().length() == 0, "home boundary check used network");
    }

    test "explicit unpinned project uses global default" {
        own fixture = root.harness.Fixture.start();
        defer { fixture.close(); }
        fixture.project(NEXT_VERSION);
        fixture.write("outside/baml.toml", `[package]\nname = "outside"\n`);
        own args = ["--project-dir", "../outside", "check"];
        fixture.behavior(BASE_VERSION, `${BASE_VERSION}\n`, args = args);
        fixture.check(candidate, BASE_VERSION, args = args);
        root.harness.require(!fixture.requests(), "installed explicit project used the network");
    }
}
