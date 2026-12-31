//! Concurrency via `spawn` / `await`.
//!
//! `Future<T, E>` is the handle returned by `spawn { body }`. Awaiting
//! a future blocks the current thread until the future settles; on
//! settle, `await` either yields the value or re-throws the future's
//! error.
//!
//! Sys-op calls (e.g. `http.fetch`, `fs.read`) are not futures — they
//! return their value directly and yield cooperatively under the hood.
//! To run one concurrently, wrap it in `spawn { ... }`.
//!
//! The class is opaque to user code — its fields are runtime-managed.
//! All operations on a future go through the methods declared below.
//!
//! State transitions: `Pending` → (`Ready` | `Error` | `Cancelled`).
//! Once settled, a future never changes state again.

/// The settle status of a future, as reported by `Future.state`.
enum State {
    Pending,
    Ready,
    Error,
    Cancelled,
}

class Future<T, E> {
    /// Request cancellation of the future: fires its cancel token. A task that
    /// has not started yet never starts; a running one throws
    /// `baml.panics.Cancelled` at its next checkpoint (an `await` or an IO
    /// call) and at every one after that, outside a `defer`. The task settles
    /// the future: `Cancelled` once it unwinds or if it never started, `Ready`
    /// with its value if it had no checkpoint left, or handled the panic and
    /// completed. Until then the future stays `Pending`.
    ///
    /// Returns `true` if this call fired the token, `false` if the future was
    /// already settled or cancellation was already requested.
    //baml:trust_me_bro
    function cancel(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.future_cancel(copy _1);
                return;
            }
        `
    }

    /// `true` if the future has reached a terminal state (Ready, Error,
    /// or Cancelled). Once `true`, this method's result never changes.
    function is_settled(self) -> bool throws never {
        match (self.state()) {
            State.Pending => false,
            _ => true,
        }
    }

    /// `true` if the future was cancelled before producing a value.
    /// Implies `is_settled() == true`.
    function is_cancelled(self) -> bool throws never {
        match (self.state()) {
            State.Cancelled => true,
            _ => false,
        }
    }

    /// `true` if the future settled with a successful value. Implies
    /// `is_settled() == true`.
    function is_result(self) -> bool throws never {
        match (self.state()) {
            State.Ready => true,
            _ => false,
        }
    }

    /// `true` if the future settled with an error. Implies
    /// `is_settled() == true`.
    function is_error(self) -> bool throws never {
        match (self.state()) {
            State.Error => true,
            _ => false,
        }
    }

    /// Return the current state of the future as a [`State`]
    /// variant.
    //baml:trust_me_bro
    function state(self) -> State throws never {
        `
            bb0: {
                _0 = heap.future_state(copy _1);
                return;
            }
        `
    }

    /// Where the task settling this future is right now: its stack, outermost
    /// frame first, standard-library frames left out. `null` once the future
    /// has settled, or when no task settles it.
    ///
    /// Every task pauses for the moment this takes, so it suits finding out
    /// why a wait is taking too long, not a hot loop.
    ///
    /// # Examples
    ///
    /// ```baml
    /// let work = spawn { transfer(alice, bob, 10) };
    /// root.sys.sleep(root.time.Duration.from_seconds(5));
    /// if let trace: root.errors.StackTrace = work.stack_trace() {
    ///     root.io.println("still running:\n" + trace.to_string());
    ///     let _ = work.cancel();
    /// }
    /// ```
    function stack_trace(self) -> root.errors.StackTrace? throws never {
        _task_stack(self._id())
    }

    /// (internal) The id the engine knows this future's task by.
    //baml:trust_me_bro
    function _id(self) -> int throws never {
        `
            bb0: {
                _0 = heap.future_id(copy _1);
                return;
            }
        `
    }

    /// (internal) `true` if the future settled with an error that no `await`
    /// has thrown yet.
    //baml:trust_me_bro
    function _failed_unobserved(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.future_failed_unobserved(copy _1);
                return;
            }
        `
    }
}

/// (internal) What holds up the task settling future `future_id`: that
/// task, every task it waits on, directly or through others, and any deadlock
/// among them, as the stuck-task report prints them. Empty when no task
/// settles it. The engine answers it, pausing every task to read it.
//baml:trust_me_bro(suspend)
function _task_report(future_id: int) -> string throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call task_report(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// (internal) The stack of the task settling future `future_id`, or `null`
/// when no task does. The engine answers it, pausing every task to read it.
//baml:trust_me_bro(suspend)
function _task_stack(future_id: int) -> root.errors.StackTrace? throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call task_stack(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

// BEP-034 combinators over a homogeneous array of futures (all sharing value
// type `T` and error type `E`). The inputs are already running, so awaiting
// them — even in a loop — runs them concurrently; the combinator just decides
// how to combine the results. Each returns a new `Future`, so they compose.

/// A task returned a value.
class Success<T> {
    value: T,
}

/// A task threw a typed error.
class Failure<E> {
    error: E,
}

/// A task panicked, including cancellation (`baml.panics.Cancelled`).
class Panicked {
    panic: root.panics.Panic,
    context: root.errors.Context,
}

/// Wait for every input and return one outcome per input, in input order.
/// Typed errors become `Failure`; panics, including input cancellation, become
/// `Panicked`. No input is cancelled because another input failed or panicked.
/// An empty input returns an empty array.
///
/// Cancelling the collector stops the wait; it is not an input outcome. Inputs
/// remain governed by their own cancellation tokens and task groups.
function all_settled<T, E>(
    futures: root.future.Future<T, E>[],
) -> root.future.Future<
    (root.future.Success<T> | root.future.Failure<E> | root.future.Panicked)[],
    never,
> {
    spawn {
        let outcomes: (root.future.Success<T> | root.future.Failure<E> | root.future.Panicked)[] =
            [];
        for (let f in futures) {
            // Wait for `f` to settle. Only the collector's own cancellation
            // ends this wait early, and it propagates, stopping the collection.
            let _ = root.future.__await_any([f]);
            // `f` has settled, so awaiting it only reads its outcome: a panic
            // caught here, `Cancelled` included, is the input's.
            let value = (await f) catch_all_panics (e, context) {
                let panic: root.panics.Panic => {
                    outcomes.push(root.future.Panicked {
                        panic: panic,
                        context: context,
                    });
                    continue;
                },
                let error => {
                    let failure: root.future.Failure<E> = root.future.Failure { error: error };
                    outcomes.push(failure);
                    continue;
                },
            };
            let success: root.future.Success<T> = root.future.Success { value: value };
            outcomes.push(success);
        }
        outcomes
    }
}

/// Await every future and return their values in input order. On the first
/// observed typed error, cancel the remaining futures and rethrow that error.
/// Use `all_settled` to let every input settle and inspect each outcome.
///
/// Failures are observed in input order, not strictly first-to-fail in
/// wall-clock time. Panics propagate normally.
function all<T, E>(futures: root.future.Future<T, E>[]) -> root.future.Future<T[], E> {
    spawn {
        futures.map((f) -> {
            // `(await f)` is parenthesized so `catch` binds to the await (not to the
            // un-awaited future `f`, which never throws).
            (await f) catch (e) {
                let e => {
                    // A future failed: cancel the rest, then re-throw. Cancelling an
                    // already-settled future is a no-op, so cancelling `f` itself is
                    // harmless.
                    futures.map((g) -> { g.cancel() });
                    // Drain inputs that ALREADY failed (settlement can outrun the
                    // in-order awaits): their errors are parked fire-and-forget and
                    // would otherwise bypass this rethrow and resurface at the
                    // spawner's own await. An unobserved failure reads `is_error()`
                    // (ErrorPending), and awaiting it consumes the parked error. The
                    // drained values are discarded — `all` reports the FIRST failure
                    // in input order, which is `e`.
                    let j = 0;
                    while (j < futures.length()) {
                        let g = futures[j];
                        if (g.is_error()) {
                            (await g) catch (drained) {
                                let drained => null,
                            };
                        }
                        j = j + 1;
                    }
                    throw e;
                },
            }
        })
    }
}

/// The error `any` throws when EVERY input future failed. `errors` holds the
/// per-future errors in input order. (BEP-034; JS calls this `AggregateError`.)
class AllFailed<E> {
    errors: E[],
}

/// (internal) BEP-034 internal primitive: suspend until the FIRST of `futures` settles —
/// whether it succeeds, fails, or is cancelled — and return its index in input
/// order. The inputs are already running, so this only decides *which* settled
/// first; it never re-throws (callers `await futures[i]` to observe the value
/// or error).
//baml:trust_me_bro(suspend)
function __await_any<T, E>(futures: root.future.Future<T, E>[]) -> int throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call await_any(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// Settle with the FIRST future to settle, whether it succeeds or fails; the
/// remaining futures are cancelled (JS `Promise.race`). A fast failure from
/// one input therefore wins the race — use `any` when you want the first
/// SUCCESS. Racing an empty array never settles (matching JS).
function race<T, E>(futures: root.future.Future<T, E>[]) -> root.future.Future<T, E> {
    spawn {
        let i = root.future.__await_any(futures);
        // The winner is already settled; cancelling it is a no-op, so a blanket
        // cancel cleanly stops just the losers.
        futures.map((f) -> { f.cancel() });
        await futures[i]
    }
}

/// Settle with the first future to SUCCEED; the remaining futures are then
/// cancelled (JS `Promise.any`). If every future fails, throws `AllFailed<E>`
/// carrying all the errors in input order. Cancelled inputs are skipped (they
/// neither win nor contribute an error).
function any<T, Err>(
    futures: root.future.Future<T, Err>[],
) -> root.future.Future<T, root.future.AllFailed<Err>> {
    spawn {
        // `winners` holds the first success (0 or 1 element — an array stands in
        // for an optional so we avoid a nullable local). `remaining` shrinks as
        // settled losers are dropped so the next `__await_any` doesn't keep
        // re-reporting the same one.
        let winners: T[] = [];
        let remaining = futures;
        while (remaining.length() > 0) {
            let i = root.future.__await_any(remaining);
            let f = remaining[i];
            if (f.is_result()) {
                // `f` succeeded; record its value and stop. The catch is unreachable
                // and only there to keep the throws type `AllFailed<Err>` (not `Err`).
                winners.push(
                    (await f) catch (e) {
                        let e => {
                            let failure: root.future.AllFailed<Err> =
                                root.future.AllFailed { errors: [e] };
                            throw failure;
                        },
                    },
                );
                break;
            }
            if (f.is_error()) {
                // Drain the settled error (returns immediately). This CONSUMES the
                // child's deferred fire-and-forget error so it cannot resurface at
                // the spawner; the value itself is re-read in INPUT order below —
                // a settled Error future rethrows on every await.
                (await f) catch (e) {
                    let e => null,
                };
            }
            // Drop `f` (failed or cancelled) and keep going.
            remaining = remaining.slice(0, i).concat(
                remaining.slice(i + 1, remaining.length()),
            );
        }
        if (winners.length() == 0) {
            // Everything settled without a success: collect the errors by walking
            // the ORIGINAL futures so `AllFailed.errors` is in INPUT order (the
            // main loop observes settlement order). Cancelled inputs are skipped —
            // they neither win nor contribute an error.
            let errors: Err[] = [];
            let j = 0;
            while (j < futures.length()) {
                let g = futures[j];
                if (g.is_error()) {
                    (await g) catch (e) {
                        let e => {
                            errors.push(e);
                            null
                        },
                    };
                }
                j = j + 1;
            }
            // The typed let drives bidirectional checking: a BARE generic literal
            // records no class type args (TIR does not infer literal type args from
            // fields), but checking it against the annotation records
            // `AllFailed<Err>`, which MIR threads to the runtime instance — typed
            // arms like `let e: AllFailed<string>` compare them.
            let failure: root.future.AllFailed<Err> = root.future.AllFailed { errors: errors };
            throw failure;
        }
        // A success was recorded; cancel the losers and return it.
        futures.map((g) -> { g.cancel() });
        winners[0]
    }
}

/// Run `body` under a deadline.
///
/// # Throws
///
/// - `baml.errors.Timeout` if `limit` elapses first, with `duration` set to
///   `limit` and `timeout_type` set to `"limit"`.
/// - whatever `body` throws.
///
/// # Panics
///
/// - `baml.panics.Cancelled` re-raised, when the cancellation came from
///   somewhere other than this deadline.
function with_timeout<T, E>(limit: root.time.Duration, body: () -> T throws E) -> T
    throws E | root.errors.Timeout
{
    let token = root.spawn.CancelToken.new();
    let work = spawn with token { body() };
    let deadline = spawn {
        root.sys.sleep(limit);
        token.cancel()
    };
    defer { deadline.cancel() }
    // Wait for `work` to settle. Only the caller's own cancellation ends this
    // wait early, and it propagates as itself, never as a timeout.
    let _ = root.future.__await_any([work]);
    // `work` has settled, so awaiting it only reads its outcome.
    (await work) catch (e) {
        root.panics.Cancelled => {
            if (!token.is_cancelled()) {
                throw e;
            }
            throw root.errors.Timeout {
                message: `operation timed out after ${limit.to_milliseconds()}ms`,
                duration: limit,
                timeout_type: "limit",
            };
        },
    }
}
