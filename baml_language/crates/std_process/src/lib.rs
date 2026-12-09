#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::sys::_SubprocessState {
        type Marker = crate::bindings::sys::_SubprocessState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::sys::ReadPipe {
        type Marker = crate::bindings::sys::ReadPipe::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::sys::WritePipe {
        type Marker = crate::bindings::sys::WritePipe::Instance;
    }
}

use std::{
    future::{Future as _, poll_fn},
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
    task::Poll,
    time::Duration,
};

use baml_native_rt::{Array, AsyncCx, AsyncGc, AsyncRoot, BigInt, Ref, Str, ValueKind};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::bindings::{
    OwnedThrow,
    errors::{InvalidArgument, Io, Timeout},
    sys::{
        _ProcessOptions,
        _SubprocessState::{self as SubprocessStateBindings, WaitError},
        ProcessExit, ProcessOutput, ReadPipe as ReadPipeBindings, RunError, ShellError, Subprocess,
        SubprocessError, WritePipe as WritePipeBindings,
    },
    time::Duration as BamlDuration,
};

const MAX_READ_CHUNK: usize = 16 * 1024 * 1024;

pub struct Natives;

type KillRequest = tokio::sync::oneshot::Sender<Result<(), String>>;

#[derive(Clone)]
struct ProcessExitData {
    exit_code: i64,
    signal: Option<i64>,
}

impl From<ProcessExitData> for ProcessExit::Owned {
    fn from(data: ProcessExitData) -> Self {
        Self {
            exit_code: data.exit_code,
            signal: data.signal,
        }
    }
}

pub(crate) enum ChildReadPipe {
    Stdout(tokio::process::ChildStdout),
    Stderr(tokio::process::ChildStderr),
}

impl ChildReadPipe {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Stdout(pipe) => pipe.read(buf).await,
            Self::Stderr(pipe) => pipe.read(buf).await,
        }
    }
}

pub(crate) struct ReadPipeState {
    reader: tokio::sync::Mutex<Option<ChildReadPipe>>,
    close_tx: tokio::sync::watch::Sender<bool>,
    label: String,
}

pub(crate) struct WritePipeState {
    writer: tokio::sync::Mutex<Option<tokio::process::ChildStdin>>,
    close_tx: tokio::sync::watch::Sender<bool>,
    label: String,
}

pub(crate) struct LiveProcessState {
    kill_tx: Mutex<Option<tokio::sync::mpsc::UnboundedSender<KillRequest>>>,
    exit_rx: tokio::sync::watch::Receiver<Option<Result<ProcessExitData, String>>>,
    label: String,
}

pub mod sys {
    use std::sync::Arc;

    use crate::{ChildReadPipe, LiveProcessState, ReadPipeState, WritePipeState};

    pub struct _SubprocessState {
        pub(crate) inner: Arc<LiveProcessState>,
    }

    impl _SubprocessState {
        pub(crate) fn new(inner: Arc<LiveProcessState>) -> Self {
            Self { inner }
        }
    }

    pub struct ReadPipe {
        pub(crate) inner: Arc<ReadPipeState>,
    }

    impl ReadPipe {
        pub(crate) fn new(reader: ChildReadPipe, label: String) -> Self {
            let (close_tx, _close_rx) = tokio::sync::watch::channel(false);
            Self {
                inner: Arc::new(ReadPipeState {
                    reader: tokio::sync::Mutex::new(Some(reader)),
                    close_tx,
                    label,
                }),
            }
        }
    }

    pub struct WritePipe {
        pub(crate) inner: Arc<WritePipeState>,
    }

    impl WritePipe {
        pub(crate) fn new(writer: tokio::process::ChildStdin, label: String) -> Self {
            let (close_tx, _close_rx) = tokio::sync::watch::channel(false);
            Self {
                inner: Arc::new(WritePipeState {
                    writer: tokio::sync::Mutex::new(Some(writer)),
                    close_tx,
                    label,
                }),
            }
        }
    }
}

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

fn parse_wait_timeout(nanos: Option<&BigInt>) -> Result<Option<Duration>, String> {
    let Some(nanos) = nanos else {
        return Ok(None);
    };
    let bytes = &nanos.0;
    if bytes.is_empty() {
        return Ok(Some(Duration::ZERO));
    }
    if (bytes[bytes.len() - 1] & 0x80) != 0 {
        return Err(
            "Process timeout must be a nonnegative duration representable in nanoseconds"
                .to_string(),
        );
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Err(
            "Process timeout must be a nonnegative duration representable in nanoseconds"
                .to_string(),
        );
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    Ok(Some(Duration::from_nanos(u64::from_le_bytes(buf))))
}

fn process_exit_from_status(status: std::process::ExitStatus) -> ProcessExitData {
    #[cfg(unix)]
    let (exit_code, signal) = {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(code) = status.code() {
            (i64::from(code), None)
        } else if let Some(sig) = status.signal() {
            (i64::from(128 + sig), Some(i64::from(sig)))
        } else {
            (-1, None)
        }
    };
    #[cfg(not(unix))]
    let (exit_code, signal) = (i64::from(status.code().unwrap_or(-1)), None);

    ProcessExitData { exit_code, signal }
}

struct ProcessOptionsOwned {
    cwd: Option<String>,
    env: Option<Vec<(String, Option<String>)>>,
    inherit_env: bool,
    timeout: Option<Duration>,
    input: Option<Vec<u8>>,
    stdin: String,
    stdout: String,
    stderr: String,
    detached: bool,
    forward_signals: bool,
}

fn extract_process_options(
    opts: Ref<'_, _ProcessOptions::Instance>,
) -> Result<ProcessOptionsOwned, String> {
    // `_ProcessOptions` field layout (from `ns_sys/sys.baml`):
    // 0: cwd: string?
    // 1: env: map<string, string?>?
    // 2: inherit_env: bool
    // 3: timeout: Duration? (Duration slot 0 = _nanoseconds: bigint)
    // 4: input: (string | uint8array)?
    // 5: stdin: Stdio
    // 6: stdout: Stdio
    // 7: stderr: Stdio
    // 8: detached: bool
    // 9: forward_signals: bool
    let cwd_v = opts.instance_field(0);
    let cwd = if cwd_v.is_null() {
        None
    } else {
        Some(
            cwd_v
                .as_str()
                .ok_or_else(|| "ProcessOptions.cwd must be a string".to_owned())?
                .to_owned(),
        )
    };

    let env_v = opts.instance_field(1);
    let env = if env_v.is_null() {
        None
    } else {
        let map = env_v
            .as_map()
            .ok_or_else(|| "ProcessOptions.env must be a map".to_owned())?;
        let len = map.len();
        let mut entries = Vec::with_capacity(len);
        for i in 0..len {
            if let Some((k, v)) = map.entry(i) {
                let key = k
                    .as_str()
                    .ok_or_else(|| "ProcessOptions.env keys must be strings".to_owned())?
                    .to_owned();
                let val = if v.is_null() {
                    None
                } else {
                    Some(
                        v.as_str()
                            .ok_or_else(|| {
                                "ProcessOptions.env values must be string or null".to_owned()
                            })?
                            .to_owned(),
                    )
                };
                entries.push((key, val));
            }
        }
        Some(entries)
    };

    let inherit_env = opts.instance_field(2).as_bool().unwrap_or(true);

    let timeout_v = opts.instance_field(3);
    let timeout = if timeout_v.is_null() {
        None
    } else {
        let nanos_v = timeout_v.instance_field(0);
        let nanos = BigInt(
            nanos_v
                .as_bigint_le_bytes()
                .ok_or_else(|| "ProcessOptions.timeout must contain a bigint".to_owned())?,
        );
        parse_wait_timeout(Some(&nanos))?
    };

    let input_v = opts.instance_field(4);
    let input = match input_v.kind() {
        ValueKind::Null => None,
        ValueKind::Bytes(bytes) => Some(bytes.to_vec()),
        ValueKind::Str(s) => Some(s.as_bytes().to_vec()),
        _ => return Err("ProcessOptions.input must be string or uint8array".to_owned()),
    };

    let stdin = opts
        .instance_field(5)
        .as_str()
        .unwrap_or("inherit")
        .to_owned();
    let stdout = opts
        .instance_field(6)
        .as_str()
        .unwrap_or("inherit")
        .to_owned();
    let stderr = opts
        .instance_field(7)
        .as_str()
        .unwrap_or("inherit")
        .to_owned();

    let detached = opts.instance_field(8).as_bool().unwrap_or(false);
    let forward_signals = opts.instance_field(9).as_bool().unwrap_or(false);

    Ok(ProcessOptionsOwned {
        cwd,
        env,
        inherit_env,
        timeout,
        input,
        stdin,
        stdout,
        stderr,
        detached,
        forward_signals,
    })
}

fn parse_stdio(mode: &str) -> Result<Stdio, String> {
    match mode {
        "inherit" => Ok(Stdio::inherit()),
        "pipe" => Ok(Stdio::piped()),
        "ignore" => Ok(Stdio::null()),
        other => Err(format!("Invalid stdio mode `{other}`")),
    }
}

fn configure_command(
    cmd: &mut tokio::process::Command,
    opts: &ProcessOptionsOwned,
) -> Result<(), String> {
    if opts.forward_signals {
        return Err("forward_signals = true is not supported on the native backend yet".to_owned());
    }
    if let Some(cwd) = &opts.cwd {
        cmd.current_dir(cwd);
    }
    if !opts.inherit_env {
        cmd.env_clear();
    }
    if let Some(env_overrides) = &opts.env {
        for (k, v) in env_overrides {
            match v {
                Some(val) => {
                    cmd.env(k, val);
                }
                None => {
                    cmd.env_remove(k);
                }
            }
        }
    }
    let stdin_cfg = if opts.input.is_some() {
        Stdio::piped()
    } else {
        parse_stdio(&opts.stdin)?
    };
    cmd.stdin(stdin_cfg)
        .stdout(parse_stdio(&opts.stdout)?)
        .stderr(parse_stdio(&opts.stderr)?)
        .kill_on_drop(false);
    if opts.detached {
        #[cfg(unix)]
        cmd.process_group(0);
        #[cfg(windows)]
        cmd.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    Ok(())
}

enum WaitOrKill {
    Exited(std::io::Result<std::process::ExitStatus>),
    Kill(Option<KillRequest>),
}

async fn wait_child_with_kill_channel(
    mut child: tokio::process::Child,
    mut kill_rx: tokio::sync::mpsc::UnboundedReceiver<KillRequest>,
) -> std::io::Result<std::process::ExitStatus> {
    loop {
        let next = {
            let mut wait_fut = Box::pin(child.wait());
            poll_fn(|cx| {
                if let Poll::Ready(req) = kill_rx.poll_recv(cx) {
                    return Poll::Ready(WaitOrKill::Kill(req));
                }
                if let Poll::Ready(res) = wait_fut.as_mut().poll(cx) {
                    return Poll::Ready(WaitOrKill::Exited(res));
                }
                Poll::Pending
            })
            .await
        };
        match next {
            WaitOrKill::Exited(res) => return res,
            WaitOrKill::Kill(Some(ack)) => {
                let res = child
                    .start_kill()
                    .map_err(|e| format!("Failed to terminate process: {e}"));
                let _ = ack.send(res);
            }
            WaitOrKill::Kill(None) => return child.wait().await,
        }
    }
}

enum RunOutcomeError {
    InvalidArgument(String),
    Io(String),
    Timeout { message: String, duration: Duration },
}

async fn run_command_async(
    program: String,
    args: Vec<String>,
    opts: ProcessOptionsOwned,
) -> Result<ProcessOutput::Owned, RunOutcomeError> {
    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&args);
    configure_command(&mut cmd, &opts).map_err(RunOutcomeError::InvalidArgument)?;

    let mut child = cmd
        .spawn()
        .map_err(|e| RunOutcomeError::Io(format!("Failed to spawn '{program}': {e}")))?;

    let stdin_pipe = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let input_bytes = opts.input;

    let (kill_tx, kill_rx) = tokio::sync::mpsc::unbounded_channel::<KillRequest>();
    let (status_tx, status_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let status = wait_child_with_kill_channel(child, kill_rx).await;
        let _ = status_tx.send(status);
    });

    let prog_for_io = program.clone();
    let io_and_wait = async move {
        let stdin_task = tokio::spawn(async move {
            if let (Some(bytes), Some(mut stdin)) = (input_bytes, stdin_pipe) {
                if let Err(e) = stdin.write_all(&bytes).await
                    && !matches!(
                        e.kind(),
                        std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                    )
                {
                    return Err(format!("Failed to write stdin: {e}"));
                }
                let _ = stdin.shutdown().await;
            }
            Ok::<(), String>(())
        });

        let stdout_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut stdout) = stdout_pipe {
                stdout
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|e| format!("Failed to read stdout: {e}"))?;
            }
            Ok::<Vec<u8>, String>(buf)
        });

        let stderr_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            if let Some(mut stderr) = stderr_pipe {
                stderr
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|e| format!("Failed to read stderr: {e}"))?;
            }
            Ok::<Vec<u8>, String>(buf)
        });

        let stdin_res = stdin_task.await.map_err(|e| {
            RunOutcomeError::Io(format!("stdin task failed for '{prog_for_io}': {e}"))
        })?;
        stdin_res.map_err(|e| RunOutcomeError::Io(format!("'{prog_for_io}': {e}")))?;

        let stdout_buf = stdout_task
            .await
            .map_err(|e| {
                RunOutcomeError::Io(format!("stdout task failed for '{prog_for_io}': {e}"))
            })?
            .map_err(|e| RunOutcomeError::Io(format!("'{prog_for_io}': {e}")))?;

        let stderr_buf = stderr_task
            .await
            .map_err(|e| {
                RunOutcomeError::Io(format!("stderr task failed for '{prog_for_io}': {e}"))
            })?
            .map_err(|e| RunOutcomeError::Io(format!("'{prog_for_io}': {e}")))?;

        let status = status_rx
            .await
            .map_err(|_| {
                RunOutcomeError::Io(format!(
                    "Process reaper for '{prog_for_io}' stopped before reporting completion"
                ))
            })?
            .map_err(|e| RunOutcomeError::Io(format!("Process '{prog_for_io}' failed: {e}")))?;

        Ok::<(Vec<u8>, Vec<u8>, std::process::ExitStatus), RunOutcomeError>((
            stdout_buf, stderr_buf, status,
        ))
    };

    let (stdout, stderr, status) = if let Some(limit) = opts.timeout {
        match tokio::time::timeout(limit, io_and_wait).await {
            Ok(res) => res?,
            Err(_) => {
                let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
                if kill_tx.send(ack_tx).is_ok() {
                    let _ = ack_rx.await;
                }
                return Err(RunOutcomeError::Timeout {
                    message: format!(
                        "Process '{program}' timed out after {}ms",
                        limit.as_millis()
                    ),
                    duration: limit,
                });
            }
        }
    } else {
        io_and_wait.await?
    };

    let exit = process_exit_from_status(status);
    Ok(ProcessOutput::Owned {
        stdout,
        stderr,
        exit_code: exit.exit_code,
        signal: exit.signal,
    })
}

struct SpawnedSubprocess {
    state: crate::sys::_SubprocessState,
    pid: i64,
    stdin: Option<crate::sys::WritePipe>,
    stdout: Option<crate::sys::ReadPipe>,
    stderr: Option<crate::sys::ReadPipe>,
}

enum SubprocessSpawnError {
    InvalidArgument(String),
    Io(String),
}

fn spawn_subprocess_on_reactor(
    program: String,
    args: &[String],
    opts: ProcessOptionsOwned,
) -> Result<SpawnedSubprocess, SubprocessSpawnError> {
    let expose_stdin = opts.stdin == "pipe";
    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(args);
    configure_command(&mut cmd, &opts).map_err(SubprocessSpawnError::InvalidArgument)?;

    let mut child = cmd
        .spawn()
        .map_err(|e| SubprocessSpawnError::Io(format!("Failed to spawn '{program}': {e}")))?;

    let pid =
        i64::from(child.id().ok_or_else(|| {
            SubprocessSpawnError::Io(format!("Missing child PID for '{program}'"))
        })?);

    let raw_stdin = child.stdin.take();
    let stdout = child
        .stdout
        .take()
        .map(|p| crate::sys::ReadPipe::new(ChildReadPipe::Stdout(p), format!("{program} stdout")));
    let stderr = child
        .stderr
        .take()
        .map(|p| crate::sys::ReadPipe::new(ChildReadPipe::Stderr(p), format!("{program} stderr")));

    let stdin = match (raw_stdin, opts.input) {
        (Some(pipe), Some(data)) if expose_stdin => {
            let write_pipe = crate::sys::WritePipe::new(pipe, format!("{program} stdin"));
            let pipe_inner = Arc::clone(&write_pipe.inner);
            tokio::spawn(async move {
                let mut closed = pipe_inner.close_tx.subscribe();
                let mut guard = pipe_inner.writer.lock().await;
                if *closed.borrow() {
                    guard.take();
                    return;
                }
                if let Some(mut writer) = guard.take() {
                    let _ = race_close(&mut closed, writer.write_all(&data)).await;
                }
            });
            Some(write_pipe)
        }
        (Some(mut pipe), Some(data)) => {
            tokio::spawn(async move {
                let _ = pipe.write_all(&data).await;
                let _ = pipe.shutdown().await;
            });
            None
        }
        (Some(pipe), None) if expose_stdin => {
            Some(crate::sys::WritePipe::new(pipe, format!("{program} stdin")))
        }
        _ => None,
    };

    let (kill_tx, kill_rx) = tokio::sync::mpsc::unbounded_channel::<KillRequest>();
    let (exit_tx, exit_rx) = tokio::sync::watch::channel(None);
    tokio::spawn(async move {
        let result = wait_child_with_kill_channel(child, kill_rx)
            .await
            .map(process_exit_from_status)
            .map_err(|e| format!("Failed to wait on process: {e}"));
        let _ = exit_tx.send(Some(result));
    });

    let state = crate::sys::_SubprocessState::new(Arc::new(LiveProcessState {
        kill_tx: Mutex::new(Some(kill_tx)),
        exit_rx,
        label: program,
    }));

    Ok(SpawnedSubprocess {
        state,
        pid,
        stdin,
        stdout,
        stderr,
    })
}

enum CloseRace<T> {
    Closed,
    Completed(T),
}

async fn race_close<F>(
    close_rx: &mut tokio::sync::watch::Receiver<bool>,
    fut: F,
) -> CloseRace<F::Output>
where
    F: std::future::Future,
{
    let mut fut = Box::pin(fut);
    let mut changed = Box::pin(close_rx.changed());
    poll_fn(|cx| {
        if changed.as_mut().poll(cx).is_ready() {
            return Poll::Ready(CloseRace::Closed);
        }
        if let Poll::Ready(val) = fut.as_mut().poll(cx) {
            return Poll::Ready(CloseRace::Completed(val));
        }
        Poll::Pending
    })
    .await
}

fn alloc_subprocess<'s>(
    gc: &mut AsyncGc<'s, '_>,
    spawned: SpawnedSubprocess,
) -> AsyncRoot<'s, Subprocess::Instance> {
    let r_state = SubprocessStateBindings::instance(gc, spawned.state);
    let r_stdin = spawned.stdin.map(|p| WritePipeBindings::instance(gc, p));
    let r_stdout = spawned.stdout.map(|p| ReadPipeBindings::instance(gc, p));
    let r_stderr = spawned.stderr.map(|p| ReadPipeBindings::instance(gc, p));
    let local = Subprocess::alloc(gc, r_state, spawned.pid, r_stdin, r_stdout, r_stderr);
    gc.promote(local)
}

fn extract_string_array(arr: Ref<'_, Array<Str>>) -> Vec<String> {
    let len = arr.len();
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if let Some(elem) = arr.get(i) {
            out.push(elem.as_str().to_owned());
        }
    }
    out
}

async fn receive_process_exit(
    mut exit_rx: tokio::sync::watch::Receiver<Option<Result<ProcessExitData, String>>>,
) -> Result<ProcessExitData, String> {
    loop {
        if let Some(result) = exit_rx.borrow().clone() {
            return result;
        }
        exit_rx
            .changed()
            .await
            .map_err(|_| "Process monitor stopped before reporting an exit status".to_string())?;
    }
}

impl crate::bindings::sys::Rust for Natives {
    async fn _run<'s>(
        cx: &mut AsyncCx<'s>,
        program: AsyncRoot<'s, Str>,
        args: AsyncRoot<'s, Array<Str>>,
        options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, ProcessOutput::Instance>, RunError<'s>> {
        let (program, args, opts) = cx.with_gc(|gc| {
            let program = gc.str(&program).to_owned();
            let args = extract_string_array(gc.borrow(&args));
            let opts = extract_process_options(gc.borrow(&options));
            (program, args, opts)
        });
        let opts = match opts {
            Ok(opts) => opts,
            Err(message) => {
                return Err(RunError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };

        let res = bex2_io_core::spawn(run_command_async(program, args, opts)).await;
        cx.with_gc(|gc| match res {
            Ok(output) => Ok(gc.alloc_async(output)),
            Err(RunOutcomeError::InvalidArgument(message)) => Err(RunError::InvalidArgument(
                gc.alloc_async(InvalidArgument::Owned { message }),
            )),
            Err(RunOutcomeError::Io(message)) => {
                Err(RunError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(RunOutcomeError::Timeout { message, duration }) => {
                Err(RunError::Timeout(gc.alloc_async(Timeout::Owned {
                    message,
                    duration: Some(duration_to_owned(duration)),
                    timeout_type: "timeout".to_string(),
                })))
            }
        })
    }

    async fn _shell<'s>(
        cx: &mut AsyncCx<'s>,
        command: AsyncRoot<'s, Str>,
        options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, ProcessOutput::Instance>, ShellError<'s>> {
        let (command, opts) = cx.with_gc(|gc| {
            let command = gc.str(&command).to_owned();
            let opts = extract_process_options(gc.borrow(&options));
            (command, opts)
        });
        let opts = match opts {
            Ok(opts) => opts,
            Err(message) => {
                return Err(ShellError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };

        #[cfg(windows)]
        let (program, args) = ("cmd".to_string(), vec!["/C".to_string(), command]);
        #[cfg(not(windows))]
        let (program, args) = ("sh".to_string(), vec!["-c".to_string(), command]);

        let res = bex2_io_core::spawn(run_command_async(program, args, opts)).await;
        cx.with_gc(|gc| match res {
            Ok(output) => Ok(gc.alloc_async(output)),
            Err(RunOutcomeError::InvalidArgument(message)) => Err(ShellError::InvalidArgument(
                gc.alloc_async(InvalidArgument::Owned { message }),
            )),
            Err(RunOutcomeError::Io(message)) => {
                Err(ShellError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(RunOutcomeError::Timeout { message, duration }) => {
                Err(ShellError::Timeout(gc.alloc_async(Timeout::Owned {
                    message,
                    duration: Some(duration_to_owned(duration)),
                    timeout_type: "timeout".to_string(),
                })))
            }
        })
    }

    async fn _subprocess<'s>(
        cx: &mut AsyncCx<'s>,
        program: AsyncRoot<'s, Str>,
        args: AsyncRoot<'s, Array<Str>>,
        options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, Subprocess::Instance>, SubprocessError<'s>> {
        let (program, args, opts) = cx.with_gc(|gc| {
            let program = gc.str(&program).to_owned();
            let args = extract_string_array(gc.borrow(&args));
            let opts = extract_process_options(gc.borrow(&options));
            (program, args, opts)
        });
        let opts = match opts {
            Ok(opts) => opts,
            Err(message) => {
                return Err(SubprocessError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };

        let res =
            bex2_io_core::spawn(async move { spawn_subprocess_on_reactor(program, &args, opts) })
                .await;
        cx.with_gc(|gc| match res {
            Ok(spawned) => Ok(alloc_subprocess(gc, spawned)),
            Err(SubprocessSpawnError::InvalidArgument(message)) => {
                Err(SubprocessError::InvalidArgument(
                    gc.alloc_async(InvalidArgument::Owned { message }),
                ))
            }
            Err(SubprocessSpawnError::Io(message)) => {
                Err(SubprocessError::Io(gc.alloc_async(Io::Owned { message })))
            }
        })
    }
}

impl crate::bindings::sys::ReadPipe::Rust for crate::sys::ReadPipe {
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            inner.close_tx.send_replace(true);
            inner.reader.lock().await.take();
            Ok(())
        })
        .await
    }

    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        if limit <= 0 {
            return Ok(Some(Vec::new()));
        }
        let cap = usize::try_from(limit)
            .unwrap_or(MAX_READ_CHUNK)
            .min(MAX_READ_CHUNK);
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            let mut close_rx = inner.close_tx.subscribe();
            if *close_rx.borrow() {
                return Err(io_owned(format!(
                    "Read pipe for '{}' is closed",
                    inner.label
                )));
            }
            let mut guard = inner.reader.lock().await;
            if *close_rx.borrow() {
                return Err(io_owned(format!(
                    "Read pipe for '{}' is closed",
                    inner.label
                )));
            }
            let Some(reader) = guard.as_mut() else {
                return Err(io_owned(format!(
                    "Read pipe for '{}' is closed",
                    inner.label
                )));
            };
            let mut buf = vec![0u8; cap];
            match race_close(&mut close_rx, reader.read(&mut buf)).await {
                CloseRace::Closed => {
                    guard.take();
                    Err(io_owned(format!(
                        "Read pipe for '{}' is closed",
                        inner.label
                    )))
                }
                CloseRace::Completed(Ok(0)) => Ok(None),
                CloseRace::Completed(Ok(n)) => {
                    buf.truncate(n);
                    Ok(Some(buf))
                }
                CloseRace::Completed(Err(e)) => Err(io_owned(format!(
                    "Failed to read from '{}': {e}",
                    inner.label
                ))),
            }
        })
        .await
    }
}

impl crate::bindings::sys::WritePipe::Rust for crate::sys::WritePipe {
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            inner.close_tx.send_replace(true);
            inner.writer.lock().await.take();
            Ok(())
        })
        .await
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            let mut close_rx = inner.close_tx.subscribe();
            if *close_rx.borrow() {
                return Err(io_owned(format!(
                    "Write pipe for '{}' is closed",
                    inner.label
                )));
            }
            let mut guard = inner.writer.lock().await;
            if *close_rx.borrow() {
                return Err(io_owned(format!(
                    "Write pipe for '{}' is closed",
                    inner.label
                )));
            }
            let Some(writer) = guard.as_mut() else {
                return Err(io_owned(format!(
                    "Write pipe for '{}' is closed",
                    inner.label
                )));
            };
            match race_close(&mut close_rx, writer.write(&data)).await {
                CloseRace::Closed => {
                    guard.take();
                    Err(io_owned("Write pipe closed".to_string()))
                }
                CloseRace::Completed(Ok(n)) => Ok(i64::try_from(n).unwrap_or(i64::MAX)),
                CloseRace::Completed(Err(e)) => Err(io_owned(format!(
                    "Failed to write to '{}': {e}",
                    inner.label
                ))),
            }
        })
        .await
    }

    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            let mut close_rx = inner.close_tx.subscribe();
            if *close_rx.borrow() {
                return Err(io_owned(format!(
                    "Write pipe for '{}' is closed",
                    inner.label
                )));
            }
            let mut guard = inner.writer.lock().await;
            if *close_rx.borrow() {
                return Err(io_owned(format!(
                    "Write pipe for '{}' is closed",
                    inner.label
                )));
            }
            let Some(writer) = guard.as_mut() else {
                return Err(io_owned(format!(
                    "Write pipe for '{}' is closed",
                    inner.label
                )));
            };
            match race_close(&mut close_rx, writer.flush()).await {
                CloseRace::Closed => {
                    guard.take();
                    Err(io_owned("Write pipe closed".to_string()))
                }
                CloseRace::Completed(Ok(())) => Ok(()),
                CloseRace::Completed(Err(e)) => {
                    Err(io_owned(format!("Failed to flush '{}': {e}", inner.label)))
                }
            }
        })
        .await
    }
}

impl crate::bindings::sys::_SubprocessState::Rust for crate::sys::_SubprocessState {
    async fn wait(&self, timeout_nanos: Option<BigInt>) -> Result<ProcessExit::Owned, WaitError> {
        let timeout = parse_wait_timeout(timeout_nanos.as_ref())
            .map_err(|message| WaitError::InvalidArgument(InvalidArgument::Owned { message }))?;
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            if let Some(result) = inner.exit_rx.borrow().clone() {
                return result
                    .map(ProcessExit::Owned::from)
                    .map_err(|message| WaitError::Io(Io::Owned { message }));
            }
            let exit = if let Some(limit) = timeout {
                match tokio::time::timeout(limit, receive_process_exit(inner.exit_rx.clone())).await
                {
                    Ok(Ok(exit)) => exit,
                    Ok(Err(message)) => return Err(WaitError::Io(Io::Owned { message })),
                    Err(_) => {
                        return Err(WaitError::Timeout(Timeout::Owned {
                            message: format!(
                                "Command '{}' timed out after {}ms",
                                inner.label,
                                limit.as_millis()
                            ),
                            duration: Some(duration_to_owned(limit)),
                            timeout_type: "timeout".to_string(),
                        }));
                    }
                }
            } else {
                receive_process_exit(inner.exit_rx.clone())
                    .await
                    .map_err(|message| WaitError::Io(Io::Owned { message }))?
            };
            Ok(exit.into())
        })
        .await
    }

    async fn kill(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let inner = Arc::clone(&self.inner);
        bex2_io_core::spawn(async move {
            if inner.exit_rx.borrow().is_some() {
                return Ok(());
            }
            let tx = inner
                .kill_tx
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let Some(tx) = tx else {
                return Err(io_owned("Subprocess handle is closed".to_string()));
            };
            let (ack_tx, ack_rx) = tokio::sync::oneshot::channel();
            if tx.send(ack_tx).is_ok()
                && let Ok(Err(message)) = ack_rx.await
            {
                return Err(io_owned(message));
            }
            Ok(())
        })
        .await
    }

    async fn close(&self) {
        let _ = self
            .inner
            .kill_tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

#[cfg(test)]
#[allow(clippy::used_underscore_items)]
mod tests {
    extern crate bex2_runtime;

    use super::*;
    use crate::bindings::sys::{
        _SubprocessState::Rust as _, ReadPipe::Rust as _, WritePipe::Rust as _,
    };

    fn default_opts() -> ProcessOptionsOwned {
        ProcessOptionsOwned {
            cwd: None,
            env: None,
            inherit_env: true,
            timeout: None,
            input: None,
            stdin: "inherit".to_string(),
            stdout: "pipe".to_string(),
            stderr: "pipe".to_string(),
            detached: false,
            forward_signals: false,
        }
    }

    #[test]
    fn run_command_captures_stdout_and_stdin() {
        bex2_io_core::runtime_handle().block_on(async {
            let mut opts = default_opts();
            opts.input = Some(b"hello process".to_vec());
            #[cfg(windows)]
            let (prog, args) = (
                "cmd".to_string(),
                vec!["/C".to_string(), "more".to_string()],
            );
            #[cfg(not(windows))]
            let (prog, args) = ("cat".to_string(), Vec::new());

            let out = run_command_async(prog, args, opts).await;
            let Ok(out) = out else {
                panic!("run_command_async failed");
            };
            assert_eq!(out.exit_code, 0);
            assert_eq!(out.signal, None);
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello process");
        });
    }

    #[test]
    fn subprocess_pipes_wait_and_kill() {
        bex2_io_core::runtime_handle().block_on(async {
            let mut opts = default_opts();
            opts.stdin = "pipe".to_string();
            opts.stdout = "pipe".to_string();
            opts.stderr = "pipe".to_string();

            #[cfg(windows)]
            let (prog, args) = (
                "cmd".to_string(),
                vec!["/C".to_string(), "more".to_string()],
            );
            #[cfg(not(windows))]
            let (prog, args) = ("cat".to_string(), Vec::new());

            let Ok(child) = spawn_subprocess_on_reactor(prog, &args, opts) else {
                panic!("spawn_subprocess_on_reactor failed");
            };
            assert!(child.pid > 0);
            let stdin = child.stdin.expect("stdin piped");
            let stdout = child.stdout.expect("stdout piped");

            stdin
                ._write_some(b"pipe roundtrip\n".to_vec())
                .await
                .unwrap();
            stdin._flush().await.unwrap();
            stdin.close().await.unwrap();

            let mut collected = Vec::new();
            while let Some(chunk) = stdout._read(1024).await.unwrap() {
                collected.extend_from_slice(&chunk);
            }
            assert_eq!(String::from_utf8_lossy(&collected).trim(), "pipe roundtrip");
            stdout.close().await.unwrap();

            let exit = child.state.wait(None).await.unwrap();
            assert_eq!(exit.exit_code, 0);
            assert_eq!(exit.signal, None);

            // Repeated wait returns cached status immediately.
            let exit2 = child.state.wait(None).await.unwrap();
            assert_eq!(exit2.exit_code, 0);

            child.state.close().await;
        });
    }

    #[test]
    fn subprocess_wait_timeout_and_kill() {
        bex2_io_core::runtime_handle().block_on(async {
            let opts = default_opts();
            #[cfg(windows)]
            let (prog, args) = (
                "cmd".to_string(),
                vec!["/C".to_string(), "ping -n 10 127.0.0.1 > nul".to_string()],
            );
            #[cfg(not(windows))]
            let (prog, args) = ("sleep".to_string(), vec!["10".to_string()]);

            let Ok(child) = spawn_subprocess_on_reactor(prog, &args, opts) else {
                panic!("spawn sleep failed");
            };

            let short = BigInt(20_000_000_i64.to_le_bytes().to_vec());
            let err = child.state.wait(Some(short)).await.unwrap_err();
            assert!(matches!(err, WaitError::Timeout(_)));

            let neg = BigInt((-1_i64).to_le_bytes().to_vec());
            let bad = child.state.wait(Some(neg)).await.unwrap_err();
            assert!(matches!(bad, WaitError::InvalidArgument(_)));

            child.state.kill().await.unwrap();
            let exit = child.state.wait(None).await.unwrap();
            assert_ne!(exit.exit_code, 0);
        });
    }
}
