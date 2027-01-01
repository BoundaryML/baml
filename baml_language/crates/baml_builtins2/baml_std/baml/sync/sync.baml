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
///     own provider = baml.sync.Semaphore.new(8);   // at most 8 fetches at once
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
    /// own permit = semaphore.acquire();
    /// defer { permit.release() }
    /// ```
    ///
    /// Waiting is a cancellation checkpoint; taking a free slot is not. A task
    /// cancelled while waiting holds no slot.
    function acquire(self) -> Permit throws never {
        own permit = self._admit();
        own acquired = false;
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
    function apply(self, plan: root.spawn.Plan<T, E>) -> root.spawn.Plan<T, E> throws never {
        root.spawn.Plan {
            ...plan,
            semaphores: plan.semaphores.concat([self]),
        }
    }
}

/// (internal) A semaphore of one slot, used as a lock. It does not re-enter:
/// a holder that takes it again waits forever. [`root.Mutex`] will replace it.
function _lock() -> Semaphore throws never {
    Semaphore.new(1) catch (_) {
        root.errors.InvalidArgument => root.sys.panic("the capacity is positive"),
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
/// backpressure, timeouts, cancellation checkpoints, and `for (own x in ch)`
/// iteration.
///
/// A sent value is given away: whoever receives it owns it. The channel has one
/// owner. When it ends, it closes, and so do the values nobody received.
/// [`Channel.sender`] makes a handle for a task that outlives the owner's block.
class Channel<T> {
    _queue: _Queue<T>,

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
        Channel<T> {
            _queue: _queue_new<T>(capacity),
        }
    }

    /// Creates an unbounded FIFO channel whose buffer grows dynamically.
    /// `send` never suspends, `capacity()` returns `null`, and `is_full()` is
    /// always `false`.
    function unbounded() -> Channel<T> throws never {
        Channel<T> {
            _queue: _queue_new<T>(-1),
        }
    }

    /// Makes a handle that only sends.
    function sender(self) -> Sender<T> throws never {
        Sender<T> {
            _queue: self._queue,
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
        self._queue.send(value)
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
        self._queue.try_send(value)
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
        self._queue.send_timeout(value, timeout)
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
    function recv(self) -> T throws ChannelClosed {
        self._queue.recv()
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
    function try_recv(self) -> T throws ChannelEmpty | ChannelClosed {
        self._queue.try_recv()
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
        self._queue.recv_timeout(timeout)
    }

    /// Closes the channel (idempotent).
    ///
    /// All currently parked senders (and rendezvous offers) wake immediately
    /// with `ChannelClosed`. Already-buffered items remain receivable until
    /// drained, after which parked and future receivers throw `ChannelClosed`.
    function close(self) -> void throws never {
        self._queue.close()
    }

    /// Returns `true` if [`Channel.close`] has been called on this channel.
    function is_closed(self) -> bool throws never {
        self._queue.is_closed()
    }

    /// Returns the number of items currently buffered in this channel.
    function len(self) -> int throws never {
        self._queue.len()
    }

    /// Returns the buffer capacity (`null` for unbounded, `0` for rendezvous,
    /// `n` for bounded).
    function capacity(self) -> int? throws never {
        self._queue.capacity()
    }

    /// Returns `true` if no items are currently buffered.
    function is_empty(self) -> bool throws never {
        self._queue.is_empty()
    }

    /// Returns `true` if the buffer is at capacity (`false` for unbounded;
    /// always `true` for rendezvous `bounded(0)`).
    function is_full(self) -> bool throws never {
        self._queue.is_full()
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

        function next(self) -> T | root.iter.Done throws never {
            self.recv() catch (_) {
                ChannelClosed => root.iter.Done {},
            }
        }
    }

    implements root.Drop {
        function drop(last self) -> void throws never {
            self._queue.close();
            while (!self._queue.is_empty()) {
                root.sys._end(
                    self._queue.try_recv() catch (_) {
                        _ => null,
                    },
                );
            }
        }
    }
}

/// A handle to a [`Channel`] that only sends. Any number of them can exist, and
/// none of them keeps the channel open.
class Sender<T> {
    _queue: _Queue<T>,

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
        self._queue.send(value)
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
        self._queue.try_send(value)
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
        self._queue.send_timeout(value, timeout)
    }

    /// Returns `true` once the channel is closed.
    function is_closed(self) -> bool throws never {
        self._queue.is_closed()
    }

    implements root.Clone {
        function clone(self) -> Self throws never {
            Sender<T> {
                _queue: self._queue,
            }
        }
    }
}

/// (internal) What a [`Channel`] and its [`Sender`]s share.
rust "baml_runtime" class _Queue<T> {
    function send(self, own value: T) -> void throws ChannelClosed {
        if (self._send(value, null) == 2) {
            throw ChannelClosed {
                message: "channel is closed",
            };
        }
    }

    function try_send(self, own value: T) -> void throws ChannelFull | ChannelClosed {
        own st = self._try_send(value);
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

    function send_timeout(self, own value: T, timeout: root.time.Duration) -> void
        throws root.errors.Timeout | ChannelClosed
    {
        own st = self._send(value, timeout.to_nanoseconds());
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
            own cap: int => self.len() >= cap,
        }
    }

    /// (internal) [`_Queue._send_raw`]. A value nobody takes ends here, also when
    /// this task is cancelled while it waits.
    function _send(self, own value: T, timeout_ns: bigint?) -> int throws never {
        own status = 2;
        defer {
            if (status != 0) {
                root.sys._end(value);
            }
        }
        status = self._send_raw(value, timeout_ns);
        status
    }

    /// (internal) [`_Queue._try_send_raw`]. A value nobody takes ends here.
    function _try_send(self, own value: T) -> int throws never {
        own status = self._try_send_raw(value);
        if (status != 0) {
            root.sys._end(value);
        }
        status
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
}

/// (internal) What all handles of one [`root.Mutex`] share. A channel for one
/// value is a place that is empty while somebody has the value.
class _Shared<T> {
    inside: _Queue<T>,
    /// How many handles there are.
    handles: _Queue<int>,
}

/// (internal) A new place with `value` in it.
function _place_of<T>(own value: T) -> _Queue<T> throws never {
    own place = _queue_new<T>(1);
    _put<T>(place, value);
    place
}

/// (internal) Waits until there is a value in `place`, and takes it out.
function _take<T>(place: _Queue<T>) -> T throws never {
    place.recv() catch (_) {
        ChannelClosed => root.sys.panic("nobody closes a place"),
    }
}

/// (internal) Puts `value` into the empty `place`.
function _put<T>(place: _Queue<T>, own value: T) -> void throws never {
    if (place._try_send_raw(value) != 0) {
        root.sys.panic("this place has a value already");
    }
}

/// (internal) Says that this task took the value of `place` and brings it back
/// (`held` is `1`), or that it brings it back now (`0`). The runtime needs it to
/// find tasks that are stuck.
//baml:trust_me_bro
function _hold<T>(place: _Queue<T>, held: int) -> void throws never {
    `
        bb0: {
            _0 = heap.channel_hold(copy _1, copy _2);
            return;
        }
    `
}

/// (internal) Whether this task holds the value of `place`.
//baml:trust_me_bro
function _is_held_here<T>(place: _Queue<T>) -> bool throws never {
    `
        bb0: {
            _0 = heap.channel_is_mine(copy _1);
            return;
        }
    `
}

/// (internal) Allocates a `_Queue<T>` (`capacity < 0` for unbounded).
//baml:trust_me_bro
function _queue_new<T>(capacity: int) -> _Queue<T> throws never {
    `
        let _2: type;
        bb0: {
            _2 = load_type(T);
            _0 = heap.channel_new(copy _1, copy _2);
            return;
        }
    `
}
