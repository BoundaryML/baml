// Where a stuck task is: `Future.stack_trace()`, and the report a timed-out
// test or an interrupted run prints.

class ReportLog {
    mut entries: string[],
}

function report_sleep(ms: int) -> void {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms))
}

/// Waits until `log` has `count` entries.
function report_wait_for(log: baml.sync.Mutex<ReportLog>, count: int) -> void {
    while (true) {
        if (log.with((g) -> { g.entries.length() >= count })) {
            return;
        }
        report_sleep(5);
    }
}

/// The function names on the stack of the task that settles `task`.
function report_stack_names<T, E>(task: baml.future.Future<T, E>) -> string[] {
    match (task.stack_trace()) {
        borrow trace: baml.errors.StackTrace => {
            trace.frames.map((frame) -> string {
                frame.function_name
            })
        },
        null => [],
    }
}

// ─── stack_trace ─────────────────────────────────────────────────────────────

function report_parked_here(started: baml.sync.Mutex<ReportLog>) -> void {
    started.with((g) -> {
        g.entries.push("started");
    });
    report_sleep(60000);
}

/// The function names on a running task's stack, then whether it has a stack
/// once settled.
function report_stack_of_running() -> string[] {
    own started = baml.sync.Mutex.new(ReportLog { entries: [] });
    scope {
        own task = spawn { report_parked_here(started) };
        report_wait_for(started, 1);
        // `started` is pushed just before the sleep, so the task may be caught
        // between the two: ask again for up to a second.
        own names = report_stack_names(task);
        own tries = 0;
        while (!names.includes("user.task_report.report_sleep") && tries < 200) {
            report_sleep(5);
            names = report_stack_names(task);
            tries += 1;
        }
        own _ = task.cancel();
        while (!task.is_settled()) {
            report_sleep(5);
        }
        own settled = if (task.stack_trace() == null) {
            "null once settled"
        } else {
            "still a stack"
        };
        own _ = await baml.future.all_settled([task]);
        [names[names.length() - 2], names[names.length() - 1], settled]
    }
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
    scope {
        own done = spawn { 1 };
        own id = done._id();
        own _ = await done;
        assert.equal(baml.future._task_report(id), "")
    }
}
