//! A process that forwards signals must let the child finish its own signal
//! cleanup: `baml run` for the program it runs, and a program for the processes
//! it opted in.
#![cfg(unix)]

mod common;

use std::{
    fs::File,
    io::{Read as _, Write as _},
    net::TcpListener,
    os::{
        fd::FromRawFd as _,
        unix::{
            fs::PermissionsExt as _,
            process::{CommandExt as _, ExitStatusExt as _},
        },
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

const CHILD: &str = r#"#!/bin/sh
on_signal() {
    printf '%s\n' "$1" >> received
    while [ ! -f allow-exit ]; do sleep 0.05; done
    exit 23
}
trap 'on_signal INT' INT
trap 'on_signal TERM' TERM
trap 'on_signal HUP' HUP
printf '%s\n' "$$" > child-pid
: > ready
while :; do sleep 0.05; done
"#;

/// A linker whose output is `child.sh`, which so becomes the program that
/// `baml run` starts. BAML code cannot handle signals itself.
const LINKER: &str = r#"#!/bin/sh
while [ "$1" != -o ]; do shift; done
cp child.sh "$2"
chmod +x "$2"
"#;

// Every test owns its process group, including on assertion failure. Never leave
// the long-lived signal fixture behind or signal the test runner's own group.
struct ProcessGroup(Child);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        let pid = libc::pid_t::try_from(self.0.id()).unwrap();
        #[expect(
            unsafe_code,
            reason = "terminate only this fixture's dedicated process group"
        )]
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
        let _ = self.0.wait();
    }
}

fn wait_for(path: &Path, parent: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !path.exists() {
        assert!(
            parent.try_wait().unwrap().is_none(),
            "parent exited before {}",
            path.display()
        );
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {}",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait(parent: &mut Child) -> ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if let Some(status) = parent.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "parent did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn send(pid: u32, signal: i32) {
    let pid = libc::pid_t::try_from(pid).unwrap();
    #[expect(unsafe_code, reason = "signal a live fixture PID")]
    let result = unsafe { libc::kill(pid, signal) };
    assert_eq!(
        result,
        0,
        "kill failed: {}",
        std::io::Error::last_os_error()
    );
}

fn command(binary: &Path, directory: &Path) -> Command {
    let mut cmd = Command::new(binary);
    cmd.current_dir(directory)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_TELEMETRY", "off")
        .env("DO_NOT_TRACK", "1")
        .env("BOUNDARY_API_KEY", "local")
        .env_remove("BOUNDARY_PROJECT")
        .env_remove("BOUNDARY_API_URL")
        .env_remove("BAML_CONTEXT")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let linker = directory.join("linker.sh");
    if linker.exists() {
        cmd.env("BAML_CC", linker);
    }
    cmd
}

fn source(operation: &str, after: &str) -> String {
    format!(
        r#"
function main() -> void {{
    let result = {operation};
    baml.fs.write("parent-finished", "yes");
    {after}
    baml.sys.exit(result.exit_code);
}}
"#
    )
}

/// The program starts `child.sh` with `operation`, or is `child.sh` itself.
fn fixture(operation: Option<&str>, after: &str, packed: bool) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    if let Some(operation) = operation {
        common::write_project(tmp.path(), &source(operation, after));
    } else {
        common::write_project(tmp.path(), "function main() -> int {\n    1\n}\n");
        let linker = tmp.path().join("linker.sh");
        std::fs::write(&linker, LINKER).unwrap();
        std::fs::set_permissions(&linker, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(tmp.path().join("child.sh"), CHILD).unwrap();
    let binary = if packed {
        let built = common::ensure_built();
        let binary = tmp.path().join("parent");
        let output = command(&built.baml_cli, tmp.path())
            .args(["build", "main", "-o"])
            .arg(&binary)
            .output()
            .unwrap();
        assert!(output.status.success(), "pack failed: {output:?}");
        binary
    } else {
        common::baml_cli()
    };
    (tmp, binary)
}

fn spawn(binary: &Path, directory: &Path, packed: bool) -> ProcessGroup {
    let mut cmd = command(binary, directory);
    if !packed {
        cmd.args(["run", "main"]);
    }
    ProcessGroup(cmd.process_group(0).spawn().unwrap())
}

fn assert_forwarding(operation: Option<&str>, packed: bool) {
    for (signal, name) in [
        (libc::SIGINT, "INT"),
        (libc::SIGTERM, "TERM"),
        (libc::SIGHUP, "HUP"),
    ] {
        let (tmp, binary) = fixture(operation, "", packed);
        let mut parent = spawn(&binary, tmp.path(), packed);
        wait_for(&tmp.path().join("ready"), &mut parent.0);
        send(parent.0.id(), signal);
        wait_for(&tmp.path().join("received"), &mut parent.0);
        assert!(
            parent.0.try_wait().unwrap().is_none(),
            "parent abandoned child cleanup"
        );
        assert!(!tmp.path().join("parent-finished").exists());
        std::fs::write(tmp.path().join("allow-exit"), "").unwrap();
        assert_eq!(wait(&mut parent.0).code(), Some(23));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("received")).unwrap(),
            format!("{name}\n")
        );
        assert_eq!(
            tmp.path().join("parent-finished").exists(),
            operation.is_some()
        );
    }
}

#[test]
fn baml_run_forwards_signals_and_waits_for_program_cleanup() {
    assert_forwarding(None, false);
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn run_forwards_signals_and_waits_for_child_cleanup() {
    assert_forwarding(
        Some(r#"baml.sys.run("/bin/sh", args = ["child.sh"], forward_signals = true)"#),
        false,
    );
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn packed_run_forwards_signals_and_waits_for_child_cleanup() {
    assert_forwarding(
        Some(r#"baml.sys.run("/bin/sh", args = ["child.sh"], forward_signals = true)"#),
        true,
    );
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn shell_forwards_signals_to_its_shell() {
    assert_forwarding(
        Some(r#"baml.sys.shell("exec /bin/sh child.sh", forward_signals = true)"#),
        false,
    );
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn subprocess_keeps_forwarding_after_handle_close() {
    assert_forwarding(
        Some(
            r#"{
        let child = baml.sys.subprocess("/bin/sh", args = ["child.sh"], forward_signals = true);
        child.close();
        child.wait()
    }"#,
        ),
        false,
    );
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn child_exit_restores_root_signal_cancellation() {
    let (tmp, binary) = fixture(
        Some(r#"baml.sys.run("/bin/sh", args = ["-c", "exit 0"], forward_signals = true)"#),
        r#"
        defer { baml.fs.write("root-cleanup", "yes"); }
        let server = baml.http.Server.bind("127.0.0.1:0");
        baml.fs.write("waiting", "yes");
        server.serve((req) -> { baml.http.Response.new(200, {}, b"ok") });
        "#,
        false,
    );
    let mut parent = spawn(&binary, tmp.path(), false);
    wait_for(&tmp.path().join("waiting"), &mut parent.0);
    send(parent.0.id(), libc::SIGTERM);
    assert_eq!(wait(&mut parent.0).signal(), Some(libc::SIGTERM));
    assert!(tmp.path().join("root-cleanup").exists());
}

fn open_pty() -> (File, File) {
    let (mut master, mut slave) = (-1, -1);
    #[expect(
        unsafe_code,
        reason = "open a fixture PTY and transfer its descriptors to File"
    )]
    unsafe {
        assert_eq!(
            libc::openpty(
                &raw mut master,
                &raw mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut()
            ),
            0
        );
        // No consumer drains terminal echo. On macOS a session leader can
        // block in exit until that output is consumed, so disable echo here.
        let mut settings: libc::termios = std::mem::zeroed();
        assert_eq!(libc::tcgetattr(slave, &raw mut settings), 0);
        settings.c_lflag |= libc::ISIG;
        settings.c_lflag &= !(libc::ECHO | libc::ECHONL);
        settings.c_cc[libc::VINTR] = 3;
        assert_eq!(
            libc::tcsetattr(slave, libc::TCSANOW, &raw const settings),
            0
        );
        assert_ne!(libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC), -1);
        assert_ne!(libc::fcntl(slave, libc::F_SETFD, libc::FD_CLOEXEC), -1);
        (File::from_raw_fd(master), File::from_raw_fd(slave))
    }
}

fn attach_controlling_pty(cmd: &mut Command, slave: File) {
    cmd.stdin(slave);
    #[allow(
        clippy::useless_conversion,
        reason = "ioctl request types differ on macOS and Linux"
    )]
    #[expect(
        unsafe_code,
        reason = "pre-exec uses only session/TTY syscalls and reads errno"
    )]
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1
                || libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY.into(), 0) == -1
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[derive(Clone, Copy)]
enum PtySignal {
    TerminalCtrlC,
    HostSigint,
    TerminalHangup,
    HostSighup,
}

const RUN_CHILD: &str = r#"baml.sys.run("/bin/sh", args = ["child.sh"], forward_signals = true)"#;

fn assert_pty_signal(operation: Option<&str>, case: PtySignal) {
    let (tmp, binary) = fixture(operation, "", false);
    let (master, slave) = open_pty();
    let mut cmd = command(&binary, tmp.path());
    cmd.args(["run", "main"]);
    attach_controlling_pty(&mut cmd, slave);
    let mut parent = ProcessGroup(cmd.spawn().unwrap());
    drop(cmd); // Release the builder's copy of the slave descriptor.
    // Drop the master before the process guard on a panic, unblocking any TTY drain.
    let mut master = Some(master);
    wait_for(&tmp.path().join("ready"), &mut parent.0);
    let expected = match case {
        PtySignal::TerminalCtrlC => {
            master.as_mut().unwrap().write_all(&[3]).unwrap(); // The terminal's VINTR (Ctrl-C).
            "INT\n"
        }
        PtySignal::HostSigint => {
            send(parent.0.id(), libc::SIGINT);
            "INT\n"
        }
        PtySignal::TerminalHangup => {
            drop(master.take());
            "HUP\n"
        }
        PtySignal::HostSighup => {
            send(parent.0.id(), libc::SIGHUP);
            "HUP\n"
        }
    };
    wait_for(&tmp.path().join("received"), &mut parent.0);
    std::thread::sleep(Duration::from_millis(200));
    assert!(parent.0.try_wait().unwrap().is_none());
    std::fs::write(tmp.path().join("allow-exit"), "").unwrap();
    assert_eq!(wait(&mut parent.0).code(), Some(23));
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("received")).unwrap(),
        expected
    );
    drop(master);
}

#[test]
fn baml_run_terminal_ctrl_c_is_not_delivered_twice() {
    assert_pty_signal(None, PtySignal::TerminalCtrlC);
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn terminal_ctrl_c_is_not_delivered_twice() {
    assert_pty_signal(Some(RUN_CHILD), PtySignal::TerminalCtrlC);
}

#[test]
fn baml_run_host_only_sigint_is_forwarded_with_terminal_stdin() {
    assert_pty_signal(None, PtySignal::HostSigint);
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn host_only_sigint_is_forwarded_with_terminal_stdin() {
    assert_pty_signal(Some(RUN_CHILD), PtySignal::HostSigint);
}

#[test]
fn baml_run_terminal_hangup_is_forwarded_by_session_leader() {
    assert_pty_signal(None, PtySignal::TerminalHangup);
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn terminal_hangup_is_forwarded_by_session_leader() {
    assert_pty_signal(Some(RUN_CHILD), PtySignal::TerminalHangup);
}

#[test]
fn baml_run_host_only_sighup_is_forwarded_with_terminal_stdin() {
    assert_pty_signal(None, PtySignal::HostSighup);
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn host_only_sighup_is_forwarded_with_terminal_stdin() {
    assert_pty_signal(Some(RUN_CHILD), PtySignal::HostSighup);
}

#[cfg(target_os = "linux")]
#[test]
fn baml_run_session_leader_exit_sighup_is_not_delivered_twice() {
    assert_session_leader_exit(None);
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn session_leader_exit_sighup_is_not_delivered_twice() {
    assert_session_leader_exit(Some(RUN_CHILD));
}

#[cfg(target_os = "linux")]
fn assert_session_leader_exit(operation: Option<&str>) {
    let (tmp, binary) = fixture(operation, "", false);
    let (master, slave) = open_pty();
    let mut cmd = command(Path::new("/bin/sh"), tmp.path());
    cmd.args([
        "-c",
        r#""$1" run main &
while [ ! -f ready ]; do sleep 0.05; done
exit 0"#,
        "sh",
        binary.to_str().unwrap(),
    ]);
    attach_controlling_pty(&mut cmd, slave);
    let mut leader = ProcessGroup(cmd.spawn().unwrap());
    drop(cmd); // Release the builder's copy of the slave descriptor.
    // Drop the master before the process guard on a panic, unblocking any TTY drain.
    let _master = master;
    assert!(wait(&mut leader.0).success());
    let deadline = Instant::now() + Duration::from_secs(60);
    while !tmp.path().join("received").exists() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for child SIGHUP"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(200));
    assert!(!tmp.path().join("parent-finished").exists());
    std::fs::write(tmp.path().join("allow-exit"), "").unwrap();
    while operation.is_some() && !tmp.path().join("parent-finished").exists() {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for parent-finished"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("received")).unwrap(),
        "HUP\n"
    );
}

fn build_wrapper(directory: &Path) -> PathBuf {
    let built = common::ensure_built();
    let wrapper = directory.join("wrapper");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let output = command(&built.baml_cli, directory)
        .args(["build", "--project-dir"])
        .arg(repo.join("baml_language/wrapper"))
        .arg("main")
        .arg("--output")
        .arg(&wrapper)
        .env("BAML_WRAPPER_BCS_TELEMETRY", "off")
        .output()
        .unwrap();
    assert!(output.status.success(), "wrapper build failed: {output:?}");
    wrapper
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn wrapper_forwards_signals_for_delegated_commands_and_version() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("wrapper-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let selected_cli = tmp.path().join("selected-cli");
    std::fs::write(&selected_cli, CHILD).unwrap();
    std::fs::set_permissions(&selected_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let wrapper = build_wrapper(tmp.path());

    for args in [["check"], ["--version"]] {
        for (signal, name) in [
            (libc::SIGINT, "INT"),
            (libc::SIGTERM, "TERM"),
            (libc::SIGHUP, "HUP"),
        ] {
            for name in ["ready", "received", "allow-exit", "child-pid"] {
                let _ = std::fs::remove_file(tmp.path().join(name));
            }
            let mut parent = ProcessGroup(
                command(&wrapper, tmp.path())
                    .args(args)
                    .env("BAML_HOME", &home)
                    .env("BAML_TOOLCHAIN", &selected_cli)
                    .env("BAML_WRAPPER_BCS_TELEMETRY", "off")
                    .process_group(0)
                    .spawn()
                    .unwrap(),
            );
            wait_for(&tmp.path().join("ready"), &mut parent.0);
            send(parent.0.id(), signal);
            wait_for(&tmp.path().join("received"), &mut parent.0);
            assert!(
                parent.0.try_wait().unwrap().is_none(),
                "wrapper abandoned CLI cleanup"
            );
            std::fs::write(tmp.path().join("allow-exit"), "").unwrap();
            assert_eq!(wait(&mut parent.0).code(), Some(23));
            assert_eq!(
                std::fs::read_to_string(tmp.path().join("received")).unwrap(),
                format!("{name}\n")
            );
            let pid: libc::pid_t = std::fs::read_to_string(tmp.path().join("child-pid"))
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            #[expect(
                unsafe_code,
                reason = "query the fixture child's liveness without sending a signal"
            )]
            let alive = unsafe { libc::kill(pid, 0) };
            assert_eq!(alive, -1, "selected CLI still alive after wrapper exit");
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ESRCH)
            );
        }
    }
}

#[test]
#[ignore = "the native runtime does not implement `forward_signals` yet"]
fn wrapper_cancels_background_refresh_when_cli_exits_by_signal() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("wrapper-home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = true\n").unwrap();
    let selected_cli = tmp.path().join("selected-cli");
    std::fs::write(
        &selected_cli,
        "#!/bin/sh\n: > ready\nwhile :; do sleep 0.05; done\n",
    )
    .unwrap();
    std::fs::set_permissions(&selected_cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    let wrapper = build_wrapper(tmp.path());

    // Accept the wrapper's background freshness request and hold it open so an
    // uncancelled refresh would block for PASSIVE_REFRESH_TIMEOUT_SECONDS (5s).
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let _ = accepted_tx.send(stream);
        }
    });

    let mut parent = ProcessGroup(
        command(&wrapper, tmp.path())
            .arg("check")
            .env("BAML_HOME", &home)
            .env("BAML_TOOLCHAIN", &selected_cli)
            .env("BAML_MANIFEST_BASE_URL", format!("http://{addr}"))
            .env("BAML_WRAPPER_BCS_TELEMETRY", "off")
            .process_group(0)
            .spawn()
            .unwrap(),
    );
    wait_for(&tmp.path().join("ready"), &mut parent.0);
    let _stalled_refresh = accepted_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("wrapper did not start background refresh request");

    let sent = Instant::now();
    send(parent.0.id(), libc::SIGTERM);
    let status = wait(&mut parent.0);
    let elapsed = sent.elapsed();

    let mut stderr = String::new();
    parent
        .0
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    assert_eq!(status.code(), Some(128 + libc::SIGTERM), "stderr: {stderr}");
    assert!(
        elapsed < Duration::from_secs(3),
        "wrapper stalled for {elapsed:?} waiting on background refresh; stderr: {stderr}"
    );
    assert!(
        !stderr.contains("Warning:"),
        "unexpected warning on stderr after signal exit: {stderr}"
    );
}
