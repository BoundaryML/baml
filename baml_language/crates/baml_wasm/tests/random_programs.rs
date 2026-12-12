//! Differential tests: random programs run through the emitter in Node
//! against the mock runtime, compared with a reference interpreter.

// Test IR builders use short local names, and the random-program code casts
// small bounded test values between integer types.
#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

mod common;

use common::{
    CallSpec, Case,
    randprog::{GenOpts, Interp, Program, generate, lower},
    run_cases,
};

const INPUTS: [i64; 4] = [0, 1, 7, -12];

/// Runs each program's `main` on `INPUTS` and compares result, exception,
/// and trace with the interpreter.
fn check(programs: &[(u64, Program)], stress: &[bool]) -> usize {
    let mut cases = Vec::new();
    let mut expected = Vec::new();
    for (seed, p) in programs {
        let mut exp = Vec::new();
        let mut ok = true;
        for &n in &INPUTS {
            let mut it = Interp {
                p,
                trace: Vec::new(),
                steps: 0,
                budget: 20_000,
            };
            match it.run(0, n) {
                Ok(r) => exp.push((r, it.trace)),
                Err(_) => ok = false,
            }
        }
        if !ok {
            continue;
        }
        let module = lower(p);
        assert_eq!(
            lower(p).bytes,
            module.bytes,
            "seed {seed}: output is not deterministic"
        );
        for &gc_stress in stress {
            cases.push(Case {
                module: module.clone(),
                gc_stress,
                calls: INPUTS
                    .iter()
                    .map(|&n| CallSpec::i64("main", &[n]))
                    .collect(),
            });
            expected.push((*seed, gc_stress, exp.clone()));
        }
    }
    let outcomes = run_cases(&cases);
    for ((seed, stress, exp), outs) in expected.iter().zip(&outcomes) {
        for ((n, (want, want_trace)), got) in INPUTS.iter().zip(exp).zip(outs) {
            let got = got
                .as_ref()
                .unwrap_or_else(|e| panic!("seed {seed} (stress {stress}) main({n}) failed: {e}"));
            match want {
                Ok(v) => {
                    assert_eq!(
                        got.exception, None,
                        "seed {seed} (stress {stress}) main({n})"
                    );
                    assert_eq!(
                        got.results,
                        [v.to_string()],
                        "seed {seed} (stress {stress}) main({n})"
                    );
                }
                Err(c) => assert_eq!(
                    got.exception.as_deref(),
                    Some(c.to_string().as_str()),
                    "seed {seed} (stress {stress}) main({n})"
                ),
            }
            assert_eq!(
                &got.trace, want_trace,
                "seed {seed} (stress {stress}) main({n}) trace"
            );
        }
    }
    cases.len()
}

/// Random CFGs without safepoints (reducible and irreducible, loops,
/// switches, several returns) check the structurer.
#[test]
fn random_cfgs_match_interpreter() {
    let opts = GenOpts {
        safepoints: false,
        funcs: 1,
        max_blocks: 24,
        max_stmts: 3,
        fuel: 40,
    };
    let programs: Vec<(u64, Program)> = (0..400).map(|s| (s, generate(s, opts))).collect();
    let run = check(&programs, &[false]);
    assert!(run >= 390, "only {run} programs ran");
}

/// Random programs with calls, suspensions, allocations, exceptions, and
/// tail calls, with and without a collection at every allocation.
#[test]
fn random_programs_match_interpreter() {
    let opts = GenOpts {
        safepoints: true,
        funcs: 4,
        max_blocks: 6,
        max_stmts: 4,
        fuel: 8,
    };
    let programs: Vec<(u64, Program)> = (1000..1250).map(|s| (s, generate(s, opts))).collect();
    let run = check(&programs, &[false, true]);
    assert!(run >= 400, "only {run} cases ran");
}
