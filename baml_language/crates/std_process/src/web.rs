//! `baml.sys` processes on wasm. The WebAssembly runtime cannot start
//! processes: `run`, `shell`, and `subprocess` raise `HostUnavailable`, so no
//! pipe or subprocess value can exist and their methods are unreachable.

use baml_native_rt::{Array, AsyncCx, AsyncRoot, BigInt, Str};

use crate::bindings::{
    AsyncPanic, OwnedThrow,
    errors::Io,
    panics::HostUnavailable,
    sys::{
        _ProcessOptions, _SubprocessState::WaitError, ProcessExit, ProcessOutput, RunError,
        ShellError, Subprocess, SubprocessError,
    },
};

pub struct Natives;

pub mod sys {
    /// Has no values; a process cannot be started on wasm.
    #[derive(Debug)]
    pub(crate) enum Never {}

    pub struct _SubprocessState {
        pub(crate) never: Never,
    }

    pub struct ReadPipe {
        pub(crate) never: Never,
    }

    pub struct WritePipe {
        pub(crate) never: Never,
    }
}

fn unavailable<'s>(cx: &mut AsyncCx<'s>, what: &str) -> AsyncPanic<'s> {
    AsyncPanic::HostUnavailable(cx.with_gc(|gc| {
        gc.alloc_async(HostUnavailable::Owned {
            resource: "process".to_string(),
            message: format!("{what} is not available in the WebAssembly runtime"),
        })
    }))
}

impl crate::bindings::sys::Rust for Natives {
    async fn _run<'s>(
        cx: &mut AsyncCx<'s>,
        _program: AsyncRoot<'s, Str>,
        _args: AsyncRoot<'s, Array<Str>>,
        _options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, ProcessOutput::Instance>, RunError<'s>> {
        Err(RunError::Panic(unavailable(cx, "baml.sys.run")))
    }

    async fn _shell<'s>(
        cx: &mut AsyncCx<'s>,
        _command: AsyncRoot<'s, Str>,
        _options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, ProcessOutput::Instance>, ShellError<'s>> {
        Err(ShellError::Panic(unavailable(cx, "baml.sys.shell")))
    }

    async fn _subprocess<'s>(
        cx: &mut AsyncCx<'s>,
        _program: AsyncRoot<'s, Str>,
        _args: AsyncRoot<'s, Array<Str>>,
        _options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, Subprocess::Instance>, SubprocessError<'s>> {
        Err(SubprocessError::Panic(unavailable(
            cx,
            "baml.sys.subprocess",
        )))
    }
}

impl crate::bindings::sys::ReadPipe::Rust for crate::sys::ReadPipe {
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn _read(&self, _limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        match self.never {}
    }
}

impl crate::bindings::sys::WritePipe::Rust for crate::sys::WritePipe {
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn _write_some(&self, _data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }
}

impl crate::bindings::sys::_SubprocessState::Rust for crate::sys::_SubprocessState {
    async fn wait(&self, _timeout_nanos: Option<BigInt>) -> Result<ProcessExit::Owned, WaitError> {
        match self.never {}
    }

    async fn kill(&self, _group: bool) -> Result<(), OwnedThrow<Io::Owned>> {
        match self.never {}
    }

    async fn close(&self) {
        match self.never {}
    }
}
