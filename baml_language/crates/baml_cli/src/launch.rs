//! Running the program a command built, as if the user had started it: what
//! would stop the command reaches the program instead, and the command ends once
//! the program has.

use std::{
    io,
    path::Path,
    process::{Child, ChildStdout, Command, ExitStatus},
};

use anyhow::{Context, Result};

/// A program in a temporary folder, which is deleted with this.
pub(crate) struct Runnable {
    _folder: tempfile::TempDir,
    /// Starts the program. The caller adds the arguments and the environment.
    pub(crate) command: Command,
}

impl Runnable {
    pub(crate) fn native(folder: tempfile::TempDir, program: &Path) -> Self {
        Self {
            _folder: folder,
            command: Command::new(program),
        }
    }

    pub(crate) fn node(folder: tempfile::TempDir, options: &[&str], script: &Path) -> Self {
        let mut command = Command::new("node");
        command.args(options).arg(script);
        Self {
            _folder: folder,
            command,
        }
    }
}

/// How a launched program ended.
pub(crate) struct Ended {
    pub(crate) status: ExitStatus,
    /// The last signal this process was asked to stop with while it waited.
    pub(crate) interrupted_by: Option<i32>,
}

/// A program that receives the signals sent to this process. There is one at a
/// time.
pub(crate) struct Launched {
    child: Child,
    signals: signals::Forwarding,
}

impl Launched {
    pub(crate) fn spawn(command: &mut Command) -> Result<Self> {
        let signals = signals::Forwarding::start();
        let child = command.spawn().with_context(|| {
            let program = command.get_program().to_string_lossy();
            let hint = match &*program {
                "node" => " (ensure Node.js 22+ is installed on PATH)",
                _ => "",
            };
            format!("failed to execute `{program}`{hint}")
        })?;
        signals.send_to(&child);
        Ok(Self { child, signals })
    }

    /// The program's stdout, if it is a pipe that has not been taken yet.
    pub(crate) fn take_stdout(&mut self) -> Option<ChildStdout> {
        self.child.stdout.take()
    }

    pub(crate) fn wait(mut self) -> io::Result<Ended> {
        self.signals.wait_until_ended(&self.child)?;
        let interrupted_by = self.signals.stop();
        Ok(Ended {
            status: self.child.wait()?,
            interrupted_by,
        })
    }
}

#[cfg(unix)]
#[expect(unsafe_code, reason = "signal handling has no safe interface")]
pub(crate) mod signals {
    use std::{
        io,
        process::Child,
        sync::atomic::{AtomicI32, Ordering},
    };

    /// The signals that ask a process to stop, by default ending it.
    pub(crate) const STOP: [i32; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

    /// The program's process ID; 0 until it has one; or, negated, a signal that
    /// came before it had one.
    static TARGET: AtomicI32 = AtomicI32::new(0);
    static LAST: AtomicI32 = AtomicI32::new(0);

    /// Sends on what this process receives, until it is dropped.
    pub(super) struct Forwarding {
        replaced: Vec<(i32, libc::sigaction)>,
    }

    impl Forwarding {
        pub(super) fn start() -> Self {
            TARGET.store(0, Ordering::SeqCst);
            LAST.store(0, Ordering::SeqCst);
            let mut replaced = Vec::new();
            for signal in STOP {
                // SAFETY: both structures are valid, and `forward` calls only
                // async-signal-safe functions.
                unsafe {
                    let mut before: libc::sigaction = std::mem::zeroed();
                    if libc::sigaction(signal, std::ptr::null(), &raw mut before) != 0
                        // As under `nohup`: the program inherits that it is ignored.
                        || before.sa_sigaction == libc::SIG_IGN
                    {
                        continue;
                    }
                    let mut action: libc::sigaction = std::mem::zeroed();
                    action.sa_sigaction = forward as *const () as usize;
                    action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
                    libc::sigemptyset(&raw mut action.sa_mask);
                    if libc::sigaction(signal, &raw const action, std::ptr::null_mut()) == 0 {
                        replaced.push((signal, before));
                    }
                }
            }
            Self { replaced }
        }

        pub(super) fn send_to(&self, child: &Child) {
            let pid = child.id().cast_signed();
            let early = TARGET.swap(pid, Ordering::SeqCst);
            if early < 0 {
                // SAFETY: the child has not been waited for, so `pid` is its.
                unsafe { libc::kill(pid, -early) };
            }
        }

        /// Returns when `child` has ended but still has its process ID, which
        /// therefore can't be another process's while signals are sent to it.
        pub(super) fn wait_until_ended(&self, child: &Child) -> io::Result<()> {
            loop {
                // SAFETY: `info` is valid for the kernel to fill in.
                let ended = unsafe {
                    let mut info: libc::siginfo_t = std::mem::zeroed();
                    libc::waitid(
                        libc::P_PID,
                        child.id(),
                        &raw mut info,
                        libc::WEXITED | libc::WNOWAIT,
                    )
                };
                if ended == 0 {
                    return Ok(());
                }
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }

        /// Stops forwarding, and returns the last signal that was received.
        pub(super) fn stop(self) -> Option<i32> {
            drop(self);
            Some(LAST.load(Ordering::SeqCst)).filter(|signal| *signal != 0)
        }
    }

    impl Drop for Forwarding {
        fn drop(&mut self) {
            for (signal, before) in &self.replaced {
                // SAFETY: `before` is what `sigaction` returned for `signal`.
                unsafe { libc::sigaction(*signal, &raw const *before, std::ptr::null_mut()) };
            }
        }
    }

    extern "C" fn forward(signal: i32, info: *mut libc::siginfo_t, _context: *mut libc::c_void) {
        LAST.store(signal, Ordering::SeqCst);
        if let Err(pid) = TARGET.compare_exchange(0, -signal, Ordering::SeqCst, Ordering::SeqCst)
            && pid > 0
            // SAFETY: the kernel passes a valid `info`.
            && !unsafe { program_received_it_too(signal, info) }
        {
            // SAFETY: `kill` is async-signal-safe, and the child exists for as
            // long as this handler is installed.
            unsafe { libc::kill(pid, signal) };
        }
    }

    /// A terminal signals its whole foreground process group, which the program
    /// is in. Only a hangup goes to the session leader alone.
    unsafe fn program_received_it_too(signal: i32, info: *const libc::siginfo_t) -> bool {
        // SAFETY: the caller passes a valid `info`, and both calls are
        // async-signal-safe.
        unsafe {
            // A sender in another PID namespace also shows as process 0.
            #[cfg(target_os = "linux")]
            let from_terminal = (*info).si_code == libc::SI_KERNEL;
            #[cfg(not(target_os = "linux"))]
            let from_terminal = (*info).si_pid() == 0;
            from_terminal && !(signal == libc::SIGHUP && libc::getsid(0) == libc::getpid())
        }
    }

    /// Ends this process with `signal`, as if it had never been handled.
    pub(crate) fn die_by(signal: i32) -> ! {
        // SAFETY: both calls take a valid signal number.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        // Only if the signal is blocked.
        std::process::exit(128 + signal)
    }
}

/// Ctrl-C and closing the console reach every process attached to it.
#[cfg(not(unix))]
mod signals {
    use std::{io, process::Child};

    pub(super) struct Forwarding;

    impl Forwarding {
        pub(super) fn start() -> Self {
            Self
        }

        pub(super) fn send_to(&self, _child: &Child) {}

        pub(super) fn wait_until_ended(&self, _child: &Child) -> io::Result<()> {
            Ok(())
        }

        pub(super) fn stop(self) -> Option<i32> {
            None
        }
    }
}
