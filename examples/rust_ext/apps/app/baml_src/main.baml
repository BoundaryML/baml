class ArtifactReport {
    artifact: string,
    version: string,
    is_prerelease: bool,
    matches_policy: bool,
    fingerprint: string,
}

class PublishTransient {
    attempt: int,
}

class PipelineSummary {
    report: ArtifactReport,
    stored_bytes: int,
    echoed: string,
    publish_attempts: int,
    steps: string[],
    tags: string[],
}

function inspect_release(
    artifact: string,
    version: string,
    allowed_range: string = ">=2.1.0-0, <3.0.0",
) -> ArtifactReport {
    let name_pat = pkg_regex.Pattern.compile("^[a-z][a-z0-9_-]*$") catch (e) {
        pkg_regex.PatternError => {
            return ArtifactReport {
                artifact: artifact,
                version: version,
                is_prerelease: false,
                matches_policy: false,
                fingerprint: "pattern-error:" + e.message,
            };
        },
    };

    let name_ok = name_pat.is_match(artifact);

    let info = pkg_semver.parse_version(version) catch (e) {
        pkg_semver.SemverError => {
            return ArtifactReport {
                artifact: artifact,
                version: version,
                is_prerelease: false,
                matches_policy: false,
                fingerprint: "semver-error:" + e.message,
            };
        },
    };

    let range_ok = pkg_semver.satisfies(version, allowed_range) catch (e) {
        pkg_semver.SemverError => false,
    };

    let rel = pkg_semver.ReleaseTag { tag: version };
    let is_pre = rel.is_prerelease() catch (e) {
        pkg_semver.SemverError => false,
    };

    let normalized =
        info.major.to_string() + "." + info.minor.to_string() + "." + info.patch.to_string();
    let fingerprint = pkg_hash.sha256_short(artifact + "@" + version, prefix_len = 12);

    ArtifactReport {
        artifact: artifact,
        version: normalized,
        is_prerelease: is_pre,
        matches_policy: name_ok && range_ok,
        fingerprint: fingerprint,
    }
}

// Exercises all 5 Rust-backed BAML packages together, including bidirectional
// BAML -> Rust (pkg_callbacks) -> BAML closure -> Rust (pkg_io + pkg_hash + pkg_regex + pkg_semver)
// -> BAML round-trips.
function run_pipeline(
    artifact: string,
    version: string,
    allowed_range: string = ">=2.1.0-0, <3.0.0",
) -> PipelineSummary {
    let report = inspect_release(artifact, version, allowed_range = allowed_range);

    let store = pkg_io.FileStore.open_temp("baml-app-store") catch (e) {
        pkg_io.IoError => {
            return PipelineSummary {
                report: report,
                stored_bytes: 0,
                echoed: "store-error:" + e.message,
                publish_attempts: 0,
                steps: [],
                tags: [],
            };
        },
    };

    let server = pkg_io.EchoServer.start("registry") catch (e) {
        pkg_io.IoError => {
            return PipelineSummary {
                report: report,
                stored_bytes: 0,
                echoed: "server-error:" + e.message,
                publish_attempts: 0,
                steps: [],
                tags: [],
            };
        },
    };

    // Ping-pong: BAML calls Rust (`pkg_callbacks.retry_with_backoff`), which
    // repeatedly calls back into this BAML closure; on attempt 1 BAML throws
    // back into Rust (Rust catches + sleeps + retries); on attempt 2 BAML
    // writes JSON to disk via `pkg_io.FileStore`, reads it back, and echoes
    // the checksummed record over a real TCP socket via `pkg_io.EchoServer`.
    let attempt_num = 0;
    let stored_bytes = 0;
    let publish = pkg_callbacks.retry_with_backoff(4, 1, () -> {
        attempt_num = attempt_num + 1;
        if (attempt_num == 1) {
            throw PublishTransient {
                attempt: attempt_num,
            };
        }

        let record = pkg_io.KvRecord {
            key: "latest",
            value: report.artifact + "@" + report.version,
            checksum: report.fingerprint,
        };
        stored_bytes = store.write_record(record) catch (e) {
            pkg_io.IoError => 0,
        };
        let persisted = store.read_record("latest") catch (e) {
            pkg_io.IoError => record,
        };
        let wire_hash =
            pkg_hash.sha256_short(persisted.value + "#" + persisted.checksum, prefix_len = 8);
        server.roundtrip(persisted.value + ":" + wire_hash) catch (e) {
            pkg_io.IoError => "tcp-error:" + e.message,
        }
    }) catch (e) {
        pkg_callbacks.RetryError => pkg_callbacks.AttemptOutcome {
            value: "retry-failed:" + e.message,
            attempts: e.attempts,
        },
    };

    // Pull-based BAML <-> Rust callback stream: Rust calls BAML until "" is returned,
    // and each BAML step invokes `pkg_hash.sha256_short` in Rust.
    let step_idx = 0;
    let steps = pkg_callbacks.collect_steps(10, () -> {
        step_idx = step_idx + 1;
        if (step_idx > 3) {
            return "";
        }
        let h = pkg_hash.sha256_short(artifact + ":" + step_idx.to_string(), prefix_len = 6);
        "s" + step_idx.to_string() + ":" + h
    });

    // Direct //rust:allow_object_writes in-place mutation of a BAML array on the GC heap
    let tags: string[] = [report.artifact];
    pkg_callbacks.append_tags(tags, "stage", 2);

    PipelineSummary {
        report: report,
        stored_bytes: stored_bytes,
        echoed: publish.value,
        publish_attempts: publish.attempts,
        steps: steps,
        tags: tags,
    }
}

function main(artifact: string = "baml-runtime", version: string = "2.1.0-rc.1") -> string {
    let s = run_pipeline(artifact, version);
    let pre_s = if (s.report.is_prerelease) {
        "true"
    } else {
        "false"
    };
    let ok_s = if (s.report.matches_policy) {
        "true"
    } else {
        "false"
    };
    s.report.artifact
        + "@"
        + s.report.version
        + " pre="
        + pre_s
        + " ok="
        + ok_s
        + " sha="
        + s.report.fingerprint
        + " bytes="
        + s.stored_bytes.to_string()
        + " tries="
        + s.publish_attempts.to_string()
        + " echo="
        + s.echoed
        + " steps="
        + s.steps.length().to_string()
        + " tags="
        + s.tags.length().to_string()
}

test "app composes all 5 Rust-backed packages with I/O and BAML <-> Rust callbacks" {
    let s = run_pipeline(
        "baml-runtime",
        "2.1.0-rc.1",
        allowed_range = ">=2.1.0-0, <3.0.0",
    );
    assert.equal(s.report.artifact, "baml-runtime");
    assert.equal(s.report.version, "2.1.0");
    assert.is_true(s.report.is_prerelease);
    assert.is_true(s.report.matches_policy);
    assert.equal(
        s.report.fingerprint,
        pkg_hash.sha256_short("baml-runtime@2.1.0-rc.1", prefix_len = 12),
    );
    assert.is_true(s.stored_bytes > 0);
    assert.equal(s.publish_attempts, 2);

    let expected_wire_hash =
        pkg_hash.sha256_short("baml-runtime@2.1.0#" + s.report.fingerprint, prefix_len = 8);
    assert.equal(
        s.echoed,
        "registry:baml-runtime@2.1.0:" + expected_wire_hash,
    );

    assert.equal(s.steps.length(), 3);
    assert.equal(
        s.steps[0],
        "s1:" + pkg_hash.sha256_short("baml-runtime:1", prefix_len = 6),
    );

    assert.equal(s.tags.length(), 3);
    assert.equal(s.tags[0], "baml-runtime");
    assert.equal(s.tags[1], "stage-0");
    assert.equal(s.tags[2], "stage-1");

    let bad = inspect_release("INVALID NAME!", "2.1.0", allowed_range = ">=2.0.0, <3.0.0");
    assert.is_true(!bad.matches_policy);
    assert.equal(pkg_regex.parse_token("2026"), 2026);
}
