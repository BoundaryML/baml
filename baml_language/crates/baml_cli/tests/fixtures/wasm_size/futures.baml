// The program of `e2e_concurrency_future_combinators` in
// crates/baml_tests/tests/cranelift_e2e.rs (entry point `main_test`).
class MyErr {
    label: string,
}

function main_test() -> string throws never {
    // 1. Future.all
    let all_vals = await baml.future.all([
        spawn { 10 },
        spawn { 20 },
        spawn { 30 },
    ]);
    let all_sum = all_vals[0] + all_vals[1] + all_vals[2];

    // 2. Future.all_settled (mix of success, typed error, and cancellation)
    let tok = baml.spawn.CancelToken.new();
    let f_s: baml.future.Future<int, MyErr> = spawn { 7 };
    let f_e: baml.future.Future<int, MyErr> = spawn {
        throw MyErr { label: "bad" };
        0
    };
    let f_c: baml.future.Future<int, MyErr> = spawn with tok {
        baml.sys.sleep(baml.time.Duration.from_seconds(5));
        99
    };
    let _ = tok.cancel();
    let settled = await baml.future.all_settled([f_s, f_e, f_c]);
    let settled_tags: string[] = [];
    for (let item in settled) {
        let tag = match (item) {
            let s: baml.future.Success<int> => `S:${s.value}`,
            let f: baml.future.Failure<MyErr> => `F:${f.error.label}`,
            let p: baml.future.Panicked => "P",
        };
        settled_tags.push(tag);
    }

    // 3. Future.race (fast winner beats slow sleeper)
    let r = await baml.future.race([
        spawn {
            baml.sys.sleep(baml.time.Duration.from_seconds(5));
            "slow"
        },
        spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
            "fast"
        },
    ]);

    // 4. Future.any (skips fast error and returns first success)
    let any_ok = (await baml.future.any([
        spawn {
            throw MyErr { label: "e1" };
            0
        },
        spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
            55
        },
    ])) catch (e) {
        let af: baml.future.AllFailed<MyErr> => -1,
    };

    // 5. Future.any when ALL fail -> AllFailed in input order
    let any_all_err = (await baml.future.any([
        spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
            throw MyErr { label: "first" };
            0
        },
        spawn {
            throw MyErr { label: "second" };
            0
        },
    ])) catch (e) {
        let af: baml.future.AllFailed<MyErr> => {
            `${af.errors[0].label},${af.errors[1].label}`
        },
    };

    // 6. Future.with_timeout (fast completes, slow times out with baml.errors.Timeout)
    let wt_ok = baml.future.with_timeout(baml.time.Duration.from_seconds(2), () -> {
        "in_time"
    }) catch (e) {
        let t: baml.errors.Timeout => "timed_out",
    };

    let wt_to = baml.future.with_timeout(baml.time.Duration.from_milliseconds(15), () -> {
        baml.sys.sleep(baml.time.Duration.from_seconds(5));
        "never"
    }) catch (e) {
        let t: baml.errors.Timeout => `timeout:${t.timeout_type}`,
    };

    `${all_sum}|${settled_tags.join(",")}|${r}|${any_ok}|${any_all_err}|${wt_ok}|${wt_to}`
}
