function wrapper_warning(candidate: root.harness.Candidate) -> string {
    let instructions = if (candidate.self_update) {
        "Update it with baml self update."
    } else if ((baml.env.get("OS") ?? "") == "Windows_NT") {
        "Update BAML with your package manager (WinGet: winget upgrade --id BoundaryML.BAML)."
    } else if (baml.sys.host_target().includes("apple")) {
        "Update BAML with your package manager (Homebrew: brew upgrade baml)."
    } else {
        "Update BAML with your package manager (Arch Linux: sudo pacman -Syu baml)."
    };
    `warning: BAML wrapper ${candidate.version ?? "0.4.0"} is outdated (9.9.9 available). ${instructions}\n`
}

testset "wrapper update checks" {
    let candidate = root.harness.Candidate.from_environment();

    test "pinned toolchain checks wrapper by default and throttles requests" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project(BASE_VERSION);
        // An omitted setting enables passive refresh, just like toolchain channels.
        fixture.write(USER_CONFIG_FILE, "");
        fixture.wrapper_archive();
        let state = fixture.read(CHANNEL_STATE_FILE);
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests() == ["/wrapper.json"],
            "wrapper check downloaded artifacts or queried a toolchain channel",
        );
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests() == ["/wrapper.json"],
            "wrapper refresh was not throttled",
        );
        root.harness.require(
            fixture.read(CHANNEL_STATE_FILE) == state,
            "wrapper notification advanced the toolchain",
        );
    }

    test "local toolchain still receives wrapper notices" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project("./build/baml-cli", key = "path");
        fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
        fixture.wrapper_archive();
        fixture.check(
            candidate,
            PROJECT_TOOLCHAIN_IDENTITY,
            expected_stderr = wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests() == ["/wrapper.json"],
            "local toolchain queried channel metadata",
        );
    }

    test "disabled refresh preserves cached wrapper notice" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project(BASE_VERSION);
        fixture.wrapper_archive();
        fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = false\n");
        fixture.write("server/wrapper.json.status", "500");
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests() == ["/wrapper.json"],
            "disabled refresh used the network",
        );
    }

    test "disabled refresh without cache uses no network" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project(BASE_VERSION);
        fixture.wrapper_archive();
        fixture.check(candidate, BASE_VERSION, expected_stderr = "");
        root.harness.require(
            !fixture.requests(),
            "disabled wrapper refresh used the network",
        );
    }

    test "current older and build-equivalent wrapper releases do not warn" {
        for (
            let version in [
                candidate.version ?? "0.4.0",
                "0.0.0",
                `${candidate.version ?? "0.4.0"}+build.123`,
            ]
        ) {
            let fixture = root.harness.Fixture.start();
            defer {
                fixture.close();
            }
            fixture.project(BASE_VERSION);
            fixture.wrapper_archive(version = version);
            fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
            fixture.check(candidate, BASE_VERSION, expected_stderr = "");
            root.harness.require(
                fixture.requests() == ["/wrapper.json"],
                "wrapper metadata was not refreshed",
            );
        }
    }

    test "failed and malformed refreshes preserve child output and exit status" {
        for (let mode in ["http", "json", "schema", "version"]) {
            let fixture = root.harness.Fixture.start();
            defer {
                fixture.close();
            }
            fixture.project(BASE_VERSION);
            fixture.wrapper_archive();
            fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
            match (mode) {
                "http" => fixture.write("server/wrapper.json.status", "500"),
                "json" => fixture.write("server/wrapper.json", "not JSON"),
                "schema" => fixture.write(
                    "server/wrapper.json",
                    fixture
                        .read("server/wrapper.json")
                        .replace_all("\"schema\": 1", "\"schema\": 99"),
                ),
                _ => fixture.write(
                    "server/wrapper.json",
                    fixture
                        .read("server/wrapper.json")
                        .replace_all("9.9.9", "invalid"),
                ),
            };
            fixture.behavior(
                BASE_VERSION,
                "child output\n",
                code = 23,
                stderr = "child error\n",
            );
            fixture.check(
                candidate,
                BASE_VERSION,
                output = "child output\n",
                code = 23,
                expected_stderr = "child error\n",
            );
            fixture.check(
                candidate,
                BASE_VERSION,
                output = "child output\n",
                code = 23,
                expected_stderr = "child error\n",
            );
            root.harness.require(
                fixture.requests() == ["/wrapper.json"],
                "failed wrapper refresh was not throttled",
            );
            root.harness.require(
                !baml.fs.exists(`${fixture.manifest_cache()}/wrapper.json`),
                "invalid wrapper metadata entered cache",
            );
        }
    }

    test "expired refresh retains valid cache after malformed response" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project(BASE_VERSION);
        fixture.wrapper_archive();
        fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        let cache = fixture.manifest_cache();
        let original = baml.fs.read(`${cache}/wrapper.json`);
        baml.fs.write(`${cache}/wrapper.last-check`, "0");
        fixture.write("server/wrapper.json", "invalid response");
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests().length() == 2,
            "expired refresh did not retry exactly once",
        );
        root.harness.require(
            baml.fs.read(`${cache}/wrapper.json`) == original,
            "failed refresh replaced valid cache",
        );
    }

    test "corrupt wrapper cache fails open" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project(BASE_VERSION);
        baml.fs.mkdir(fixture.manifest_cache(), baml.fs.MkdirOptions {
            recursive: true,
        });
        baml.fs.write(`${fixture.manifest_cache()}/wrapper.json`, "invalid cache");
        fixture.check(candidate, BASE_VERSION, expected_stderr = "");
        root.harness.require(
            !fixture.requests(),
            "disabled refresh fetched corrupt cache",
        );
    }

    test "wrapper cache is isolated by manifest source" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project(BASE_VERSION);
        fixture.wrapper_archive();
        fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = wrapper_warning(candidate),
        );
        fixture.env["BAML_MANIFEST_BASE_URL"] += "/other";
        fixture.check(candidate, BASE_VERSION, expected_stderr = "");
        root.harness.require(
            fixture.requests() == ["/wrapper.json", "/other/wrapper.json"],
            "manifest source reused a previous source's cache or throttle",
        );
    }

    test "toolchain and wrapper notices each appear once" {
        let fixture = root.harness.Fixture.start();
        defer {
            fixture.close();
        }
        fixture.project("canary", key = "channel");
        fixture.channel("canary", NEXT_VERSION);
        fixture.wrapper_archive();
        fixture.write(USER_CONFIG_FILE, "[update]\nauto_check = true\n");
        let warning = "warning: Your version of baml for toolchain: canary is outdated. Update it with baml toolchain update.\n";
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = warning + wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests().sort() == ["/canary.json", "/wrapper.json"],
            "refreshes were not independent",
        );
        fixture.check(
            candidate,
            BASE_VERSION,
            expected_stderr = warning + wrapper_warning(candidate),
        );
        root.harness.require(
            fixture.requests().length() == 2,
            "cached checks repeated network requests",
        );
    }
}
