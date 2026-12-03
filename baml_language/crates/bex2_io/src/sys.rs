//! Async system/process builtins (`baml.sys._shell`, `baml.sys._run`,
//! `baml.sys.pid`, `baml.sys.current_dir`, `baml.sys.platform`).
//!
//! Note: `baml.sys._sleep` lives in `bex2_scheduler` with zero Tokio dependency
//! and is intentionally NOT duplicated here.

use std::{ffi::c_void, process::Stdio, sync::Arc, time::Duration};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    object::{ClassObject, OSWorkerHeader},
    value::Value,
};
use bex2_scheduler::extract_delay_nanos;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::{
    operation::{ErrorClasses, IoError, IoPayload, fail_start, start_operation},
    value_conv::{
        extract_bytes_arc, extract_optional_string_map, extract_string, extract_string_array,
        read_instance_slot,
    },
};

struct ProcessOptionsOwned {
    cwd: Option<String>,
    env: Option<Vec<(String, Option<String>)>>,
    inherit_env: bool,
    timeout: Option<Duration>,
    input: Option<Arc<[u8]>>,
    stdin: String,
    stdout: String,
    stderr: String,
}

fn extract_process_options(val: Value) -> ProcessOptionsOwned {
    // `_ProcessOptions` slots:
    // 0: cwd: string?
    // 1: env: map<string, string?>?
    // 2: inherit_env: bool
    // 3: timeout: Duration? (Duration slot 0 = _nanoseconds: bigint)
    // 4: input: (string | uint8array)?
    // 5: stdin: string
    // 6: stdout: string
    // 7: stderr: string
    let cwd_v = read_instance_slot(val, 0);
    let cwd = if cwd_v.is_null() {
        None
    } else {
        extract_string(cwd_v)
    };
    let env_v = read_instance_slot(val, 1);
    let env = if env_v.is_null() {
        None
    } else {
        Some(extract_optional_string_map(env_v))
    };
    let inherit_env = read_instance_slot(val, 2).as_bool().unwrap_or(true);
    let timeout_v = read_instance_slot(val, 3);
    let timeout = if timeout_v.is_null() {
        None
    } else {
        let nanos_val = read_instance_slot(timeout_v, 0);
        let nanos = extract_delay_nanos(nanos_val);
        (nanos > 0).then(|| Duration::from_nanos(nanos))
    };
    let input_v = read_instance_slot(val, 4);
    let input = if input_v.is_null() {
        None
    } else {
        extract_bytes_arc(input_v)
    };
    let stdin = extract_string(read_instance_slot(val, 5)).unwrap_or_else(|| "inherit".to_string());
    let stdout =
        extract_string(read_instance_slot(val, 6)).unwrap_or_else(|| "inherit".to_string());
    let stderr =
        extract_string(read_instance_slot(val, 7)).unwrap_or_else(|| "inherit".to_string());
    ProcessOptionsOwned {
        cwd,
        env,
        inherit_env,
        timeout,
        input,
        stdin,
        stdout,
        stderr,
    }
}

fn map_stdio(mode: &str) -> Stdio {
    match mode {
        "pipe" => Stdio::piped(),
        "ignore" => Stdio::null(),
        _ => Stdio::inherit(),
    }
}

async fn run_command_async(
    program: String,
    args: Vec<String>,
    opts: ProcessOptionsOwned,
    proc_out_cls_addr: usize,
) -> Result<IoPayload, IoError> {
    let mut cmd = tokio::process::Command::new(&program);
    cmd.args(&args);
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
    if opts.input.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(map_stdio(&opts.stdin));
    }
    cmd.stdout(map_stdio(&opts.stdout));
    cmd.stderr(map_stdio(&opts.stderr));
    cmd.kill_on_drop(true);

    let mut child = cmd
        .spawn()
        .map_err(|e| IoError::Io(format!("Failed to spawn '{program}': {e}")))?;

    let stdin_pipe = child.stdin.take();
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let input_bytes = opts.input;

    // Write stdin and drain stdout/stderr concurrently inside the single timeout
    // wrapper to eliminate both pipe buffer deadlocks and stdin timeout bypasses.
    let io_and_wait = async {
        let write_stdin = async {
            if let (Some(bytes), Some(mut stdin)) = (input_bytes, stdin_pipe) {
                if let Err(e) = stdin.write_all(bytes.as_ref()).await
                    && e.kind() != std::io::ErrorKind::BrokenPipe
                {
                    return Err(IoError::Io(format!(
                        "Failed to write stdin for '{program}': {e}"
                    )));
                }
                let _ = stdin.shutdown().await;
            }
            Ok::<(), IoError>(())
        };

        let read_stdout = async {
            let mut buf = Vec::new();
            if let Some(mut stdout) = stdout_pipe {
                stdout.read_to_end(&mut buf).await.map_err(|e| {
                    IoError::Io(format!("Failed to read stdout for '{program}': {e}"))
                })?;
            }
            Ok::<Vec<u8>, IoError>(buf)
        };

        let read_stderr = async {
            let mut buf = Vec::new();
            if let Some(mut stderr) = stderr_pipe {
                stderr.read_to_end(&mut buf).await.map_err(|e| {
                    IoError::Io(format!("Failed to read stderr for '{program}': {e}"))
                })?;
            }
            Ok::<Vec<u8>, IoError>(buf)
        };

        let wait_child = async {
            child
                .wait()
                .await
                .map_err(|e| IoError::Io(format!("Process '{program}' failed: {e}")))
        };

        let ((), stdout_buf, stderr_buf, status) =
            futures::try_join!(write_stdin, read_stdout, read_stderr, wait_child)?;
        Ok::<std::process::Output, IoError>(std::process::Output {
            status,
            stdout: stdout_buf,
            stderr: stderr_buf,
        })
    };

    let output = if let Some(limit) = opts.timeout {
        match tokio::time::timeout(limit, io_and_wait).await {
            Ok(res) => res?,
            Err(_) => {
                return Err(IoError::Timeout {
                    message: format!("Process '{program}' timed out"),
                    timeout_type: "timeout",
                });
            }
        }
    } else {
        io_and_wait.await?
    };

    #[cfg(unix)]
    let (exit_code, signal) = {
        use std::os::unix::process::ExitStatusExt;
        if let Some(code) = output.status.code() {
            (i64::from(code), None)
        } else if let Some(sig) = output.status.signal() {
            (i64::from(128 + sig), Some(i64::from(sig)))
        } else {
            (-1, None)
        }
    };
    #[cfg(not(unix))]
    let (exit_code, signal) = (i64::from(output.status.code().unwrap_or(-1)), None);

    Ok(IoPayload::ProcessOutput {
        class: proc_out_cls_addr as *const ClassObject,
        stdout: Arc::from(output.stdout.into_boxed_slice()),
        stderr: Arc::from(output.stderr.into_boxed_slice()),
        exit_code,
        signal,
    })
}

/// `baml.sys._shell(command: string, options: _ProcessOptions) -> ProcessOutput`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_sys_shell_start(
    worker_header: *mut OSWorkerHeader,
    proc_out_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    invalid_arg_cls: *const ClassObject,
    cmd_hdr: usize,
    cmd_pay: usize,
    opts_hdr: usize,
    opts_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        invalid_arg: invalid_arg_cls,
        ..ErrorClasses::default()
    };
    let Some(command) = extract_string(Value::from_parts(cmd_hdr, cmd_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.sys.shell: command must be a string".to_string()),
        );
    };
    let opts = extract_process_options(Value::from_parts(opts_hdr, opts_pay));
    let proc_out_cls_addr = proc_out_cls as usize;

    #[cfg(windows)]
    let (program, args) = ("cmd".to_string(), vec!["/C".to_string(), command]);
    #[cfg(not(windows))]
    let (program, args) = ("sh".to_string(), vec!["-c".to_string(), command]);

    start_operation(worker, classes, async move {
        run_command_async(program, args, opts, proc_out_cls_addr).await
    })
}

/// `baml.sys._run(program: string, args: string[], options: _ProcessOptions) -> ProcessOutput`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_sys_run_start(
    worker_header: *mut OSWorkerHeader,
    proc_out_cls: *const ClassObject,
    io_err_cls: *const ClassObject,
    timeout_err_cls: *const ClassObject,
    invalid_arg_cls: *const ClassObject,
    prog_hdr: usize,
    prog_pay: usize,
    args_hdr: usize,
    args_pay: usize,
    opts_hdr: usize,
    opts_pay: usize,
) -> *mut c_void {
    let worker = unsafe { &mut *worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        timeout: timeout_err_cls,
        invalid_arg: invalid_arg_cls,
        ..ErrorClasses::default()
    };
    let Some(program) = extract_string(Value::from_parts(prog_hdr, prog_pay)) else {
        return fail_start(
            worker,
            classes,
            IoError::InvalidArgument("baml.sys.run: program must be a string".to_string()),
        );
    };
    let args = extract_string_array(Value::from_parts(args_hdr, args_pay));
    let opts = extract_process_options(Value::from_parts(opts_hdr, opts_pay));
    let proc_out_cls_addr = proc_out_cls as usize;

    start_operation(worker, classes, async move {
        run_command_async(program, args, opts, proc_out_cls_addr).await
    })
}

/// `baml.sys.pid() -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_sys_pid_start(worker_header: *mut OSWorkerHeader) -> *mut c_void {
    let worker = unsafe { &*worker_header.cast::<OSWorker>() };
    start_operation(worker, ErrorClasses::default(), async move {
        Ok(IoPayload::Int(i64::from(std::process::id())))
    })
}

/// `baml.sys.current_dir() -> string`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_sys_current_dir_start(
    worker_header: *mut OSWorkerHeader,
    io_err_cls: *const ClassObject,
) -> *mut c_void {
    let worker = unsafe { &*worker_header.cast::<OSWorker>() };
    let classes = ErrorClasses {
        io: io_err_cls,
        ..ErrorClasses::default()
    };
    start_operation(worker, classes, async move {
        let dir = std::env::current_dir()
            .map_err(|e| IoError::Io(format!("Failed to get current_dir: {e}")))?;
        Ok(IoPayload::String(dir.to_string_lossy().into_owned()))
    })
}

/// `baml.sys.platform() -> string`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_io_sys_platform_start(
    worker_header: *mut OSWorkerHeader,
) -> *mut c_void {
    let worker = unsafe { &*worker_header.cast::<OSWorker>() };
    start_operation(worker, ErrorClasses::default(), async move {
        Ok(IoPayload::String(std::env::consts::OS.to_string()))
    })
}
