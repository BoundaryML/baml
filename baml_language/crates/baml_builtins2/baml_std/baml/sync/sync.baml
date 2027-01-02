//! Synchronization between tasks: `Semaphore` to cap how many holders run at
//! once, `Channel` to pass values between them.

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
                _0 = heap.semaphore_capacity(borrow _1);
                return;
            }
        `
    }

    /// How many slots are held right now.
    //baml:trust_me_bro
    function active_count(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_active_count(borrow _1);
                return;
            }
        `
    }

    /// How many holders are waiting for a slot right now.
    //baml:trust_me_bro
    function queued_count(self) -> int throws never {
        `
            bb0: {
                _0 = heap.semaphore_queued_count(borrow _1);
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
        own permit = self._admit();
        own guard = root.internal.clone_handle(permit);
        own acquired = false;
        // Armed before the wait, so a wait that ends in cancellation leaves
        // the queue, or gives back a slot that raced it.
        defer {
            if (!acquired) {
                guard.release()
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
    function with<R, E>(self, fn: once () -> R throws E) -> R throws E {
        own permit = self._admit();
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
                _0 = heap.semaphore_admit(borrow _1);
                return;
            }
        `
    }

    implements root.Clone {
        /// Returns another handle to the same semaphore.
        function clone(self) -> Self throws never {
            root.internal.clone_handle(self)
        }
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
                _0 = heap.permit_release(borrow _1);
                return;
            }
        `
    }
}

implement<T, E> root.spawn.Modifier<T, E> for Semaphore {
    function apply(self, own plan: root.spawn.Plan<T, E>) -> root.spawn.Plan<T, E> throws never {
        own sems = plan.semaphores.concat([self]);
        root.spawn.Plan {
            ...plan,
            semaphores: own sems,
        }
    }
}

//baml:trust_me_bro
function _admitted(permit: Permit) -> bool throws never {
    `
        bb0: {
            _0 = heap.sync_admitted(borrow _1);
            return;
        }
    `
}

//baml:trust_me_bro(suspend)
function _wait_permit(permit: Permit) -> null throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call sync_wait_permit(borrow _1) -> [bb1];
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

/// A mutual-exclusion lock guarding a value of type `T` for safe shared
/// mutation across tasks.
///
/// Tasks holding a look at a `Mutex<T>` can call `with(f)` to acquire exclusive
/// mutable access to the guarded value for the duration of `f`; the lock
/// releases automatically when `f` finishes (returning, throwing, panicking, or
/// being cancelled). Cloning a `Mutex<T>` returns another handle to the same lock.
rust "baml_runtime" class Mutex<T> {
    /// Creates a new mutex guarding `value`.
    function new(own value: T) -> Mutex<T> throws never {
        _mutex_new<T>(own value)
    }

    /// Acquires the mutex, invokes `f` with exclusive mutable access to the
    /// guarded value, and releases the mutex however `f` exits.
    ///
    /// # Throws
    ///
    /// Whatever `f` throws, after releasing the mutex.
    function with<R, E>(self, f: once (mut T) -> R throws E) -> R throws E {
        self._lock();
        defer { self._unlock(); }
        borrow mut inner = self._slot();
        f(mut inner)
    }

    //baml:internal
    //baml:trust_me_bro(suspend)
    function _lock(self) -> void throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call mutex_lock(borrow _1) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:internal
    //baml:trust_me_bro
    function _unlock(self) -> void throws never {
        `
            bb0: {
                _0 = heap.mutex_unlock(borrow _1);
                return;
            }
        `
    }

    //baml:internal
    //baml:trust_me_bro
    function _slot(self) -> T lends mut { self } throws never {
        `
            bb0: {
                _0 = heap.slot_ref_new_mutex(borrow _1);
                _0 = heap.mark_borrowed(borrow _0);
                lend _0;
            }
        `
    }

    implements root.Clone {
        /// Returns another handle to the same mutex.
        //baml:trust_me_bro
        function clone(self) -> Self throws never {
            `
                bb0: {
                    _0 = heap.mutex_clone(borrow _1);
                    return;
                }
            `
        }
    }
}

/// A sending handle to a [`Channel`].
class Sender<T> {
    _ch: Channel<T>,

    /// Sends `value` into the underlying channel, giving up ownership of it.
    ///
    /// # Throws
    ///
    /// `ChannelClosed` if the channel is closed before `value` is accepted.
    function send(self, own value: T) -> void throws ChannelClosed {
        self._ch.send(own value);
    }

    implements root.Clone {
        /// Returns another sending handle to the same channel.
        function clone(self) -> Self throws never {
            self._ch._sender_inc();
            Sender<T> { _ch: self._ch.clone() }
        }
    }

    implements root.Drop {
        /// Decrements the active sender count, closing the channel when the
        /// last [`Sender`] is dropped.
        function drop(last self) -> void throws never {
            self._ch._sender_dec();
        }
    }
}

/// A FIFO multi-producer, multi-consumer channel supporting bounded,
/// rendezvous (`capacity == 0`), and unbounded modes with cooperative
/// backpressure, timeouts, cancellation checkpoints, and `for (let x in ch)`
/// iteration.
///
/// Like [`Semaphore`], `Channel<T>` is an opaque handle: cloning a [`Sender`]
/// shares the underlying channel rather than copying its buffer.
rust "baml_runtime" class Channel<T> {
    /// Creates a new unbounded FIFO channel.
    function new() -> Channel<T> throws never {
        Channel.unbounded()
    }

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

    /// Returns a [`Sender`] handle for sending values into this channel.
    function sender(self) -> Sender<T> throws never {
        self._sender_inc();
        Sender<T> { _ch: self.clone() }
    }

    implements root.Clone {
        /// Returns another handle to the same channel.
        //baml:trust_me_bro
        function clone(self) -> Self throws never {
            `
                bb0: {
                    _0 = heap.channel_clone(borrow _1);
                    return;
                }
            `
        }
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
    function send(self, own value: T) -> void throws ChannelClosed {
        if (self._send_raw(value, null) == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
        _forget<T>(own value);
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
    function try_send(self, own value: T) -> void throws ChannelFull | ChannelClosed {
        own st = self._try_send_raw(value);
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
        _forget<T>(own value);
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
    function send_timeout(self, own value: T, timeout: root.time.Duration) -> void
        throws root.errors.Timeout | ChannelClosed
    {
        own st = self._send_raw(value, timeout.to_nanoseconds());
        if (st == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
        if (st == 1) {
            throw root.errors.Timeout {
                message: "channel send timed out",
                duration: timeout.clone(),
                timeout_type: "channel_send",
            };
        }
        _forget<T>(own value);
    }

    /// Receives the next item from the channel asynchronously, returning a
    /// future that resolves to the received value or throws `ChannelClosed`.
    function receive(self) -> root.future.Future<T, ChannelClosed> throws never {
        own ch = self.clone();
        root.internal.spawn_future(own () -> T throws ChannelClosed |own ch| { ch.recv() })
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
    //baml:trust_me_bro(suspend)
    function recv(self) -> T throws ChannelClosed {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_recv(borrow _1) -> [bb1];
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
                _0 = do_not_use_heap_call channel_try_recv(borrow _1) -> [bb1];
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
                _0 = heap.channel_close(borrow _1);
                return;
            }
        `
    }

    /// Returns `true` if [`Channel.close`] has been called on this channel.
    //baml:trust_me_bro
    function is_closed(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.channel_is_closed(borrow _1);
                return;
            }
        `
    }

    /// Returns the number of items currently buffered in this channel.
    //baml:trust_me_bro
    function len(self) -> int throws never {
        `
            bb0: {
                _0 = heap.channel_len(borrow _1);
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
                _0 = heap.channel_capacity(borrow _1);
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
            borrow cap: int => self.len() >= cap,
        }
    }

    /// (internal) Increments the active [`Sender`] handle count for this channel.
    //baml:internal
    //baml:trust_me_bro
    function _sender_inc(self) -> void throws never {
        `
            bb0: {
                _0 = heap.channel_sender_inc(borrow _1);
                return;
            }
        `
    }

    /// (internal) Decrements the active [`Sender`] handle count, closing the
    /// channel when it reaches zero.
    //baml:internal
    //baml:trust_me_bro
    function _sender_dec(self) -> void throws never {
        `
            bb0: {
                _0 = heap.channel_sender_dec(borrow _1);
                return;
            }
        `
    }

    /// (internal) Non-suspending send returning status (`0` = ok, `1` = full, `2` = closed).
    //baml:internal
    //baml:trust_me_bro
    function _try_send_raw(self, value: T) -> int throws never {
        `
            bb0: {
                _0 = heap.channel_try_send(borrow _1, borrow _2);
                return;
            }
        `
    }

    /// (internal) Suspending send returning status (`0` = ok, `1` = timed out, `2` = closed).
    //baml:internal
    //baml:trust_me_bro(suspend)
    function _send_raw(self, value: T, timeout_ns: bigint?) -> int throws never {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_send(borrow _1, borrow _2, copy _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    //baml:trust_me_bro(suspend)
    function _recv_timeout_raw(self, timeout_ns: bigint?, duration: root.time.Duration) -> T
        throws root.errors.Timeout | ChannelClosed
    {
        `
            bb0: {
                _0 = do_not_use_heap_call channel_recv_timeout(borrow _1, copy _2, borrow _3) -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    implements root.iter.Iterable {
        type Item = T;
        type Error = never;

        function iter(own self) -> root.iter.Iterator<Item = T, Error = never> throws never {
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

/// (internal) Consumes ownership of `value` without running its drop hook.
//baml:internal
//baml:trust_me_bro
function _forget<T>(own value: T) -> void throws never {
    `
        bb0: {
            _0 = const null;
            return;
        }
    `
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

/// (internal) Allocates a `Mutex<T>` guarding `value`.
//baml:trust_me_bro
function _mutex_new<T>(own value: T) -> Mutex<T> throws never {
    `
        let _2: type;
        bb0: {
            _2 = load_type(T);
            _0 = heap.mutex_new(own _1, copy _2);
            return;
        }
    `
}
