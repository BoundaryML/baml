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
                _0 = heap.future_cancel(borrow _1);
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
                _0 = heap.future_state(borrow _1);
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

    //baml:trust_me_bro
    function _id(self) -> int throws never {
        `
            bb0: {
                _0 = heap.future_id(borrow _1);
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
                _0 = heap.future_failed_unobserved(borrow _1);
                return;
            }
        `
    }
}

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
    own futures: root.future.Future<T, E>[],
) -> root.future.Future<
    (root.future.Success<T> | root.future.Failure<E> | root.future.Panicked)[],
    never,
> {
    root.internal.spawn_future(own () -> (root.future.Success<T> | root.future.Failure<E> | root.future.Panicked)[] throws never |own futures| {
        own outcomes: (root.future.Success<T> | root.future.Failure<E> | root.future.Panicked)[] =
            [];
        for (own f in futures) {
            // Wait for `f` to settle. Only the collector's own cancellation
            // ends this wait early, and it propagates, stopping the collection.
            own _ = root.future.__await_any([f]);
            // `f` has settled, so awaiting it only reads its outcome: a panic
            // caught here, `Cancelled` included, is the input's.
            own value = (await f) catch_all_panics (e, context) {
                own panic: root.panics.Panic => {
                    outcomes.push(root.future.Panicked {
                        panic: own panic,
                        context: own context,
                    });
                    continue;
                },
                own error => {
                    own failure: root.future.Failure<E> = root.future.Failure { error: own error };
                    outcomes.push(own failure);
                    continue;
                },
            };
            own success: root.future.Success<T> = root.future.Success { value: own value };
            outcomes.push(own success);
        }
        outcomes
    })
}

/// Await every future and return their values in input order. On the first
/// observed typed error, cancel the remaining futures and rethrow that error.
/// Use `all_settled` to let every input settle and inspect each outcome.
///
/// Failures are observed in input order, not strictly first-to-fail in
/// wall-clock time. Panics propagate normally.
function all<T, E>(own futures: root.future.Future<T, E>[]) -> root.future.Future<T[], E> {
    root.internal.spawn_future(own () -> T[] throws E |own futures| {
        own results: T[] = [];
        own first_error: E[] = [];
        own failed = false;
        for (own f in futures) {
            if (!failed) {
                // `(await f)` is parenthesized so `catch` binds to the await (not to the
                // un-awaited future `f`, which never throws).
                own value = (await f) catch (e) {
                    own err => {
                        failed = true;
                        first_error.push(own err);
                        continue;
                    },
                };
                results.push(own value);
            } else {
                own _ = f.cancel();
                // Drain inputs that ALREADY failed (settlement can outrun the
                // in-order awaits): their errors are parked fire-and-forget and
                // would otherwise bypass this rethrow and resurface at the
                // spawner's own await. An unobserved failure reads `is_error()`
                // (ErrorPending), and awaiting it consumes the parked error.
                if (f.is_error()) {
                    (await f) catch (_) {
                        _ => null,
                    };
                }
            }
        }
        if (failed) {
            for (own err in first_error) {
                throw err;
            }
        }
        results
    })
}

/// The error `any` throws when EVERY input future failed. `errors` holds the
/// per-future errors in input order. (BEP-034; JS calls this `AggregateError`.)
class AllFailed<E> {
    errors: E[],
}

//baml:trust_me_bro(suspend)
function __await_any<T, E>(futures: root.future.Future<T, E>[]) -> int throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call await_any(borrow _1) -> [bb1];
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
function race<T, E>(own futures: root.future.Future<T, E>[]) -> root.future.Future<T, E> {
    root.internal.spawn_future(own () -> T throws E |own futures| {
        own futs = futures;
        own i = root.future.__await_any(futs);
        match (own futs.remove_at(i)) {
            own winner: root.future.Future<T, E> => {
                for (own f in futs) {
                    own _ = f.cancel();
                    if (f.is_error()) {
                        (await f) catch (_) {
                            _ => null,
                        };
                    }
                }
                await winner
            },
            null => root.sys.panic("race: winner index out of bounds"),
        }
    })
}

/// Settle with the first future to SUCCEED; the remaining futures are then
/// cancelled (JS `Promise.any`). If every future fails, throws `AllFailed<E>`
/// carrying all the errors in input order. Cancelled inputs are skipped (they
/// neither win nor contribute an error).
function any<T, Err>(
    own futures: root.future.Future<T, Err>[],
) -> root.future.Future<T, root.future.AllFailed<Err>> {
    root.internal.spawn_future(own () -> T throws root.future.AllFailed<Err> |own futures| {
        own futs = futures;
        own indices: int[] = [];
        own k = 0;
        while (k < futs.length()) {
            indices.push(k);
            k += 1;
        }
        own indexed_errors: (int, Err)[] = [];
        while (futs.length() > 0) {
            own i = root.future.__await_any(futs);
            own orig_idx = match (indices.remove_at(i)) {
                borrow idx: int => idx,
                null => 0,
            };
            match (own futs.remove_at(i)) {
                null => {},
                own f: root.future.Future<T, Err> => {
                    if (f.is_result()) {
                        for (own g in futs) {
                            own _ = g.cancel();
                            if (g.is_error()) {
                                (await g) catch (_) {
                                    _ => null,
                                };
                            }
                        }
                        // `f` succeeded; return its value. The catch is unreachable
                        // and only there to keep the throws type `AllFailed<Err>` (not `Err`).
                        return (await f) catch (e) {
                            own err => {
                                own failure: root.future.AllFailed<Err> =
                                    root.future.AllFailed { errors: [own err] };
                                throw failure;
                            },
                        };
                    }
                    if (f.is_error()) {
                        // Drain the settled error (returns immediately) and record it
                        // with its original input index so AllFailed preserves input order.
                        (await f) catch (e) {
                            own err => {
                                indexed_errors.push((orig_idx, err));
                                null
                            },
                        };
                    }
                },
            }
        }
        indexed_errors.sort_by((a: (int, Err), b: (int, Err)) -> root.ops.Ordering throws never {
            a.0.cmp(b.0)
        });
        own errors: Err[] = [];
        for (own pair in indexed_errors) {
            own (_, err) = pair;
            errors.push(own err);
        }
        // The typed own drives bidirectional checking: a BARE generic literal
        // records no class type args (TIR does not infer literal type args from
        // fields), but checking it against the annotation records
        // `AllFailed<Err>`, which MIR threads to the runtime instance — typed
        // arms like `own e: AllFailed<string>` compare them.
        own failure: root.future.AllFailed<Err> = root.future.AllFailed { errors: own errors };
        throw failure;
    })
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
    own token = root.spawn.CancelToken.new();
    scope {
        own work = spawn with token { body() };
        own deadline = spawn {
            root.sys.sleep(limit);
            token.cancel()
        };
        defer { deadline.cancel() }
        // Wait for `work` to settle. Only the caller's own cancellation ends this
        // wait early, and it propagates as itself, never as a timeout.
        own _ = root.future.__await_any([work]);
        (await work) catch (e) {
            root.panics.Cancelled => {
                if (!token.is_cancelled()) {
                    throw e;
                }
                throw root.errors.Timeout {
                    message: `operation timed out after ${limit.to_milliseconds()}ms`,
                    duration: limit.clone(),
                    timeout_type: "limit",
                };
            },
        }
    }
}
