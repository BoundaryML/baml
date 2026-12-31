// Where a stuck task is: `Future.stack_trace()`, and the report a timed-out
// test or an interrupted run prints.

class ReportLog {
    entries: string[],
}

function report_sleep(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

/// Waits until `log` has `count` entries.
function report_wait_for(log: ReportLog, count: int) -> void {
    while (log.entries.length() < count) {
        report_sleep(5);
    }
}

/// The function names on the stack of the task that settles `task`.
function report_stack_names<T, E>(task: baml.future.Future<T, E>) -> string[] {
    match (task.stack_trace()) {
        let trace: baml.errors.StackTrace => {
            trace.frames.map((frame) -> string {
                frame.function_name
            })
        },
        null => [],
    }
}

// ─── stack_trace ─────────────────────────────────────────────────────────────

function report_parked_here(started: ReportLog) -> void {
    started.entries.push("started");
    report_sleep(60000);
}

/// The function names on a running task's stack, then whether it has a stack
/// once settled.
function report_stack_of_running() -> string[] {
    let started = ReportLog { entries: [] };
    let task = spawn { report_parked_here(started) };
    report_wait_for(started, 1);
    // `started` is pushed just before the sleep, so the task may be caught
    // between the two: ask again for up to a second.
    let names = report_stack_names(task);
    let tries = 0;
    while (!names.includes("user.task_report.report_sleep") && tries < 200) {
        report_sleep(5);
        names = report_stack_names(task);
        tries += 1;
    }
    let _ = task.cancel();
    let _ = await baml.future.all_settled([task]);
    let settled = if (task.stack_trace() == null) {
        "null once settled"
    } else {
        "still a stack"
    };
    [names[names.length() - 2], names[names.length() - 1], settled]
}

test "stack_trace shows where a running task is, and null once it settles" {
    assert.equal(
        report_stack_of_running(),
        [
            "user.task_report.report_parked_here",
            "user.task_report.report_sleep",
            "null once settled",
        ],
    )
}

test "the report is empty for a settled future" {
    let done = spawn { 1 };
    let _ = await done;
    assert.equal(baml.future._task_report(done._id()), "")
}
