enum State {
    Pending,
    Ready,
    Error,
    Cancelled,
}

class Future<T, E> {
    //baml:trust_me_bro
    function cancel(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.future_cancel(copy _1);
                return;
            }
        `
    }

    function is_settled(self) -> bool throws never {
        match (self.state()) {
            State.Pending => false,
            _ => true,
        }
    }

    function is_cancelled(self) -> bool throws never {
        match (self.state()) {
            State.Cancelled => true,
            _ => false,
        }
    }

    function is_result(self) -> bool throws never {
        match (self.state()) {
            State.Ready => true,
            _ => false,
        }
    }

    function is_error(self) -> bool throws never {
        match (self.state()) {
            State.Error => true,
            _ => false,
        }
    }

    //baml:trust_me_bro
    function state(self) -> State throws never {
        `
            bb0: {
                _0 = heap.future_state(copy _1);
                return;
            }
        `
    }

    function stack_trace(self) -> root.errors.StackTrace? throws never {
        _task_stack(self._id())
    }

    //baml:trust_me_bro
    function _id(self) -> int throws never {
        `
            bb0: {
                _0 = heap.future_id(copy _1);
                return;
            }
        `
    }
}

//baml:effects Env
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

//baml:effects Env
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

class Success<T> {
    value: T,
}

class Failure<E> {
    error: E,
}

class Panicked {
    panic: root.panics.Panic,
    context: root.errors.Context,
}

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
            let _ = root.future.__await_any([f]);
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

function all<T, E>(futures: root.future.Future<T, E>[]) -> root.future.Future<T[], E> {
    spawn {
        futures.map((f) -> {
            (await f) catch (e) {
                let e => {
                    futures.map((g) -> { g.cancel() });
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

class AllFailed<E> {
    errors: E[],
}

//baml:dispatches none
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

function race<T, E>(futures: root.future.Future<T, E>[]) -> root.future.Future<T, E> {
    spawn {
        let i = root.future.__await_any(futures);
        futures.map((f) -> { f.cancel() });
        await futures[i]
    }
}

function any<T, Err>(
    futures: root.future.Future<T, Err>[],
) -> root.future.Future<T, root.future.AllFailed<Err>> {
    spawn {
        let winners: T[] = [];
        let remaining = futures;
        while (remaining.length() > 0) {
            let i = root.future.__await_any(remaining);
            let f = remaining[i];
            if (f.is_result()) {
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
                (await f) catch (e) {
                    let e => null,
                };
            }
            remaining = remaining.slice(0, i).concat(
                remaining.slice(i + 1, remaining.length()),
            );
        }
        if (winners.length() == 0) {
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
            let failure: root.future.AllFailed<Err> = root.future.AllFailed { errors: errors };
            throw failure;
        }
        futures.map((g) -> { g.cancel() });
        winners[0]
    }
}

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
    let _ = root.future.__await_any([work]);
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
