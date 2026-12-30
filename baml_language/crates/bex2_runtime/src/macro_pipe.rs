//! The connection of a program that runs macros to the `baml` command that started
//! it, over its standard input and output.
//!
//! What a macro prints, and what the programs that it starts read and print, must
//! not get in between. So before any code of the program runs, the two pipes are
//! moved to where only this module has them, and nothing that is started inherits
//! them. The standard input is empty then, and the standard output is the errors.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Write},
    sync::{Mutex, OnceLock, PoisonError, mpsc},
};

/// The command sets this for the program itself, not for what it starts.
const VARIABLE: &str = "BAML_MACRO";

struct Pipe {
    messages: File,
    replies: mpsc::Receiver<String>,
}

static PIPE: OnceLock<Mutex<Pipe>> = OnceLock::new();

/// Takes the pipes, if this process runs macros. It ends when the command does,
/// whatever it is doing.
#[allow(
    clippy::exit,
    reason = "nothing else can end a macro that never ends, and no one is left to read a result"
)]
pub(crate) fn take() {
    if std::env::var_os(VARIABLE).is_none() {
        return;
    }
    // SAFETY: the process has only this thread yet.
    unsafe { std::env::remove_var(VARIABLE) };
    let Ok((input, messages)) = os::take_standard_streams() else {
        std::process::exit(1);
    };
    let (sender, replies) = mpsc::channel();
    // Only a thread that always reads sees the end of the input at once.
    std::thread::spawn(move || {
        for reply in BufReader::new(input).lines().map_while(Result::ok) {
            let _ = sender.send(reply);
        }
        std::process::exit(1);
    });
    let _ = PIPE.set(Mutex::new(Pipe { messages, replies }));
}

/// What the command replies to `message`, which is one line, or `None` when no
/// command runs this.
pub(crate) fn reply(message: &str) -> Option<String> {
    let mut pipe = (PIPE.get()?.lock()).unwrap_or_else(PoisonError::into_inner);
    (pipe.messages)
        .write_all(format!("{message}\n").as_bytes())
        .ok()?;
    pipe.replies.recv().ok()
}

#[cfg(unix)]
mod os {
    use std::os::fd::{AsFd, AsRawFd};

    use super::{File, io};

    pub(super) fn take_standard_streams() -> io::Result<(File, File)> {
        // A copy is not inherited.
        let input = io::stdin().as_fd().try_clone_to_owned()?;
        let output = io::stdout().as_fd().try_clone_to_owned()?;
        let nothing = File::open("/dev/null")?;
        for (from, to) in [
            (nothing.as_raw_fd(), libc::STDIN_FILENO),
            (libc::STDERR_FILENO, libc::STDOUT_FILENO),
        ] {
            // SAFETY: both are open, and nothing has a buffer for them yet.
            if unsafe { libc::dup2(from, to) } < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok((input.into(), output.into()))
    }
}

#[cfg(windows)]
mod os {
    use std::os::windows::io::{
        AsHandle, AsRawHandle, FromRawHandle, IntoRawHandle, OwnedHandle, RawHandle,
    };

    use super::{File, io};

    const INPUT: u32 = -10_i32 as u32;
    const OUTPUT: u32 = -11_i32 as u32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetStdHandle(which: u32, handle: RawHandle) -> i32;
    }

    pub(super) fn take_standard_streams() -> io::Result<(File, File)> {
        // A copy is not inherited.
        let input = io::stdin().as_handle().try_clone_to_owned()?;
        let output = io::stdout().as_handle().try_clone_to_owned()?;
        let inherited = [io::stdin().as_raw_handle(), io::stdout().as_raw_handle()];
        let nothing = OwnedHandle::from(File::open("NUL")?);
        let errors = io::stderr().as_handle().try_clone_to_owned()?;
        for (which, handle) in [(INPUT, nothing), (OUTPUT, errors)] {
            // SAFETY: the handle stays open, as nothing else owns it from here on.
            if unsafe { SetStdHandle(which, handle.into_raw_handle()) } == 0 {
                return Err(io::Error::last_os_error());
            }
        }
        for handle in inherited {
            // SAFETY: these were the standard streams, which are others now.
            drop(unsafe { OwnedHandle::from_raw_handle(handle) });
        }
        Ok((input.into(), output.into()))
    }
}
