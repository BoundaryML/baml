function atomic<R, E>(key: reflect.AnyClass | reflect.AnyClass[], fn: () -> R throws E) -> R
    throws E
{
    let held = _held(key);
    let ticket = _enter(held);
    defer { _exit(held) }
    if (ticket != null) {
        _wait(ticket);
    }
    fn()
}

//baml:trust_me_bro
function _held<K>(key: K) -> K throws never {
    `
        bb0: {
            _0 = heap.sync_held(copy _1);
            return;
        }
    `
}

//baml:trust_me_bro
function _enter(key: reflect.AnyClass | reflect.AnyClass[]) -> Ticket? throws never {
    `
        bb0: {
            _0 = heap.sync_enter(copy _1);
            return;
        }
    `
}

//baml:effects Suspend
//baml:trust_me_bro(suspend)
function _wait(ticket: Ticket) -> null throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call sync_wait(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

rust "baml_runtime" class Ticket {}

//baml:trust_me_bro
function _exit(key: reflect.AnyClass | reflect.AnyClass[]) -> void throws never {
    `
        bb0: {
            _0 = heap.sync_exit(copy _1);
            return;
        }
    `
}

rust "baml_runtime" class Semaphore {
    //baml:trust_me_bro
    function new(capacity: int) -> Semaphore throws root.errors.InvalidArgument {
        `
            bb0: {
                _0 = do_not_use_heap_call semaphore_new(copy _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:trust_me_bro
    function capacity(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_capacity(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function active_count(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_active_count(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function queued_count(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_queued_count(copy _1);
                return;
            }
        `
    }

    function acquire(self) -> Permit throws never {
        let permit = self._admit();
        let acquired = false;
        defer {
            if (!acquired) {
                permit.release()
            }
        }
        if (!_admitted(permit)) {
            _wait_permit(permit);
        }
        acquired = true;
        permit
    }

    function with<R, E>(self, fn: () -> R throws E) -> R throws E {
        let permit = self._admit();
        defer { permit.release() }
        if (!_admitted(permit)) {
            _wait_permit(permit);
        }
        fn()
    }

    //baml:trust_me_bro
    function _admit(self) -> Permit throws never {
        `
            bb0: {
                _0 = heap.semaphore_admit(copy _1);
                return;
            }
        `
    }
}

rust "baml_runtime" class Permit {
    //baml:trust_me_bro
    function release(self) -> void throws never {
        `
            bb0: {
                _0 = heap.permit_release(copy _1);
                return;
            }
        `
    }
}

implement<T, E> root.spawn.Modifier<T, E> for Semaphore {
    function apply(self, plan: root.spawn.Plan<T, E>) -> root.spawn.Plan<T, E> throws never {
        root.spawn.Plan {
            ...plan,
            semaphores: plan.semaphores.concat([self]),
        }
    }
}

//baml:trust_me_bro
function _admitted(permit: Permit) -> bool throws never {
    `
        bb0: {
            _0 = heap.sync_admitted(copy _1);
            return;
        }
    `
}

//baml:effects Suspend
//baml:trust_me_bro(suspend)
function _wait_permit(permit: Permit) -> null throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call sync_wait_permit(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

class ChannelClosed {
    message: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

class ChannelFull {
    message: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

class ChannelEmpty {
    message: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

rust "baml_runtime" class Channel<T> {
    function bounded(capacity: int) -> Channel<T> throws root.errors.InvalidArgument {
        if (capacity < 0) {
            throw root.errors.InvalidArgument {
                message: `Channel capacity must be non-negative, got ${capacity}`,
            };
        }
        _channel_new<T>(capacity)
    }

    function unbounded() -> Channel<T> throws never {
        _channel_new<T>(-1)
    }

    function send(self, value: T) -> void throws ChannelClosed {
        if (self._send_raw(value, null) == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
    }

    function try_send(self, value: T) -> void throws ChannelFull | ChannelClosed {
        let st = self._try_send_raw(value);
        if (st == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
        if (st == 1) {
            throw ChannelFull {
                message: "channel is full",
            };
        }
    }

    function send_timeout(self, value: T, timeout: root.time.Duration) -> void
        throws root.errors.Timeout | ChannelClosed
    {
        let st = self._send_raw(value, timeout.to_nanoseconds());
        if (st == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
        if (st == 1) {
            throw root.errors.Timeout {
                message: "channel send timed out",
                duration: timeout,
                timeout_type: "channel_send",
            };
        }
    }

    //baml:effects Suspend
    //baml:trust_me_bro(suspend)
    function recv(self) -> T throws ChannelClosed {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_recv(copy _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:trust_me_bro
    function try_recv(self) -> T throws ChannelEmpty | ChannelClosed {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_try_recv(copy _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    function recv_timeout(self, timeout: root.time.Duration) -> T
        throws root.errors.Timeout | ChannelClosed
    {
        self._recv_timeout_raw(timeout.to_nanoseconds(), timeout)
    }

    //baml:trust_me_bro
    function close(self) -> void throws never {
        `
            bb0: {
                _0 = heap.channel_close(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function is_closed(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.channel_is_closed(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function len(self) -> int throws never {
        `
            bb0: {
                _0 = heap.channel_len(copy _1);
                return;
            }
        `
    }

    //baml:trust_me_bro
    function capacity(self) -> int? throws never {
        `
            bb0: {
                _0 = heap.channel_capacity(copy _1);
                return;
            }
        `
    }

    function is_empty(self) -> bool throws never {
        self.len() == 0
    }

    function is_full(self) -> bool throws never {
        match (self.capacity()) {
            null => false,
            let cap: int => self.len() >= cap,
        }
    }

    //baml:trust_me_bro
    function _try_send_raw(self, value: T) -> int throws never {
        `
            bb0: {
                _0 = heap.channel_try_send(copy _1, copy _2);
                return;
            }
        `
    }

    //baml:effects Suspend
    //baml:trust_me_bro(suspend)
    function _send_raw(self, value: T, timeout_ns: bigint?) -> int throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_send(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:effects Suspend
    //baml:trust_me_bro(suspend)
    function _recv_timeout_raw(self, timeout_ns: bigint?, duration: root.time.Duration) -> T
        throws root.errors.Timeout | ChannelClosed
    {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_recv_timeout(copy _1, copy _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    implements root.iter.Iterable {
        type Item = T;
        type Error = never;

        function iter(self) -> root.iter.Iterator<Item = T, Error = never> throws never {
            self
        }
    }

    implements root.iter.Iterator {
        type Item = T;
        type Error = never;

        function next(self) -> T | root.iter.Done throws never {
            self.recv() catch (_) {
                ChannelClosed => root.iter.Done {},
            }
        }
    }
}

//baml:trust_me_bro
function _channel_new<T>(capacity: int) -> Channel<T> throws never {
    `
        let _2: type;
        bb0: {
            _2 = load_type(T);
            _0 = heap.channel_new(copy _1, copy _2);
            return;
        }
    `
}
