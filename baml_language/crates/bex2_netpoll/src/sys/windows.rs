//! Windows backend: `mio`, which asks the socket driver (AFD) for readiness through an I/O
//! completion port.
//!
//! - AFD reports a direction once and then stays silent until it is asked again. So whoever
//!   gets `WouldBlock` has to call [`SysPoller::rearm`], which
//!   [`crate::InFlightGuard::clear_ready_if_gen`] does. Whoever waits without having tried
//!   calls [`crate::InFlightGuard::rearm`].
//! - One thread at a time waits for events, on behalf of all. The others wait on a condition
//!   variable until they are woken or the first one leaves, and then one takes its place.
//! - Child processes cannot be registered. `std_process` looks for their exit itself.

use std::{
    collections::HashMap,
    io,
    os::windows::io::{FromRawSocket, IntoRawSocket, RawSocket},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, TryLockError},
    time::{Duration, Instant},
};

use mio::net::TcpStream;

use super::{Interest, ProcRegOutcome, SysEvent};

/// The token of [`Shared::interrupt`]. A descriptor's token is never 0.
const INTERRUPT: mio::Token = mio::Token(0);

const EVENT_CAPACITY: usize = 128;

pub(crate) struct SysPoller {
    port: Mutex<Port>,
    registry: mio::Registry,
    /// All registered sockets, which this owns. The type stands for any kind of socket:
    /// `mio` needs one to register.
    sockets: RwLock<HashMap<i64, TcpStream>>,
    shared: Arc<Shared>,
}

struct Port {
    poll: mio::Poll,
    events: mio::Events,
}

struct Shared {
    waiting: Mutex<Waiting>,
    changed: Condvar,
    /// Ends the wait of the thread that polls.
    interrupt: mio::Waker,
}

#[derive(Default)]
struct Waiting {
    /// The [`SysWaker::id`] of the thread that waits for events, if one does.
    polling: Option<u64>,
    /// The wakers with a wake that no `poll_blocking` has seen yet.
    woken: Vec<u64>,
    next_id: u64,
}

impl Waiting {
    fn take_wake(&mut self, id: u64) -> bool {
        let at = self.woken.iter().position(|&woken| woken == id);
        at.map(|at| self.woken.swap_remove(at)).is_some()
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One blocking poller's private wake source.
pub(crate) struct SysWaker {
    id: u64,
    shared: Arc<Shared>,
}

impl SysWaker {
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn new(poller: &SysPoller) -> io::Result<Self> {
        let shared = Arc::clone(&poller.shared);
        let mut waiting = shared.lock();
        waiting.next_id += 1;
        let id = waiting.next_id;
        drop(waiting);
        Ok(Self { id, shared })
    }

    pub(crate) fn wake(&self) {
        let mut waiting = self.shared.lock();
        if waiting.woken.contains(&self.id) {
            return;
        }
        waiting.woken.push(self.id);
        if waiting.polling == Some(self.id) {
            let _ = self.shared.interrupt.wake();
        } else {
            self.shared.changed.notify_all();
        }
    }
}

impl Drop for SysWaker {
    fn drop(&mut self) {
        self.shared.lock().take_wake(self.id);
    }
}

impl SysPoller {
    pub(crate) fn new() -> io::Result<Self> {
        let poll = mio::Poll::new()?;
        let registry = poll.registry().try_clone()?;
        let interrupt = mio::Waker::new(&registry, INTERRUPT)?;
        Ok(Self {
            port: Mutex::new(Port {
                poll,
                events: mio::Events::with_capacity(EVENT_CAPACITY),
            }),
            registry,
            sockets: RwLock::default(),
            shared: Arc::new(Shared {
                waiting: Mutex::default(),
                changed: Condvar::new(),
                interrupt,
            }),
        })
    }

    /// Takes over the socket `fd`, which must be in non-blocking mode, unless this fails.
    pub(crate) fn register_fd(&self, fd: i64, token: u64, interest: Interest) -> io::Result<()> {
        let interest = match interest {
            Interest::ReadOnly => mio::Interest::READABLE,
            Interest::WriteOnly => mio::Interest::WRITABLE,
            Interest::ReadWrite => mio::Interest::READABLE | mio::Interest::WRITABLE,
        };
        // SAFETY: the caller hands over a socket that it owns.
        let mut socket = unsafe { TcpStream::from_raw_socket(fd as RawSocket) };
        // The lock is held so that an event cannot lead to a `rearm` that finds nothing.
        let mut sockets = self.sockets.write().unwrap_or_else(PoisonError::into_inner);
        if let Err(e) = self
            .registry
            .register(&mut socket, mio::Token(token as usize), interest)
        {
            let _ = socket.into_raw_socket();
            return Err(e);
        }
        sockets.insert(fd, socket);
        Ok(())
    }

    /// Asks for the next readiness of the socket `fd`, after an operation on it returned
    /// `WouldBlock`. If it is ready by now, that is reported at once.
    pub(crate) fn rearm(&self, fd: i64) {
        let sockets = self.sockets.read().unwrap_or_else(PoisonError::into_inner);
        if let Some(socket) = sockets.get(&fd) {
            // `mio` does this for operations that go through it.
            let _ = socket.try_io(|| Err::<(), _>(io::ErrorKind::WouldBlock.into()));
        }
    }

    /// Unregisters the socket `fd` and closes it.
    pub(crate) fn deregister_fd(&self, fd: i64) {
        let socket = self
            .sockets
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&fd);
        if let Some(mut socket) = socket {
            let _ = self.registry.deregister(&mut socket);
        }
    }

    #[expect(clippy::unused_self, reason = "same signature on every target")]
    pub(crate) fn register_proc_exit(&self, _pid: u32, _token: u64) -> io::Result<ProcRegOutcome> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bex2_netpoll cannot wait for processes on Windows",
        ))
    }

    #[expect(clippy::unused_self, reason = "same signature on every target")]
    pub(crate) fn deregister_proc(&self, _pid: u32) {}

    /// Blocks until a socket event, `waker.wake()` or the timeout, then collects events.
    ///
    /// A wake sent before this call is kept in `waker` and makes it return immediately.
    pub(crate) fn poll_blocking(
        &self,
        waker: &SysWaker,
        timeout_ns: u64,
        out: &mut [SysEvent],
    ) -> io::Result<usize> {
        let deadline = deadline(timeout_ns);
        let mut waiting = self.shared.lock();
        loop {
            if waiting.take_wake(waker.id) {
                return Ok(0);
            }
            if waiting.polling.is_none() {
                break;
            }
            waiting = match remaining(deadline) {
                None => self
                    .shared
                    .changed
                    .wait(waiting)
                    .unwrap_or_else(PoisonError::into_inner),
                Some(Duration::ZERO) => return Ok(0),
                Some(left) => {
                    self.shared
                        .changed
                        .wait_timeout(waiting, left)
                        .unwrap_or_else(PoisonError::into_inner)
                        .0
                }
            };
        }
        waiting.polling = Some(waker.id);
        drop(waiting);

        let mut port = self.port.lock().unwrap_or_else(PoisonError::into_inner);
        // A `poll` that held the port until now may have taken the interrupt.
        let woken = self.shared.lock().woken.contains(&waker.id);
        let timeout = if woken {
            Some(Duration::ZERO)
        } else {
            remaining(deadline)
        };
        let result = port.collect(timeout, out);
        drop(port);

        let mut waiting = self.shared.lock();
        waiting.polling = None;
        waiting.take_wake(waker.id);
        self.shared.changed.notify_all();
        result
    }

    /// Collects events for at most `timeout_ns`. Leaves them to the thread in
    /// [`Self::poll_blocking`] if there is one.
    pub(crate) fn poll(&self, timeout_ns: u64, out: &mut [SysEvent]) -> io::Result<usize> {
        let mut port = if timeout_ns == 0 {
            match self.port.try_lock() {
                Ok(port) => port,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return Ok(0),
            }
        } else {
            self.port.lock().unwrap_or_else(PoisonError::into_inner)
        };
        port.collect(remaining(deadline(timeout_ns)), out)
    }
}

impl Port {
    fn collect(&mut self, timeout: Option<Duration>, out: &mut [SysEvent]) -> io::Result<usize> {
        debug_assert!(out.len() >= EVENT_CAPACITY);
        if let Err(e) = self.poll.poll(&mut self.events, timeout) {
            return if e.kind() == io::ErrorKind::Interrupted {
                Ok(0)
            } else {
                Err(e)
            };
        }
        let events = self.events.iter().filter(|e| e.token() != INTERRUPT);
        let mut count = 0;
        for (event, out) in events.zip(out) {
            *out = SysEvent {
                token: event.token().0 as u64,
                readable: event.is_readable() || event.is_error(),
                writable: event.is_writable() || event.is_error(),
                error: event.is_error(),
                read_eof: event.is_read_closed(),
                write_eof: event.is_write_closed(),
            };
            count += 1;
        }
        Ok(count)
    }
}

/// When a wait of `timeout_ns` ends. `None` is never.
fn deadline(timeout_ns: u64) -> Option<Instant> {
    if timeout_ns == u64::MAX {
        return None;
    }
    Instant::now().checked_add(Duration::from_nanos(timeout_ns))
}

fn remaining(deadline: Option<Instant>) -> Option<Duration> {
    deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()))
}
