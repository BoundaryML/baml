//! Threads and work sharing for parallel collection (`BAML_GC_THREADS`).
//!
//! A phase runs on `n` workers: worker 0 is the thread that collects, the
//! others come from a pool started on first use and parked between
//! collections. Wasm has no threads, so there every phase runs on worker 0.

use std::sync::{
    Condvar, Mutex, PoisonError,
    atomic::{AtomicU64, AtomicUsize, Ordering},
};

/// Runs `f(worker)` for every worker in `0..n`, and returns once all have
/// finished. A panic on any worker is raised again here.
pub(crate) fn run(n: usize, f: &(dyn Fn(usize) + Sync)) {
    if n <= 1 {
        f(0);
    } else {
        pool::run(n, f);
    }
}

/// The most workers a phase can use on this machine.
pub(crate) fn max_threads() -> usize {
    pool::max_threads()
}

/// This thread's CPU time in nanoseconds (0 where unsupported).
pub(crate) fn thread_cpu_ns() -> u64 {
    pool::thread_cpu_ns()
}

/// CPU time the pool threads have used, summed; counted only while
/// `BAML_GC_STATS` is on (the stats line's `cpu_ns`).
pub(crate) fn helper_cpu_ns() -> u64 {
    pool::helper_cpu_ns()
}

/// The CPUs a phase's workers run fast on: the performance cores of a CPU
/// that mixes performance and efficiency cores (Apple Silicon, Intel hybrid,
/// ARM big.LITTLE), else every CPU, capped at [`max_threads`].
///
/// Why: a stop-the-world phase lasts until its slowest worker finishes, and
/// an efficiency core copies several times slower, so workers past the
/// performance-core count add CPU time and little speed. On an M3 Pro (6
/// performance + 6 efficiency cores) 8 workers used 9% more CPU than 4 over
/// gcbench (`configs/parallel.toml`) for at most 8% shorter wall time.
pub(crate) fn performance_threads() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        let max = max_threads();
        pool::performance_cores().map_or(max, |n| n.clamp(1, max))
    })
}

#[cfg(not(target_family = "wasm"))]
mod pool {
    use std::{
        any::Any,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
        sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError},
    };

    /// A phase's work, borrowed for as long as [`run`] waits for it.
    type Job = &'static (dyn Fn(usize) + Sync);

    struct State {
        /// Bumped for every phase, so a parked thread sees a new one.
        epoch: u64,
        job: Option<Job>,
        workers: usize,
        /// Pool threads still running the current phase.
        running: usize,
        panic: Option<Box<dyn Any + Send>>,
        spawned: usize,
    }

    struct Pool {
        state: Mutex<State>,
        wake: Condvar,
        done: Condvar,
        /// One phase at a time (two heaps can collect at once in tests).
        turn: Mutex<()>,
    }

    fn pool() -> &'static Pool {
        static POOL: OnceLock<Pool> = OnceLock::new();
        POOL.get_or_init(|| Pool {
            state: Mutex::new(State {
                epoch: 0,
                job: None,
                workers: 0,
                running: 0,
                panic: None,
                spawned: 0,
            }),
            wake: Condvar::new(),
            done: Condvar::new(),
            turn: Mutex::new(()),
        })
    }

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn max_threads() -> usize {
        std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
    }

    /// Logical CPUs in the fastest performance level, if the OS says the
    /// CPUs differ (see [`super::performance_threads`] for why). `None` means
    /// all CPUs are alike or the OS does not say.
    #[cfg(target_os = "macos")]
    pub(super) fn performance_cores() -> Option<usize> {
        unsafe extern "C" {
            fn sysctlbyname(
                name: *const std::ffi::c_char,
                oldp: *mut std::ffi::c_void,
                oldlenp: *mut usize,
                newp: *mut std::ffi::c_void,
                newlen: usize,
            ) -> i32;
        }
        // Apple Silicon numbers its levels from the fastest; Intel Macs have
        // no `hw.perflevel0` (all cores alike).
        let mut n: i32 = 0;
        let mut len = std::mem::size_of::<i32>();
        // SAFETY: a NUL-terminated name and an `i32` out-buffer of `len` bytes.
        let rc = unsafe {
            sysctlbyname(
                c"hw.perflevel0.logicalcpu".as_ptr(),
                (&raw mut n).cast(),
                &raw mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (rc == 0 && n > 0).then(|| usize::try_from(n).unwrap_or(1))
    }

    /// See the macOS version. Intel hybrid CPUs list their performance cores
    /// in `/sys/devices/cpu_core/cpus`; ARM big.LITTLE gives each CPU a
    /// `cpu_capacity`, the largest for the big cores.
    #[cfg(target_os = "linux")]
    pub(super) fn performance_cores() -> Option<usize> {
        if let Ok(list) = std::fs::read_to_string("/sys/devices/cpu_core/cpus") {
            return super::cpu_list_len(&list);
        }
        let caps: Vec<u32> = (0..)
            .map_while(|i| {
                std::fs::read_to_string(format!("/sys/devices/system/cpu/cpu{i}/cpu_capacity")).ok()
            })
            .filter_map(|c| c.trim().parse().ok())
            .collect();
        let top = *caps.iter().max()?;
        let fast = caps.iter().filter(|&&c| c == top).count();
        (fast < caps.len()).then_some(fast)
    }

    /// shortcut: Windows (`GetSystemCpuSetInformation`'s `EfficiencyClass`)
    /// and other OSes count every CPU as a performance core; add them if
    /// BAML runs on hybrid CPUs there.
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(super) fn performance_cores() -> Option<usize> {
        None
    }

    pub(super) fn run(n: usize, f: &(dyn Fn(usize) + Sync)) {
        let pool = pool();
        let _turn = lock(&pool.turn);
        // SAFETY: this function returns only after every pool thread has
        // finished calling `job` (`running == 0`) and has dropped it, so the
        // borrow outlives every use.
        let job = unsafe { std::mem::transmute::<&(dyn Fn(usize) + Sync), Job>(f) };
        {
            let mut s = lock(&pool.state);
            while s.spawned + 1 < n {
                let id = s.spawned + 1;
                let seen = s.epoch;
                let spawned = std::thread::Builder::new()
                    .name(format!("baml-gc-{id}"))
                    .spawn(move || worker_loop(id, seen));
                if spawned.is_err() {
                    break;
                }
                s.spawned += 1;
            }
            let workers = n.min(s.spawned + 1);
            s.job = Some(job);
            s.workers = workers;
            s.running = workers - 1;
            s.epoch += 1;
        }
        pool.wake.notify_all();
        let mine = catch_unwind(AssertUnwindSafe(|| f(0)));
        let theirs = {
            let mut s = lock(&pool.state);
            while s.running > 0 {
                s = pool.done.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            s.job = None;
            s.panic.take()
        };
        if let Err(e) = mine {
            resume_unwind(e);
        }
        if let Some(e) = theirs {
            resume_unwind(e);
        }
    }

    /// See [`super::helper_cpu_ns`].
    static HELPER_CPU_NS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    pub(super) fn helper_cpu_ns() -> u64 {
        HELPER_CPU_NS.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(all(
        any(target_os = "macos", target_os = "linux"),
        target_pointer_width = "64"
    ))]
    pub(super) fn thread_cpu_ns() -> u64 {
        #[repr(C)]
        struct Timespec {
            sec: i64,
            nsec: i64,
        }
        unsafe extern "C" {
            fn clock_gettime(clock: i32, tp: *mut Timespec) -> i32;
        }
        #[cfg(target_os = "macos")]
        const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
        #[cfg(target_os = "linux")]
        const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
        let mut t = Timespec { sec: 0, nsec: 0 };
        // SAFETY: `t` is a valid `timespec` (64-bit `time_t` and `long`).
        if unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &raw mut t) } != 0 {
            return 0;
        }
        u64::try_from(t.sec).unwrap_or(0) * 1_000_000_000 + u64::try_from(t.nsec).unwrap_or(0)
    }

    /// shortcut: no thread CPU clock off 64-bit macOS and Linux, so `cpu_ns`
    /// reads 0 there; add `GetThreadTimes` if it is needed on Windows.
    #[cfg(not(all(
        any(target_os = "macos", target_os = "linux"),
        target_pointer_width = "64"
    )))]
    pub(super) fn thread_cpu_ns() -> u64 {
        0
    }

    fn worker_loop(id: usize, mut seen: u64) {
        let pool = pool();
        // This thread does nothing but collect, so all its CPU time is GC time,
        // waking and parking included.
        let mut cpu = thread_cpu_ns();
        loop {
            let job = {
                let mut s = lock(&pool.state);
                loop {
                    if s.epoch != seen {
                        seen = s.epoch;
                        if id < s.workers {
                            break s.job.expect("a phase has a job");
                        }
                    }
                    s = pool.wake.wait(s).unwrap_or_else(PoisonError::into_inner);
                }
            };
            let result = catch_unwind(AssertUnwindSafe(|| job(id)));
            if crate::clock::gc_stats_enabled() {
                let now = thread_cpu_ns();
                HELPER_CPU_NS.fetch_add(
                    now.saturating_sub(cpu),
                    std::sync::atomic::Ordering::Relaxed,
                );
                cpu = now;
            }
            let mut s = lock(&pool.state);
            if let Err(e) = result {
                s.panic.get_or_insert(e);
            }
            s.running -= 1;
            if s.running == 0 {
                pool.done.notify_all();
            }
        }
    }
}

#[cfg(target_family = "wasm")]
mod pool {
    pub(super) const fn max_threads() -> usize {
        1
    }

    pub(super) const fn performance_cores() -> Option<usize> {
        None
    }

    pub(super) const fn thread_cpu_ns() -> u64 {
        0
    }

    pub(super) const fn helper_cpu_ns() -> u64 {
        0
    }

    pub(super) fn run(_n: usize, f: &(dyn Fn(usize) + Sync)) {
        f(0);
    }
}

/// How long an idle worker spins before it sleeps. Measured on an M3 Pro at 4
/// and 8 threads: 5 us kept GC time as with endless spinning and cut process
/// CPU by up to 45%; 0 lengthened collections, 20-100 us cost more CPU.
const SPIN_NS: u64 = 5_000;

/// CPUs in a Linux CPU list such as `0-7,16-23`; `None` if it does not parse.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn cpu_list_len(list: &str) -> Option<usize> {
    let mut n = 0;
    for part in list.trim().split(',').filter(|p| !p.is_empty()) {
        n += match part.split_once('-') {
            Some((a, b)) => b.parse::<usize>().ok()?.checked_sub(a.parse().ok()?)? + 1,
            None => part.parse::<usize>().map(|_| 1).ok()?,
        };
    }
    (n > 0).then_some(n)
}

/// Objects shared between workers in packets of this many.
pub(crate) const PACKET: usize = 256;

/// Objects still to scan, shared between the workers of one phase. Each
/// worker keeps its own stack and hands a packet to the others when its stack
/// is long and theirs may be empty.
pub(crate) struct Grey {
    packets: Mutex<Vec<Vec<usize>>>,
    /// Wakes sleeping workers when a packet arrives or the phase ends.
    more: Condvar,
    /// Workers asleep on `more` (changed with `packets` locked).
    sleepers: AtomicUsize,
    available: AtomicUsize,
    idle: AtomicUsize,
    /// Time workers spent waiting for work, summed over workers.
    idle_ns: AtomicU64,
    workers: usize,
}

impl Grey {
    pub(crate) fn new(workers: usize, seed: Vec<usize>) -> Self {
        let packets: Vec<Vec<usize>> = seed.chunks(PACKET).map(<[usize]>::to_vec).collect();
        Self {
            available: AtomicUsize::new(packets.len()),
            packets: Mutex::new(packets),
            more: Condvar::new(),
            sleepers: AtomicUsize::new(0),
            idle: AtomicUsize::new(0),
            idle_ns: AtomicU64::new(0),
            workers,
        }
    }

    /// Adds an object to scan to `local`, the calling worker's stack.
    #[inline]
    pub(crate) fn push(&self, local: &mut Vec<usize>, addr: usize) {
        local.push(addr);
        if self.workers > 1
            && local.len() >= 2 * PACKET
            && self.available.load(Ordering::Relaxed) < self.workers
        {
            self.share(local);
        }
    }

    /// Moves a packet from `local` to the shared list, for idle workers.
    #[cold]
    #[inline(never)]
    fn share(&self, local: &mut Vec<usize>) {
        self.give(local.drain(..PACKET).collect());
    }

    /// Adds a packet to the shared list.
    pub(crate) fn give(&self, packet: Vec<usize>) {
        let mut packets = self.packets.lock().unwrap_or_else(PoisonError::into_inner);
        packets.push(packet);
        self.available.store(packets.len(), Ordering::SeqCst);
        if self.sleepers.load(Ordering::Relaxed) > 0 {
            self.more.notify_one();
        }
    }

    /// `true` when a worker waits for work and no packet is there for it.
    #[inline]
    pub(crate) fn hungry(&self) -> bool {
        self.workers > 1
            && self.available.load(Ordering::Relaxed) == 0
            && self.idle.load(Ordering::Relaxed) > 0
    }

    /// Time workers spent waiting for work, summed over workers.
    pub(crate) fn idle_ns(&self) -> u64 {
        self.idle_ns.load(Ordering::Relaxed)
    }

    fn take(&self) -> Option<Vec<usize>> {
        if self.available.load(Ordering::SeqCst) == 0 {
            return None;
        }
        let mut packets = self.packets.lock().unwrap_or_else(PoisonError::into_inner);
        let packet = packets.pop();
        self.available.store(packets.len(), Ordering::SeqCst);
        packet
    }

    /// The next object for this worker to scan, or `None` once every worker
    /// has run out (then the phase is over for all of them).
    #[inline]
    pub(crate) fn pop(&self, local: &mut Vec<usize>) -> Option<usize> {
        if let Some(addr) = local.pop() {
            return Some(addr);
        }
        self.pop_shared(local)
    }

    /// [`pop`](Self::pop) once `local` is empty: a shared packet, or `None`
    /// once every worker is out of work. A worker calls it only when it has
    /// nothing left that could become a packet.
    #[cold]
    #[inline(never)]
    pub(crate) fn pop_shared(&self, local: &mut Vec<usize>) -> Option<usize> {
        loop {
            if let Some(packet) = self.take() {
                *local = packet;
                if let Some(addr) = local.pop() {
                    return Some(addr);
                }
                continue;
            }
            // Out of work: wait for a packet, or for every worker to be idle.
            // Only a worker with work can add a packet, so all idle means done.
            self.idle.fetch_add(1, Ordering::SeqCst);
            let since = crate::clock::monotonic_ns();
            let waited = || {
                let ns = crate::clock::monotonic_ns().saturating_sub(since);
                self.idle_ns.fetch_add(ns, Ordering::Relaxed);
            };
            let mut spins = 0u32;
            loop {
                if self.available.load(Ordering::SeqCst) > 0 {
                    self.idle.fetch_sub(1, Ordering::SeqCst);
                    waited();
                    break;
                }
                if self.idle.load(Ordering::SeqCst) == self.workers {
                    waited();
                    // The last worker to run out wakes the sleepers to finish.
                    let _packets = self.packets.lock().unwrap_or_else(PoisonError::into_inner);
                    self.more.notify_all();
                    return None;
                }
                spins += 1;
                if spins < 64 {
                    std::hint::spin_loop();
                } else if crate::clock::monotonic_ns().saturating_sub(since) < SPIN_NS {
                    std::thread::yield_now();
                } else {
                    // Spun long enough: sleep until a packet or the end. The
                    // checks run with `packets` locked, where `give` and the
                    // last worker notify, so no wake-up is missed.
                    let packets = self.packets.lock().unwrap_or_else(PoisonError::into_inner);
                    if packets.is_empty() && self.idle.load(Ordering::SeqCst) < self.workers {
                        self.sleepers.fetch_add(1, Ordering::Relaxed);
                        let packets = self
                            .more
                            .wait(packets)
                            .unwrap_or_else(PoisonError::into_inner);
                        self.sleepers.fetch_sub(1, Ordering::Relaxed);
                        drop(packets);
                    }
                }
            }
        }
    }
}

/// Collects what one worker found, for worker 0 to handle after the phase:
/// objects whose Rust payload must be traced on the collecting thread.
pub(crate) struct Deferred(Mutex<Vec<usize>>);

impl Deferred {
    pub(crate) const fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub(crate) fn extend(&self, items: Vec<usize>) {
        if !items.is_empty() {
            self.0
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .extend(items);
        }
    }

    pub(crate) fn take(&self) -> Vec<usize> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;

    /// Every node of a random graph is visited exactly once, whatever the
    /// number of workers, and every worker sees the end of the phase.
    #[test]
    fn grey_packets_visit_a_graph_once() {
        let nodes = 20_000usize;
        let edges: Vec<[usize; 3]> = (0..nodes)
            .map(|i| {
                [
                    (i * 7 + 1) % nodes,
                    (i * 13 + 5) % nodes,
                    (i / 2 + 3) % nodes,
                ]
            })
            .collect();
        for workers in [1, 2, 4, 8] {
            let seen: Vec<AtomicUsize> = (0..nodes).map(|_| AtomicUsize::new(0)).collect();
            let marked: Vec<std::sync::atomic::AtomicBool> = (0..nodes)
                .map(|_| std::sync::atomic::AtomicBool::new(false))
                .collect();
            marked[0].store(true, Ordering::SeqCst);
            let grey = Grey::new(workers, vec![0]);
            let finished = AtomicUsize::new(0);
            run(workers, &|_| {
                let mut local = Vec::new();
                while let Some(n) = grey.pop(&mut local) {
                    seen[n].fetch_add(1, Ordering::SeqCst);
                    for &m in &edges[n] {
                        if !marked[m].swap(true, Ordering::SeqCst) {
                            grey.push(&mut local, m);
                        }
                    }
                }
                finished.fetch_add(1, Ordering::SeqCst);
            });
            assert_eq!(finished.load(Ordering::SeqCst), workers);
            let reached = marked.iter().filter(|m| m.load(Ordering::SeqCst)).count();
            for (i, s) in seen.iter().enumerate() {
                let want = usize::from(marked[i].load(Ordering::SeqCst));
                assert_eq!(
                    s.load(Ordering::SeqCst),
                    want,
                    "node {i} with {workers} workers"
                );
            }
            assert!(reached > 1);
        }
    }

    /// Workers that fell asleep waiting are woken by a late packet and by the
    /// end of the phase (a missed wake-up hangs this test).
    #[test]
    fn sleeping_workers_wake_for_late_work_and_the_end() {
        for _ in 0..20 {
            let grey = Grey::new(4, vec![0]);
            let done = AtomicUsize::new(0);
            run(4, &|_| {
                let mut local = Vec::new();
                while let Some(n) = grey.pop(&mut local) {
                    if n == 0 {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        for m in 1..=4 * PACKET {
                            grey.push(&mut local, m);
                        }
                    }
                    done.fetch_add(1, Ordering::SeqCst);
                }
            });
            assert_eq!(done.load(Ordering::SeqCst), 4 * PACKET + 1);
        }
    }

    #[test]
    fn cpu_lists_count_their_cpus() {
        assert_eq!(cpu_list_len("0-7,16-23\n"), Some(16));
        assert_eq!(cpu_list_len("3"), Some(1));
        assert_eq!(cpu_list_len("0-3,8"), Some(5));
        assert_eq!(cpu_list_len(""), None);
        assert_eq!(cpu_list_len("x"), None);
        let n = performance_threads();
        assert!((1..=max_threads()).contains(&n));
    }

    #[test]
    fn a_panic_on_a_pool_thread_reaches_the_caller() {
        let caught = std::panic::catch_unwind(|| {
            run(3, &|w| assert!(w != 2, "worker 2 fails"));
        });
        assert!(caught.is_err());
        // The pool still works afterwards.
        let count = AtomicUsize::new(0);
        run(3, &|_| {
            count.fetch_add(1, Ordering::SeqCst);
        });
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }
}
