class RetryError {
    message: string,
    attempts: int,
}

class AttemptOutcome {
    value: string,
    attempts: int,
}

class TransientFailure {
    reason: string,
}

//rust:async
rust function retry_with_backoff(
    max_attempts: int,
    delay_ms: int,
    op: () -> string throws unknown,
) -> AttemptOutcome throws RetryError

//rust:async
rust function collect_steps(limit: int, next_step: () -> string) -> string[]

//rust:allow_object_writes
rust function append_tags(xs: string[], prefix: string, count: int) -> null

function main() -> string {
    let tries = 0;
    let outcome = retry_with_backoff(4, 1, () -> {
        tries = tries + 1;
        if (tries < 3) {
            throw TransientFailure {
                reason: "not ready yet",
            };
        }
        "ready-on-try-" + tries.to_string()
    }) catch (e) {
        RetryError => {
            return "failed after " + e.attempts.to_string() + ": " + e.message;
        },
    };

    let tags: string[] = ["seed"];
    append_tags(tags, "tag", 2);

    outcome.value
        + " attempts="
        + outcome.attempts.to_string()
        + " tags="
        + tags.length().to_string()
}

test "pkg_callbacks drives BAML closures back-and-forth and mutates GC arrays" {
    // 1. Retry a flaky BAML closure (throws twice, succeeds on attempt 3)
    let tries = 0;
    let outcome = retry_with_backoff(5, 1, () -> {
        tries = tries + 1;
        if (tries < 3) {
            throw TransientFailure {
                reason: "transient-" + tries.to_string(),
            };
        }
        "ok-after-" + tries.to_string()
    }) catch (e) {
        _ => {
            assert.is_true(false);
            return;
        },
    };
    assert.equal(outcome.value, "ok-after-3");
    assert.equal(outcome.attempts, 3);

    // 2. Exhaust retries -> Rust throws typed RetryError back to BAML
    let saw_exhausted = false;
    let _ = retry_with_backoff(2, 1, () -> {
        throw TransientFailure {
            reason: "always-fails",
        };
    }) catch (e) {
        RetryError => {
            saw_exhausted = e.attempts == 2;
            outcome
        },
    };
    assert.is_true(saw_exhausted);

    // 3. Stateful BAML step generator pulled repeatedly by Rust
    let i = 0;
    let collected = collect_steps(10, () -> {
        i = i + 1;
        if (i > 3) {
            return "";
        }
        "step-" + i.to_string()
    });
    assert.equal(collected.length(), 3);
    assert.equal(collected[0], "step-1");
    assert.equal(collected[2], "step-3");

    // 4. Direct in-place GC array mutation via //rust:allow_object_writes
    let tags: string[] = ["init"];
    append_tags(tags, "gen", 3);
    assert.equal(tags.length(), 4);
    assert.equal(tags[0], "init");
    assert.equal(tags[1], "gen-0");
    assert.equal(tags[3], "gen-2");
}
