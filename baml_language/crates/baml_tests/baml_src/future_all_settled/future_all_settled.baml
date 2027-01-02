// Ordered `all_settled` outcomes and cancellation semantics. Each native test
// keeps the old Rust harness's liveness oracle by running under a deadline.

class FasFailed {
    key: string,
}

function fas_value(n: int) -> int throws FasFailed {
    if (n < 0) {
        throw FasFailed { key: n.to_string() }
    }
    n
}

function fas_explode() -> int throws FasFailed {
    baml.sys.panic("boom");
    fas_value(2)
}

function fas_label(
    outcome: baml.future.Success<int> | baml.future.Failure<FasFailed> | baml.future.Panicked,
) -> string {
    match (outcome) {
        borrow success: baml.future.Success<int> => `success:${success.value}`,
        borrow failure: baml.future.Failure<FasFailed> => `failure:${failure.error.key}`,
        borrow panicked: baml.future.Panicked => match (panicked.panic) {
            baml.panics.Cancelled => "cancelled",
            baml.panics.UserPanic => "panicked",
            _ => "unexpected panic",
        },
    }
}

// A one-slot semaphore: anything else spawned with it starts only once the
// holder is done (or cancelled).
function fas_sem() -> baml.sync.Semaphore {
    baml.sync.Semaphore.new(1) catch (e) {
        baml.errors.InvalidArgument => baml.sys.panic("one is positive"),
    }
}

function fas_failure_preserves_successes() -> string {
    own semaphore = fas_sem();
    own later_done = baml.sync.Mutex.new(false);
    scope {
        own holder = spawn with semaphore {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(100))
        };
        defer { holder.cancel() }
        own failed1 = spawn { fas_value(-1) };
        own later = spawn with semaphore {
            own v = fas_value(2);
            later_done.with((d) -> { d = true; });
            v
        };
        own failed2 = spawn { fas_value(-1) };
        own results = await baml.future.all_settled([own failed1, own later, own failed2]);
        if (!later_done.with((d) -> { d })) {
            baml.sys.panic("later input must finish")
        }
        results
            .map((result) -> {
                fas_label(result)
            })
            .join(",")
    }
}

test "failure_preserves_successes_and_waits_for_later_inputs" {
    assert.equal(
        baml.future.with_timeout(baml.time.Duration.from_milliseconds(15000), () -> {
            fas_failure_preserves_successes()
        }),
        "failure:-1,success:2,failure:-1",
    )
}

function fas_failures_in_input_order() -> string {
    own semaphore = fas_sem();
    scope {
        own holder = spawn with semaphore {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(100))
        };
        defer { holder.cancel() }
        own first = spawn with semaphore { fas_value(-1) };
        own second = spawn { fas_value(-2) };
        own results = await baml.future.all_settled([own first, own second]);
        results
            .map((result) -> {
                fas_label(result)
            })
            .join(",")
    }
}

test "every_failure_is_returned_in_input_order" {
    assert.equal(
        baml.future.with_timeout(baml.time.Duration.from_milliseconds(15000), () -> {
            fas_failures_in_input_order()
        }),
        "failure:-1,failure:-2",
    )
}

function fas_panic_and_cancellation() -> string {
    // Cancelled while still queued behind the holder: its body never runs.
    own semaphore = fas_sem();
    scope {
        own holder = spawn with semaphore {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(15000))
        };
        defer { holder.cancel() }
        own cancelled = spawn with semaphore { fas_value(1) };
        cancelled.cancel();
        own panic = spawn { fas_explode() };
        own results = await baml.future.all_settled([panic, cancelled, spawn { fas_value(3) }]);
        match (results[0]) {
            borrow panicked: baml.future.Panicked => {
                own found_origin = panicked.context.stack_trace.frames.some((frame: baml.errors.StackFrame) -> bool {
                    frame.file.ends_with("future_all_settled.baml")
                        && frame.function_name.includes("fas_explode")
                });
                if (!found_origin) {
                    baml.sys.panic("missing original trace")
                }
                if (!(panicked.context.error is baml.panics.UserPanic)) {
                    baml.sys.panic("missing original panic")
                }
                match (panicked.panic) {
                    borrow user_panic: baml.panics.UserPanic => {
                        if (user_panic.message != "boom") {
                            baml.sys.panic("lost panic payload")
                        }
                    },
                    _ => baml.sys.panic("wrong panic"),
                }
            },
            _ => baml.sys.panic("missing panic outcome"),
        }
        results
            .map((result) -> {
                fas_label(result)
            })
            .join(",")
    }
}

test "panic_and_input_cancellation_are_outcomes_with_context" {
    assert.equal(
        baml.future.with_timeout(baml.time.Duration.from_milliseconds(15000), () -> {
            fas_panic_and_cancellation()
        }),
        "panicked,cancelled,success:3",
    )
}

function fas_empty_input() -> int {
    own inputs: baml.future.Future<int, FasFailed>[] = [];
    own collected: baml.future.Future<(baml.future.Success<int> | baml.future.Failure<FasFailed> | baml.future.Panicked)[], never> = baml.future.all_settled(own inputs);
    (await collected).length()
}

test "empty_input_has_no_outcomes_and_no_typed_errors" {
    assert.equal(
        baml.future.with_timeout(baml.time.Duration.from_milliseconds(15000), () -> {
            fas_empty_input()
        }),
        0,
    )
}

function fas_returned_error_is_success() -> string {
    scope {
        own results = await baml.future.all_settled([spawn { FasFailed { key: "returned" } }]);
        match (results[0]) {
            borrow success: baml.future.Success<FasFailed> => success.value.key,
            _ => "wrong outcome",
        }
    }
}

test "returning_an_error_value_is_still_success" {
    assert.equal(
        baml.future.with_timeout(baml.time.Duration.from_milliseconds(15000), () -> {
            fas_returned_error_is_success()
        }),
        "returned",
    )
}

function fas_cancel_collector_only() -> string {
    own semaphore = fas_sem();
    own finished = baml.sync.Channel.unbounded<int>();
    own input_done = baml.sync.Mutex.new(false);
    scope {
        own holder = spawn with semaphore {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(15000))
        };
        defer { holder.cancel() }
        own input = spawn with semaphore {
            own v = fas_value(7);
            input_done.with((d) -> { d = true; });
            finished.send(v);
            v
        };
        own collector = baml.future.all_settled([own input]);
        baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
        collector.cancel();
        own status = {
            await collector;
            "unexpected result"
        } catch (e) {
            baml.panics.Cancelled => "collector cancelled",
        };
        if (input_done.with((d) -> { d })) {
            baml.sys.panic("collector cancelled its input")
        }
        holder.cancel();
        `${status}:${finished.recv()}`
    }
}

test "cancelling_the_collector_stops_waiting_without_cancelling_inputs" {
    assert.equal(
        baml.future.with_timeout(baml.time.Duration.from_milliseconds(15000), () -> {
            fas_cancel_collector_only()
        }),
        "collector cancelled:7",
    )
}

// Cancelling the collector is never an input's outcome, even when the input
// settles at the same moment: here the input cancels the collector as its last
// act, so the collector wakes to its own cancellation and a settled input at
// once.
function fas_collector_cancelled_as_input_settles() -> string {
    own semaphore = fas_sem();
    own collector_tok = baml.spawn.CancelToken.new();
    scope {
        own holder = spawn with semaphore {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(15000))
        };
        defer { holder.cancel() }
        own input = spawn with semaphore {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
            collector_tok.cancel();
            fas_value(7)
        };
        own collector = spawn |own input| with collector_tok {
            await baml.future.all_settled([own input])
        };
        holder.cancel();
        {
            await collector;
            "recorded as an input outcome"
        } catch (e) {
            baml.panics.Cancelled => "collector cancelled",
        }
    }
}

test "the_collectors_own_cancellation_is_not_an_input_outcome" {
    assert.equal(fas_collector_cancelled_as_input_settles(), "collector cancelled")
}

// The ordering the test above cannot force: a task reaches `__await_any`, the
// wait `all_settled` and `with_timeout` build on, only after its input settled
// and its own cancellation was requested. It waits for the input and requests
// its cancellation inside a `defer`, which cancellation does not interrupt. The
// settled input does not skip the checkpoint: the task throws `Cancelled`
// rather than take it.
function fas_await_any_after_own_cancellation() -> string {
    own token = baml.spawn.CancelToken.new();
    scope {
        own input = spawn { 7 };
        own task = spawn |own input| with token {
            own inputs = [own input];
            {
                defer {
                    while (!inputs[0].is_settled()) {
                        baml.sys.sleep(baml.time.Duration.from_milliseconds(1));
                    }
                    own _ = token.cancel();
                }
            };
            baml.future.__await_any(inputs)
        };
        {
            await task;
            "took the settled input"
        } catch (e) {
            baml.panics.Cancelled => "cancelled",
        }
    }
}

test "await_any_delivers_cancellation_even_when_an_input_has_settled" {
    assert.equal(fas_await_any_after_own_cancellation(), "cancelled")
}
