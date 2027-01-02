//! Spawning green threads: the `Plan` a `spawn` builds, and the `Modifier`
//! values its `with` clause applies to it.

/// A one-shot cancellation handle backed by a runtime cancellation token.
///
/// Using one as a spawn modifier links it into the task: once fired, the
/// task's next checkpoint (an `await` or an IO call) panics with
/// `baml.panics.Cancelled`, and so does that of every task it spawns other
/// than a `Root` one, even after the task itself has finished. Once cancelled,
/// a token stays cancelled forever, and a task spawned with it after that
/// never starts: its future settles `Cancelled`.
///
/// # Examples
///
/// ```baml
/// let token = baml.spawn.CancelToken.new()
/// spawn with token {
///     baml.sys.sleep(baml.time.Duration.from_seconds(5)); // cancellation triggers here inside `sleep`
///     baml.io.println("sleep finished");
/// }
/// token.cancel();
/// ```
rust "baml_runtime" class CancelToken {
    /// Create a fresh, un-cancelled token.
    //baml:trust_me_bro
    function new() -> CancelToken throws never {
        `
            bb0: {
                _0 = heap.cancel_token_new();
                return;
            }
        `
    }

    /// A new token that fires when ANY of `tokens` fires. Cancelling the
    /// returned token does not propagate back to the inputs (one-directional),
    /// so token composition cannot form cycles.
    //baml:trust_me_bro
    function any(tokens: CancelToken[]) -> CancelToken throws never {
        `
            bb0: {
                _0 = heap.cancel_token_any(borrow _1);
                return;
            }
        `
    }

    /// Request cancellation. Returns `1` if this call transitioned the token
    /// from un-cancelled to cancelled, `0` if it was already cancelled.
    //baml:trust_me_bro
    function cancel(self) -> int throws never {
        `
            bb0: {
                _0 = heap.cancel_token_cancel(borrow _1);
                return;
            }
        `
    }

    /// `true` if this token has been cancelled.
    //baml:trust_me_bro
    function is_cancelled(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.cancel_token_is_cancelled(borrow _1);
                return;
            }
        `
    }

    implements root.Clone {
        /// Returns another handle to the same cancellation token.
        function clone(self) -> Self throws never {
            root.internal.clone_handle(self)
        }
    }
}

/// A value written after `with` in a `spawn`: it transforms the spawn's
/// [`Plan`] before the task starts.
///
/// `T` and `E` are the value and error types of the plan it is applied to.
/// Modifiers apply left to right, each to the plan the one before it returned,
/// so a body wrapped later runs outside the wrappers before it.
interface Modifier<T, E> {
    /// The value type of the plan after this modifier. Unchanged by default.
    type Output = T;
    /// The error type of the plan after this modifier. Unchanged by default.
    type Error = E;
    /// What `apply` itself may throw. A throw happens at the `spawn`, before
    /// any task exists; modifiers to its right are not evaluated.
    type ApplyError = never;

    /// Returns `plan` transformed by this modifier.
    function apply(self, own plan: Plan<T, E>) -> Plan<Self.Output, Self.Error>
        throws Self.ApplyError;
}

/// What a `spawn` starts: the task's body, and what its modifiers have added
/// to it.
///
/// A `spawn` builds a plan from its body and name, passes it through each
/// `with` modifier in turn, and starts the plan the last one returns.
class Plan<T, E> {
    /// What the task runs.
    body: once () -> T throws E,
    /// The task's name in traces and error reports.
    name: string?,
    /// The semaphores the task waits on. It starts once every one of them
    /// has a free slot, and holds none of them while it waits.
    semaphores: root.sync.Semaphore[],
    /// Cancelling any of these tokens cancels the task.
    cancel_tokens: CancelToken[],
    /// Whether the task keeps running when its spawner is cancelled.
    root: bool,
    /// When set, runs this task cooperatively on the given real OS thread
    /// instead of the work-stealing pool. Not inherited by child `spawn`s.
    os_thread: root.sys.OsThread?,

    /// A plan that runs `body`, with nothing added to it.
    function new(own body: once () -> T throws E, name: string? = null) -> Plan<T, E> throws never {
        Plan {
            body: own body,
            name: name,
            semaphores: [],
            cancel_tokens: [],
            root: false,
            os_thread: null,
        }
    }

    /// Returns this plan with a new body: `wrapper`, called with the old one.
    ///
    /// # Examples
    ///
    /// ```baml
    /// plan.wrap((body: () -> int throws E) -> int throws E { body() * 2 })
    /// ```
    function wrap<Output, Error>(
        own self,
        own wrapper: once (own body: once () -> T throws E) -> Output throws Error,
    ) -> Plan<Output, Error> throws never {
        own is_root = self.root;
        own Plan<T, E> { body, name, semaphores, cancel_tokens, root: _, os_thread } = self;
        Plan<Output, Error> {
            body: () -> Output throws Error |own wrapper, own body| { wrapper(own body) },
            name: name,
            semaphores: own semaphores,
            cancel_tokens: own cancel_tokens,
            root: is_root,
            os_thread: own os_thread,
        }
    }

    /// Returns this plan transformed by `modifier`.
    ///
    /// # Throws
    ///
    /// Whatever `modifier.apply` throws.
    function with<Output, Error, ApplyError>(
        own self,
        modifier: Modifier<T, E, Output = Output, Error = Error, ApplyError = ApplyError>,
    ) -> Plan<Output, Error> throws ApplyError {
        modifier.apply(own self)
    }
}

/// Spawns a task whose cancellation parent is the runtime, not the spawning
/// task: cancelling the spawner no longer cancels it.
///
/// Nothing else changes. The `Future` still reports the task's outcome and can
/// still cancel it, and an error nobody observes is still reported.
class Root {
    /// Creates a `Root`.
    function new() -> Root throws never {
        Root {}
    }
}

implement<T, E> Modifier<T, E> for Root {
    function apply(self, own plan: Plan<T, E>) -> Plan<T, E> throws never {
        Plan {
            ...plan,
            root: true,
        }
    }
}

implement<T, E> Modifier<T, E> for CancelToken {
    function apply(self, own plan: Plan<T, E>) -> Plan<T, E> throws never {
        own tokens = plan.cancel_tokens.concat([self]);
        Plan {
            ...plan,
            cancel_tokens: own tokens,
        }
    }
}

builtin function __spawn<T, E>(own plan: Plan<T, E>) -> root.future.Future<T, E> throws never

/// (internal) Rethrows the error of an already-settled failed future without
/// taking ownership of the `tasks` list.
//baml:internal
//baml:trust_me_bro(suspend)
function _rethrow_failed(task: root.future.Future<unknown, unknown>) -> unknown throws unknown {
    `
        bb0: {
            _0 = await _1 -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// (internal) The end of a `scope` that no error is leaving: waits for each of
/// its `tasks`, in the order they were spawned, and throws the error of the
/// first one that failed without anyone having awaited it. A cancelled task
/// did not fail.
///
/// When this throws, an error of a task or this task's own cancellation, tasks
/// may still be running: the compiler calls [`_scope_abandon`] next.
//baml:internal
function _scope_join(tasks: root.future.Future<unknown, unknown>[]) -> void throws unknown {
    for (borrow task in tasks) {
        own _ = root.future.__await_any([task]);
        if (task._failed_unobserved()) {
            own _ = _rethrow_failed(task);
        }
    }
}

/// (internal) The end of a `scope` that an error is leaving: cancels its
/// `tasks` and waits for every one of them. The compiler calls it shielded, as
/// it runs a `defer`, so a cancellation does not cut the wait short.
//baml:internal
function _scope_abandon(tasks: root.future.Future<unknown, unknown>[]) -> void throws never {
    for (borrow task in tasks) {
        own _ = task.cancel();
    }
    for (borrow task in tasks) {
        own _ = root.future.__await_any([task]);
    }
}

/// An opaque, non-numeric identity for a running green thread.
///
/// Unique for the lifetime of the runtime (never reused after a task finishes),
/// stable across `await`, I/O, and helper calls on the same green thread, and
/// fresh on every `spawn` and every host-initiated call into BAML. Cannot be
/// forged or constructed directly; [`TaskId.current`] is the only source.
rust "baml_runtime" class TaskId {
    /// Returns the opaque `TaskId` of the currently executing task.
    //baml:trust_me_bro
    function current() -> TaskId throws never {
        `
            bb0: {
                _0 = heap.task_id_current();
                return;
            }
        `
    }

    implements root.Clone {
        function clone(self) -> Self throws never {
            root.internal.clone_handle(self)
        }
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _task_id_eq(self, other)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            state.write(_task_id_hash(self))
        }
    }

    implements root.ToString {
        function to_string(self) -> string throws never {
            _task_id_to_string(self)
        }
    }
}

//baml:trust_me_bro
function _task_id_eq(lhs: TaskId, rhs: TaskId) -> bool throws never {
    `
        bb0: {
            _0 = heap.task_id_eq(borrow _1, borrow _2);
            return;
        }
    `
}

//baml:trust_me_bro
function _task_id_hash(id: TaskId) -> uint8array throws never {
    `
        bb0: {
            _0 = heap.task_id_hash(borrow _1);
            return;
        }
    `
}

//baml:trust_me_bro
function _task_id_to_string(id: TaskId) -> string throws never {
    `
        bb0: {
            _0 = heap.task_id_to_string(borrow _1);
            return;
        }
    `
}
