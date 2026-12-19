use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicI32, Ordering},
};

use bex_engine::CancellationToken;
use sys_types::process_signals::Signal;

pub type InterruptReport =
    Box<dyn Fn() -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> + Send + Sync>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interrupt(i32);

impl Interrupt {
    pub fn terminate(self) -> ! {
        use std::io::Write as _;
        let _ = std::io::stdout().flush();
        let _ = std::io::stderr().flush();
        terminate_by_signal(self.0)
    }
}

#[derive(Default)]
struct State {
    received: AtomicI32,
    root_running: AtomicBool,
}

pub struct Interrupts {
    token: CancellationToken,
    state: Arc<State>,
}

impl Interrupts {
    pub fn install() -> std::io::Result<Self> {
        Self::install_with_report(None)
    }

    pub fn install_with_report(report: Option<InterruptReport>) -> std::io::Result<Self> {
        let token = CancellationToken::new();
        let state = Arc::new(State {
            received: AtomicI32::new(0),
            root_running: AtomicBool::new(true),
        });
        let mut signals = Signals::new()?;
        let dispatcher = sys_types::process_signals::host_installed();
        let listener_token = token.clone();
        let listener_state = Arc::clone(&state);
        tokio::spawn(async move {
            let _dispatcher = dispatcher;
            loop {
                let event = signals.recv().await;
                let signal = event.number;
                if listener_state.root_running.load(Ordering::Acquire)
                    && listener_state.received.load(Ordering::Acquire) == 0
                    && sys_types::process_signals::forward(event)
                {
                    continue;
                }
                let first = listener_state.root_running.load(Ordering::Acquire)
                    && listener_state
                        .received
                        .compare_exchange(0, signal, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok();
                if !first {
                    Interrupt(signal).terminate();
                }
                if let Some(report) = &report {
                    tokio::select! {
                        () = report() => {}
                        second = signals.recv() => Interrupt(second.number).terminate(),
                    }
                }
                listener_token.cancel();
            }
        });
        Ok(Self { token, state })
    }

    pub fn token(&self) -> CancellationToken {
        self.token.clone()
    }

    pub fn root_finished(&self) {
        self.state.root_running.store(false, Ordering::Release);
    }

    pub fn received(&self) -> Option<Interrupt> {
        match self.state.received.load(Ordering::Acquire) {
            0 => None,
            signal => Some(Interrupt(signal)),
        }
    }
}

#[cfg(unix)]
struct Signals(signal_hook_tokio::SignalsInfo<signal_hook::iterator::exfiltrator::WithOrigin>);

#[cfg(unix)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        let mut signals = Vec::new();
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            if !inherited_ignored(signal)? {
                signals.push(signal);
            }
        }
        signal_hook_tokio::SignalsInfo::new(signals).map(Self)
    }

    async fn recv(&mut self) -> Signal {
        use futures::StreamExt as _;
        use signal_hook::low_level::siginfo::Cause;

        let origin = self.0.next().await.expect("host owns its signal stream");
        let from_kernel = matches!(origin.cause, Cause::Kernel)
            || (matches!(origin.cause, Cause::Unknown)
                && origin.process.is_none_or(|sender| sender.pid == 0));
        Signal {
            number: origin.signal,
            from_kernel,
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn inherited_ignored(signal: i32) -> std::io::Result<bool> {
    let current = unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        if libc::sigaction(signal, std::ptr::null(), &raw mut current) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        current
    };
    Ok(current.sa_sigaction == libc::SIG_IGN)
}

#[cfg(unix)]
#[allow(unsafe_code, clippy::exit)]
fn terminate_by_signal(signal: i32) -> ! {
    unsafe {
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
    std::process::exit(128 + signal)
}

#[cfg(windows)]
struct Signals {
    ctrl_c: tokio::signal::windows::CtrlC,
    ctrl_break: tokio::signal::windows::CtrlBreak,
}

#[cfg(windows)]
impl Signals {
    fn new() -> std::io::Result<Self> {
        Ok(Self {
            ctrl_c: tokio::signal::windows::ctrl_c()?,
            ctrl_break: tokio::signal::windows::ctrl_break()?,
        })
    }

    async fn recv(&mut self) -> Signal {
        tokio::select! {
            _ = self.ctrl_c.recv() => {},
            _ = self.ctrl_break.recv() => {},
        }
        Signal {
            number: 1,
            from_kernel: false,
        }
    }
}

#[cfg(windows)]
#[allow(clippy::exit)]
fn terminate_by_signal(_signal: i32) -> ! {
    const STATUS_CONTROL_C_EXIT: u32 = 0xC000_013A;
    std::process::exit(STATUS_CONTROL_C_EXIT.cast_signed())
}
