//! Synchronization between tasks: `atomic` to guard an object's own state,
//! `Semaphore` to cap how many holders run at once.

/// Runs `fn` while holding `key`, and returns what it returns.
///
/// Only one task at a time runs an `atomic` block on a given key; others
/// calling `atomic` with the same key wait their turn, in the order they
/// arrived. Blocks on different keys never wait for each other. A task already
/// inside an `atomic` block on a key (one nested in another, however many calls
/// apart) enters again without waiting, and the key is released when the
/// outermost block exits. A spawned task is a different task: it does not share
/// its spawner's hold.
///
/// Only other `atomic` blocks on the same key are excluded; code that reads or
/// writes the object outside such a block is not protected. Objects reachable
/// from `key` are not locked with it.
///
/// A key is a class instance, compared by identity: every reference to one
/// object is the same key, and two objects with equal fields are different
/// keys. A value that passes through a host SDK comes back as a copy, which is
/// a new object and so a new key.
///
/// A list holds every instance in it together. The block waits, holding none
/// of them, until it can take all of them at once, so blocks naming the same
/// objects in different orders take turns instead of deadlocking. Instances
/// the task already holds are re-entered at once and stay held while it waits
/// for the rest. The list is copied on entry: changing it inside `fn` does not
/// change what is held.
///
/// `fn` runs once, in the calling task. The key is released however `fn` exits:
/// returning, throwing, panicking or being cancelled. Writes `fn` made before
/// exiting are kept, not rolled back. Waiting for the key is a cancellation
/// checkpoint; taking a free key, or re-entering a held one, is not. The key
/// stays held while `fn` awaits or does I/O.
///
/// # Parameters
///
/// - `key`: the object to hold, or a list of objects to hold together.
///   A typed list like `Account[]` passes as
///   `accounts.map((a) -> reflect.AnyClass { a })`.
/// - `fn`: what to run while holding it.
///
/// # Returns
///
/// What `fn` returns.
///
/// # Throws
///
/// Whatever `fn` throws, after releasing the key.
///
/// # Examples
///
/// ```baml
/// class Account {
///     balance: int,
///
///     function deposit(self, amount: int) -> void {
///         baml.sync.atomic(self, () -> void {
///             self.balance += amount;
///         })
///     }
/// }
///
/// // Two transfers in opposite directions take turns.
/// function transfer(from: Account, to: Account, amount: int) -> bool {
///     baml.sync.atomic([from, to], () -> bool {
///         if (from.balance < amount) {
///             return false;
///         }
///         from.deposit(-amount);   // this task holds `from`: enters at once
///         to.deposit(amount);
///         true
///     })
/// }
/// ```
function atomic<R, E>(key: reflect.AnyClass | reflect.AnyClass[], fn: () -> R throws E) -> R
    throws E
{
    let held = _held(key);
    let ticket = _enter(held);
    // Armed before the wait, so a wait that ends in cancellation still runs
    // it; `_exit` releases only keys this task holds.
    defer { _exit(held) }
    if (ticket != null) {
        _wait(ticket);
    }
    fn()
}

/// (internal) `key` itself, or a copy of a list key: what the block holds,
/// whatever `fn` does to the list.
//baml:trust_me_bro
function _held<K>(key: K) -> K throws never {
    `
        bb0: {
            _0 = heap.sync_held(copy _1);
            return;
        }
    `
}

/// (internal) Takes `key`'s objects, or re-enters those this task holds;
/// returns null. When another task holds any of the rest, queues this one and
/// returns its place in line.
//baml:trust_me_bro
function _enter(key: reflect.AnyClass | reflect.AnyClass[]) -> Ticket? throws never {
    `
        bb0: {
            _0 = heap.sync_enter(copy _1);
            return;
        }
    `
}

/// (internal) Waits until the keys queued for by `_enter` are this task's.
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

/// (internal) A task's place in line for the keys `_enter` queued it for.
rust "baml_runtime" class Ticket {}

/// (internal) Undoes one `_enter` of `key` by this task.
//baml:trust_me_bro
function _exit(key: reflect.AnyClass | reflect.AnyClass[]) -> void throws never {
    `
        bb0: {
            _0 = heap.sync_exit(copy _1);
            return;
        }
    `
}

/// A pool of `capacity` slots: at most that many holders run at once.
///
/// A slot is taken by a task spawned `with` the semaphore, for the whole task,
/// or by `acquire` or `with` inside a running task. Holders over the cap wait
/// in line, in the order they arrived; a waiting holder can be cancelled.
///
/// Slots have no owner, so a holder never re-enters: every `acquire` or `with`
/// takes a slot of its own, and any task may release a permit. A `with` nested
/// inside another on the same semaphore (in one task, or in a task spawned
/// `with` it) takes a second slot, so once outer blocks hold every slot, every
/// inner one waits forever. A spawn with several semaphores starts once every
/// one has a free slot, and holds none of them while it waits; `with` calls
/// nested in each other take theirs one at a time.
///
/// # Examples
///
/// ```baml
/// function fetch_all(urls: string[]) -> string[] {
///     let provider = baml.sync.Semaphore.new(8);   // at most 8 fetches at once
///     await baml.future.all(urls.map((url) -> {
///         spawn with provider { baml.http.fetch(url).text() }
///     }))
/// }
/// ```
rust "baml_runtime" class Semaphore {
    /// Creates a semaphore with `capacity` free slots.
    ///
    /// # Throws
    ///
    /// `InvalidArgument` if `capacity` is not positive.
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

    /// How many slots this semaphore has.
    //baml:trust_me_bro
    function capacity(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_capacity(copy _1);
                return;
            }
        `
    }

    /// How many slots are held right now.
    //baml:trust_me_bro
    function active_count(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_active_count(copy _1);
                return;
            }
        `
    }

    /// How many holders are waiting for a slot right now.
    //baml:trust_me_bro
    function queued_count(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_queued_count(copy _1);
                return;
            }
        `
    }

    /// Waits for a free slot, and returns the permit that releases it.
    ///
    /// Release it with `defer` right away, so every exit releases it:
    ///
    /// ```baml
    /// let permit = semaphore.acquire();
    /// defer { permit.release() }
    /// ```
    ///
    /// Waiting is a cancellation checkpoint; taking a free slot is not. A task
    /// cancelled while waiting holds no slot.
    function acquire(self) -> Permit throws never {
        let permit = self._admit();
        let acquired = false;
        // Armed before the wait, so a wait that ends in cancellation leaves
        // the queue, or gives back a slot that raced it.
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

    /// Runs `fn` while holding a slot, and returns what it returns.
    ///
    /// The slot is released however `fn` exits: returning, throwing, panicking
    /// or being cancelled.
    ///
    /// # Throws
    ///
    /// Whatever `fn` throws, after releasing the slot.
    function with<R, E>(self, fn: () -> R throws E) -> R throws E {
        let permit = self._admit();
        defer { permit.release() }
        if (!_admitted(permit)) {
            _wait_permit(permit);
        }
        fn()
    }

    /// (internal) Takes a free slot, or queues for one, and returns the
    /// permit for it.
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

/// One slot of a [`Semaphore`], from `Semaphore.acquire`.
///
/// Any task may release it. A permit nobody can release any more (dropped
/// without `release`) gives its slot back when it is garbage collected, which
/// can be much later.
rust "baml_runtime" class Permit {
    /// Releases this slot, or withdraws it from the queue if it has not been
    /// granted yet. Releasing it again does nothing.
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
    function apply(self, move plan: root.spawn.Plan<T, E>) -> root.spawn.Plan<T, E> throws never {
        root.spawn.Plan {
            ...plan,
            semaphores: plan.semaphores.concat([self]),
        }
    }
}

/// (internal) Whether the permit from `Semaphore._admit` has its slot.
//baml:trust_me_bro
function _admitted(permit: Permit) -> bool throws never {
    `
        bb0: {
            _0 = heap.sync_admitted(copy _1);
            return;
        }
    `
}

/// (internal) Waits until the permit from `Semaphore._admit` has its slot.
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

/// Thrown when sending on a closed [`Channel`], or receiving from a closed and
/// drained [`Channel`].
class ChannelClosed {
    message: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

/// Thrown by [`Channel.try_send`] when the channel buffer is full (or a
/// rendezvous channel has no waiting receiver).
class ChannelFull {
    message: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

/// Thrown by [`Channel.try_recv`] when the channel has no buffered item (or a
/// rendezvous channel has no waiting sender).
class ChannelEmpty {
    message: string,

    implements root.ToString {
        function to_string(self) -> string throws never {
            self.message
        }
    }
}

/// A FIFO multi-producer, multi-consumer channel supporting bounded,
/// rendezvous (`capacity == 0`), and unbounded modes with cooperative
/// backpressure, timeouts, cancellation checkpoints, and `for (let x in ch)`
/// iteration.
///
/// Like [`Semaphore`], `Channel<T>` is an opaque handle: `baml.deep_copy(ch)`
/// shares the underlying channel rather than copying its buffer.
rust "baml_runtime" class Channel<T> {
    /// Creates a bounded FIFO channel holding up to `capacity` buffered items.
    ///
    /// - `capacity >= 1`: buffers up to `capacity` items before `send` suspends.
    /// - `capacity == 0`: rendezvous (unbuffered) channel where `send` and `recv`
    ///   hand off directly to each other.
    ///
    /// # Throws
    ///
    /// `baml.errors.InvalidArgument` if `capacity < 0`.
    function bounded(capacity: int) -> Channel<T> throws root.errors.InvalidArgument {
        if (capacity < 0) {
            throw root.errors.InvalidArgument {
                message: `Channel capacity must be non-negative, got ${capacity}`,
            };
        }
        _channel_new<T>(capacity)
    }

    /// Creates an unbounded FIFO channel whose buffer grows dynamically.
    /// `send` never suspends, `capacity()` returns `null`, and `is_full()` is
    /// always `false`.
    function unbounded() -> Channel<T> throws never {
        _channel_new<T>(-1)
    }

    /// Sends `value` into the channel, suspending if full (or waiting for a
    /// receiver on a rendezvous channel).
    ///
    /// Parking is a cancellation checkpoint (`baml.panics.Cancelled`); taking an
    /// immediately available slot or receiver is not.
    ///
    /// # Throws
    ///
    /// `ChannelClosed` if the channel is closed before `value` is accepted.
    function send(self, value: T) -> void throws ChannelClosed {
        if (self._send_raw(value, null) == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
    }

    /// Attempts to send `value` without suspending.
    ///
    /// On a rendezvous channel (`capacity == 0`), succeeds only if a receiver is
    /// already waiting.
    ///
    /// # Throws
    ///
    /// - `ChannelClosed` if the channel is closed.
    /// - `ChannelFull` if the buffer is full (or no receiver is waiting on a
    ///   rendezvous channel).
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

    /// Sends `value` into the channel, waiting at most `timeout`.
    ///
    /// Non-positive timeouts check the non-blocking path first and throw
    /// `ChannelClosed` if closed or `baml.errors.Timeout` otherwise without
    /// suspending.
    ///
    /// # Throws
    ///
    /// - `ChannelClosed` if the channel is closed.
    /// - `baml.errors.Timeout` (`timeout_type = "channel_send"`) if `timeout`
    ///   elapses before `value` is accepted.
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

    /// Receives the next item from the channel in FIFO order, suspending if
    /// empty.
    ///
    /// Parking is a cancellation checkpoint (`baml.panics.Cancelled`); taking an
    /// immediately available item is not.
    ///
    /// # Throws
    ///
    /// `ChannelClosed` once the channel is closed and all buffered items have
    /// been drained.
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

    /// Attempts to receive the next item without suspending.
    ///
    /// On a rendezvous channel (`capacity == 0`), succeeds only if a sender is
    /// already waiting.
    ///
    /// # Throws
    ///
    /// - `ChannelClosed` if the channel is closed and empty.
    /// - `ChannelEmpty` if the channel is open and no item is immediately
    ///   available.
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

    /// Receives the next item from the channel, waiting at most `timeout`.
    ///
    /// Non-positive timeouts check the non-blocking path first and throw
    /// `ChannelClosed` if closed and empty or `baml.errors.Timeout` otherwise
    /// without suspending.
    ///
    /// # Throws
    ///
    /// - `ChannelClosed` if the channel is closed and drained empty.
    /// - `baml.errors.Timeout` (`timeout_type = "channel_recv"`) if `timeout`
    ///   elapses before an item arrives.
    function recv_timeout(self, timeout: root.time.Duration) -> T
        throws root.errors.Timeout | ChannelClosed
    {
        self._recv_timeout_raw(timeout.to_nanoseconds(), timeout)
    }

    /// Closes the channel (idempotent).
    ///
    /// All currently parked senders (and rendezvous offers) wake immediately
    /// with `ChannelClosed`. Already-buffered items remain receivable until
    /// drained, after which parked and future receivers throw `ChannelClosed`.
    //baml:trust_me_bro
    function close(self) -> void throws never {
        `
            bb0: {
                _0 = heap.channel_close(copy _1);
                return;
            }
        `
    }

    /// Returns `true` if [`Channel.close`] has been called on this channel.
    //baml:trust_me_bro
    function is_closed(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.channel_is_closed(copy _1);
                return;
            }
        `
    }

    /// Returns the number of items currently buffered in this channel.
    //baml:trust_me_bro
    function len(self) -> int throws never {
        `
            bb0: {
                _0 = heap.channel_len(copy _1);
                return;
            }
        `
    }

    /// Returns the buffer capacity (`null` for unbounded, `0` for rendezvous,
    /// `n` for bounded).
    //baml:trust_me_bro
    function capacity(self) -> int? throws never {
        `
            bb0: {
                _0 = heap.channel_capacity(copy _1);
                return;
            }
        `
    }

    /// Returns `true` if no items are currently buffered.
    function is_empty(self) -> bool throws never {
        self.len() == 0
    }

    /// Returns `true` if the buffer is at capacity (`false` for unbounded;
    /// always `true` for rendezvous `bounded(0)`).
    function is_full(self) -> bool throws never {
        match (self.capacity()) {
            null => false,
            let cap: int => self.len() >= cap,
        }
    }

    /// (internal) Non-suspending send returning status (`0` = ok, `1` = full, `2` = closed).
    //baml:trust_me_bro
    function _try_send_raw(self, value: T) -> int throws never {
        `
            bb0: {
                _0 = heap.channel_try_send(copy _1, copy _2);
                return;
            }
        `
    }

    /// (internal) Suspending send returning status (`0` = ok, `1` = timed out, `2` = closed).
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

    /// (internal) Suspending recv with deadline, throwing `Timeout` or `ChannelClosed` on error.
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

    /// Iterates items from the channel until closed and drained.
    ///
    /// As with all `baml.iter.Iterator` implementations, `baml.iter.Done` is
    /// reserved as the end-of-stream sentinel; use `recv()` / `try_recv()`
    /// directly when sending `baml.iter.Done` values through a channel.
    implements root.iter.Iterator {
        type Item = T;
        type Error = never;

        function next(mut self) -> T | root.iter.Done throws never {
            self.recv() catch (_) {
                ChannelClosed => root.iter.Done {},
            }
        }
    }
}

/// (internal) Allocates a `Channel<T>` (`capacity < 0` for unbounded).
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

/// Exclusive mutable access to an owned `T` shared across tasks.
///
/// `Mutex<T>` is a shared handle (like [`Semaphore`]): copying or cloning a
/// `Mutex<T>` shares the same underlying lock and value. Access is mutually
/// exclusive and non-reentrant; `with` holds the lock across `fn` and releases
/// it however `fn` exits (returning, throwing, panicking, or being cancelled).
class Mutex<T> {
    _sem: Semaphore,
    _value: T,

    /// Creates a new mutex owning `value`.
    function new(move value: T) -> Mutex<T> throws never {
        let sem = Semaphore.new(1) catch (_) {
            _ => root.sys.panic("Mutex: Semaphore.new(1) failed"),
        };
        Mutex<T> {
            _sem: sem,
            _value: value,
        }
    }

    /// Runs `fn` with exclusive mutable access to the inner value and returns
    /// what `fn` returns. The lock is released however `fn` exits.
    function with<R, E>(self, fn: (mut T) -> R throws E) -> R throws E {
        self._sem.with(() -> R throws E {
            let val = self._get();
            defer {
                self._set(move val);
            }
            fn(mut val)
        })
    }

    /// Replaces the inner value with `value`.
    function set(self, move value: T) -> void throws never {
        self._sem.with(() -> void throws never {
            self._set(move value);
        })
    }

    /// Replaces the inner value with `value` and returns the previous value.
    function replace(self, move value: T) -> T throws never {
        self._sem.with(() -> T throws never {
            let old = self._get();
            self._set(move value);
            old
        })
    }

    //baml:trust_me_bro
    function _get(self) -> T throws never {
        `
            bb0: {
                _0 = copy _1.1;
                return;
            }
        `
    }

    //baml:trust_me_bro
    function _set(self, move value: T) -> void throws never {
        `
            bb0: {
                _1.1 = copy _2;
                _0 = const null;
                return;
            }
        `
    }
}
