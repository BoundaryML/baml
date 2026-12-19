rust "baml_runtime" class CancelToken {
    //baml:trust_me_bro
    function new() -> CancelToken throws never {
        `
            bb0: {
                _0 = heap.cancel_token_new();
                return;
            }
        `
    }

    //baml:trust_me_bro
    function any(tokens: CancelToken[]) -> CancelToken throws never {
        `
            bb0: {
                _0 = heap.cancel_token_any(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function cancel(self) -> int throws never {
        `
            bb0: {
                _0 = heap.cancel_token_cancel(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function is_cancelled(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.cancel_token_is_cancelled(copy _1);
                return;
            }
        `
    }
}

interface Modifier<T, E> {
    type Output = T;
    type Error = E;
    type ApplyError = never;

    function apply(self, plan: Plan<T, E>) -> Plan<Self.Output, Self.Error> throws Self.ApplyError;
}

class Plan<T, E> {
    body: () -> T throws E,
    name: string?,
    semaphores: root.sync.Semaphore[],
    cancel_tokens: CancelToken[],
    root: bool,

    function new(body: () -> T throws E, name: string? = null) -> Plan<T, E> throws never {
        Plan {
            body: body,
            name: name,
            semaphores: [],
            cancel_tokens: [],
            root: false,
        }
    }

    function wrap<Output, Error>(
        self,
        wrapper: (body: () -> T throws E) -> Output throws Error,
    ) -> Plan<Output, Error> throws never {
        let body = self.body;
        Plan<Output, Error> {
            body: () -> Output throws Error { wrapper(body) },
            name: self.name,
            semaphores: self.semaphores,
            cancel_tokens: self.cancel_tokens,
            root: self.root,
        }
    }

    function with<Output, Error, ApplyError>(
        self,
        modifier: Modifier<T, E, Output = Output, Error = Error, ApplyError = ApplyError>,
    ) -> Plan<Output, Error> throws ApplyError {
        modifier.apply(self)
    }
}

class Root {
    function new() -> Root throws never {
        Root {}
    }
}

implement<T, E> Modifier<T, E> for Root {
    function apply(self, plan: Plan<T, E>) -> Plan<T, E> throws never {
        Plan {
            ...plan,
            root: true,
        }
    }
}

implement<T, E> Modifier<T, E> for CancelToken {
    function apply(self, plan: Plan<T, E>) -> Plan<T, E> throws never {
        Plan {
            ...plan,
            cancel_tokens: plan.cancel_tokens.concat([self]),
        }
    }
}

builtin function __spawn<T, E>(plan: Plan<T, E>) -> root.future.Future<T, E> throws never

rust "baml_runtime" class TaskId {
    //baml:trust_me_bro
    function current() -> TaskId throws never {
        `
            bb0: {
                _0 = heap.task_id_current();
                return;
            }
        `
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
            _0 = heap.task_id_eq(copy _1, copy _2);
            return;
        }
    `
}

//baml:trust_me_bro
function _task_id_hash(id: TaskId) -> uint8array throws never {
    `
        bb0: {
            _0 = heap.task_id_hash(copy _1);
            return;
        }
    `
}

//baml:trust_me_bro
function _task_id_to_string(id: TaskId) -> string throws never {
    `
        bb0: {
            _0 = heap.task_id_to_string(copy _1);
            return;
        }
    `
}
