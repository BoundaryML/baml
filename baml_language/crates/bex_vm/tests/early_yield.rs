#![cfg(not(target_arch = "wasm32"))]

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use baml_test_support::compile_source;
use bex_vm::{BexVm, VmExecState};

const LOOP_ITERATIONS: i64 = 10_000;
const TEST_YIELD_INTERVAL: u64 = 1 << 10;
const SPIN_FUNCTION: &str = "user.spin";
const MAX_EXEC_CALLS: usize = 32;

fn spin_source() -> String {
    format!(
        r#"
        function spin() -> int {{
            let i = 0;
            while (i < {LOOP_ITERATIONS}) {{
                i += 1;
            }}
            i
        }}
        "#
    )
}

fn make_vm(park_requested: Arc<AtomicBool>) -> BexVm {
    let program = compile_source(&spin_source());
    let function_index = program
        .rendered_callables()
        .get(SPIN_FUNCTION)
        .unwrap_or_else(|| panic!("function {SPIN_FUNCTION} not found in compiled program"))
        .object
        .raw();
    let mut vm = BexVm::from_program(program, Arc::clone(&park_requested)).expect("from_program");
    vm.early_yield =
        bex_vm_types::EarlyYieldCheck::with_interval(park_requested, TEST_YIELD_INTERVAL);
    let function_ptr = vm.heap.compile_time_ptr(function_index);
    vm.set_entry_point(function_ptr, &[]);
    vm
}

#[test]
fn flag_unset_completes_without_early_yield() {
    let flag = Arc::new(AtomicBool::new(false));
    let mut vm = make_vm(Arc::clone(&flag));

    let state = vm.exec().expect("exec");
    match state {
        VmExecState::Complete(v) if v.as_int().is_some() => {
            assert_eq!(v.as_int().unwrap(), LOOP_ITERATIONS);
        }
        other => panic!("expected Complete(Int({LOOP_ITERATIONS})), got {other:?}"),
    }
}

#[test]
fn flag_set_before_run_emits_early_yield() {
    let flag = Arc::new(AtomicBool::new(true));
    let mut vm = make_vm(Arc::clone(&flag));

    let state = vm.exec().expect("exec");
    assert!(
        matches!(state, VmExecState::EarlyYield),
        "expected EarlyYield on first exec() with flag set, got {state:?}"
    );
}

#[test]
fn yield_then_resume_completes() {
    let flag = Arc::new(AtomicBool::new(true));
    let mut vm = make_vm(Arc::clone(&flag));

    let first = vm.exec().expect("first exec");
    assert!(
        matches!(first, VmExecState::EarlyYield),
        "expected EarlyYield on first exec, got {first:?}"
    );

    flag.store(false, Ordering::Release);

    for _ in 0..MAX_EXEC_CALLS {
        match vm.exec().expect("exec") {
            VmExecState::Complete(v) if v.as_int().is_some() => {
                assert_eq!(v.as_int().unwrap(), LOOP_ITERATIONS);
                return;
            }
            VmExecState::EarlyYield => continue,
            other => panic!("unexpected state after resume: {other:?}"),
        }
    }
    panic!("vm did not complete within {MAX_EXEC_CALLS} exec() calls after clearing flag");
}

#[test]
fn flag_written_by_another_thread_yields() {
    let flag = Arc::new(AtomicBool::new(false));
    let writer_flag = Arc::clone(&flag);

    let handle = std::thread::spawn(move || {
        writer_flag.store(true, Ordering::Release);
    });
    handle.join().expect("writer thread panicked");

    let mut vm = make_vm(Arc::clone(&flag));

    let state = vm.exec().expect("exec");
    assert!(
        matches!(state, VmExecState::EarlyYield),
        "expected EarlyYield after cross-thread flag store, got {state:?}"
    );
}

fn yields_at_interval(interval: u64) -> usize {
    let flag = Arc::new(AtomicBool::new(true));
    let mut vm = make_vm(Arc::clone(&flag));
    vm.early_yield = bex_vm_types::EarlyYieldCheck::with_interval(flag, interval);
    let mut yields = 0;
    loop {
        match vm.exec().expect("exec") {
            VmExecState::EarlyYield => yields += 1,
            VmExecState::Complete(v) => {
                assert_eq!(v.as_int(), Some(LOOP_ITERATIONS));
                return yields;
            }
            other => panic!("unexpected state: {other:?}"),
        }
    }
}

#[test]
fn every_control_flow_instruction_ticks_once() {
    let ticks = yields_at_interval(1);
    assert!(
        ticks >= usize::try_from(LOOP_ITERATIONS).unwrap(),
        "each iteration branches at least once, got {ticks} ticks"
    );
    for interval in [2_u64, 3, 7, 64] {
        assert_eq!(
            yields_at_interval(interval),
            ticks / usize::try_from(interval).unwrap(),
            "interval {interval}"
        );
    }
}
