// The native runtime has no task registry to report on: asking for the report
// or stack of a task id is a `HostUnavailable` panic rather than a silent
// empty answer.

function trh_report_of_settled_task() -> string {
    let f = spawn { 1 };
    let id = f._id();
    let _ = await f;
    baml.future._task_report(id)
}

function trh_stack_is_null_for_settled_task() -> bool {
    let f = spawn { 1 };
    let id = f._id();
    let _ = await f;
    baml.future._task_stack(id) == null
}

test "task_report_is_host_unavailable" {
    let panicked = {
        let _ = trh_report_of_settled_task();
        false
    } catch_all_panics (e) {
        baml.panics.HostUnavailable => true,
        _ => false,
    };
    assert.is_true(panicked)
}

test "task_stack_is_host_unavailable" {
    let panicked = {
        let _ = trh_stack_is_null_for_settled_task();
        false
    } catch_all_panics (e) {
        baml.panics.HostUnavailable => true,
        _ => false,
    };
    assert.is_true(panicked)
}
