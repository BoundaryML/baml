// Child-process behavior of `baml.sys.shell`, `baml.sys.run`, and
// `baml.sys.subprocess`: captured output, exit statuses, process options,
// environment handling, pipes, timeouts, and handle cleanup.
//
// Tests that need a POSIX shell or POSIX utilities live in the
// `process_unix` testset. Behaviors that exist on every platform pick their
// command with `baml.sys.platform()` and run everywhere.

function proc_is_windows() -> bool {
    baml.sys.platform() == "windows"
}

// ============================================================================
// shell(capture_output = true)
// ============================================================================

// The command line goes to a real shell, so a pipeline connects two programs.
function proc_shell_pipe() -> string {
    baml.sys
        .shell("echo 'hello world' | tr 'a-z' 'A-Z'", capture_output = true)
        .stdout.to_string()
}

function proc_shell_stderr() -> string {
    baml.sys
        .shell("echo 'error output' >&2", capture_output = true)
        .stderr.to_string()
}

// `stderr` is the raw byte buffer, not a decoded string.
function proc_shell_stderr_prefix() -> uint8array {
    own stderr = baml.sys.shell("echo err >&2", capture_output = true).stderr;
    stderr.slice(0, 3)
}

// `cwd` sets the shell's working directory. On Windows, `cmd /c cd` prints the
// inherited directory whether the outer shell is PowerShell or cmd.exe
// (PowerShell's bare `cd` prints nothing).
function proc_shell_cwd() -> string {
    if (proc_is_windows()) {
        baml.sys
            .shell(
                "cmd /c cd",
                cwd = "C:\\Windows\\Temp",
                capture_output = true,
            )
            .stdout.to_string()
            .trim()
            .to_lower_case()
    } else {
        baml.sys
            .shell("pwd", cwd = "/tmp", capture_output = true)
            .stdout.to_string()
            .trim()
    }
}

function proc_shell_cwd_dir_name() -> string {
    if (proc_is_windows()) {
        "temp"
    } else {
        "tmp"
    }
}

test "shell_cwd_sets_working_directory" {
    assert.is_true(proc_shell_cwd().includes(proc_shell_cwd_dir_name()))
}

// ============================================================================
// run(capture_output = true)
// ============================================================================

// A non-zero exit is reported in `exit_code`; it does not throw.
function proc_run_failing_exit_code() -> int {
    if (proc_is_windows()) {
        baml.sys.run("cmd", args = ["/c", "exit 1"], capture_output = true).exit_code
    } else {
        baml.sys.run("false", args = [], capture_output = true).exit_code
    }
}

test "run_nonzero_exit_is_returned" {
    assert.equal(proc_run_failing_exit_code(), 1)
}

// Each element of `args` reaches the program as one argument.
function proc_run_args_stdout() -> string {
    if (proc_is_windows()) {
        baml.sys
            .run(
                "cmd",
                args = ["/c", "echo hello world"],
                capture_output = true,
            )
            .stdout.to_string()
            .trim()
    } else {
        baml.sys
            .run(
                "printf",
                args = ["%s %s", "hello", "world"],
                capture_output = true,
            )
            .stdout.to_string()
    }
}

test "run_passes_args" {
    assert.equal(proc_run_args_stdout(), "hello world")
}

function proc_run_stderr() -> string {
    if (proc_is_windows()) {
        baml.sys
            .run("cmd", args = ["/c", "echo err 1>&2"], capture_output = true)
            .stderr.to_string()
    } else {
        baml.sys
            .run("sh", args = ["-c", "echo err >&2"], capture_output = true)
            .stderr.to_string()
    }
}

test "run_captures_stderr" {
    assert.is_true(proc_run_stderr().includes("err"))
}

function proc_run_cwd() -> string {
    if (proc_is_windows()) {
        baml.sys
            .run(
                "cmd",
                args = ["/c", "cd"],
                cwd = "C:\\Windows\\Temp",
                capture_output = true,
            )
            .stdout.to_string()
            .trim()
    } else {
        baml.sys
            .run("pwd", args = [], cwd = "/tmp", capture_output = true)
            .stdout.to_string()
            .trim()
    }
}

function proc_run_cwd_dir_name() -> string {
    if (proc_is_windows()) {
        "Temp"
    } else {
        "tmp"
    }
}

test "run_cwd_sets_working_directory" {
    assert.is_true(proc_run_cwd().includes(proc_run_cwd_dir_name()))
}

// `input` is written to the child's stdin.
function proc_run_stdin_echo() -> string {
    if (proc_is_windows()) {
        baml.sys
            .run(
                "findstr",
                args = [".*"],
                input = "hello from stdin",
                capture_output = true,
            )
            .stdout.to_string()
            .trim()
    } else {
        baml.sys
            .run(
                "cat",
                args = [],
                input = "hello from stdin",
                capture_output = true,
            )
            .stdout.to_string()
    }
}

test "run_feeds_input_to_stdin" {
    assert.equal(proc_run_stdin_echo(), "hello from stdin")
}

// A child that outlives `timeout` makes `run` throw instead of returning output.
function proc_run_timeout_throws() -> bool {
    {
        if (proc_is_windows()) {
            baml.sys.run(
                "ping",
                args = ["-n", "11", "127.0.0.1"],
                timeout = baml.time.Duration.from_milliseconds(100),
                capture_output = true,
            );
        } else {
            baml.sys.run(
                "sleep",
                args = ["10"],
                timeout = baml.time.Duration.from_milliseconds(100),
                capture_output = true,
            );
        }
        false
    } catch (e) {
        baml.errors.Timeout => true,
    }
}

test "run_timeout_throws" {
    assert.is_true(proc_run_timeout_throws())
}

// Without `capture_output` the child inherits stdio, and its status is still
// returned.
function proc_run_inherited_exit_code() -> int {
    if (proc_is_windows()) {
        baml.sys.run("cmd", args = ["/c", "exit 17"]).exit_code
    } else {
        baml.sys.run("sh", args = ["-c", "exit 17"]).exit_code
    }
}

test "run_inherited_stdio_returns_status" {
    assert.equal(proc_run_inherited_exit_code(), 17)
}

// Failing to launch the program at all is an `Io` error, unlike a non-zero exit.
function proc_run_missing_executable_throws_io() -> bool {
    own program = if (proc_is_windows()) {
        "Z:/definitely-missing-baml-executable.exe"
    } else {
        "/definitely-missing-baml-executable"
    };
    {
        baml.sys.run(program);
        false
    } catch (e) {
        baml.errors.Io => true,
    }
}

test "run_missing_executable_throws_io" {
    assert.is_true(proc_run_missing_executable_throws_io())
}

// A child that exits without reading its 1 MiB of input still yields its
// status and output, rather than a broken-pipe error.
function proc_run_child_closes_stdin_early() -> baml.sys.ProcessOutput {
    own input = "x".repeat(1048576);
    own timeout = baml.time.Duration.from_seconds(5);
    if (proc_is_windows()) {
        baml.sys.run(
            "cmd.exe",
            args = ["/D", "/C", "echo done & exit /b 7"],
            input = input,
            timeout = timeout,
            capture_output = true,
        )
    } else {
        baml.sys.run(
            "sh",
            args = ["-c", "printf done; exit 7"],
            input = input,
            timeout = timeout,
            capture_output = true,
        )
    }
}

test "run_child_closing_stdin_early_keeps_exit_code" {
    assert.equal(proc_run_child_closes_stdin_early().exit_code, 7)
}

test "run_child_closing_stdin_early_keeps_stdout" {
    assert.equal(
        proc_run_child_closes_stdin_early().stdout
            .to_string()
            .trim(),
        "done",
    )
}

// ============================================================================
// subprocess(): wait timeouts
// ============================================================================

// Outcome of waiting on a child that blocks until it reads a line: "ok", or
// the first property that failed.
function proc_wait_timeout_outcome() -> string {
    own child = if (proc_is_windows()) {
        baml.sys.subprocess(
            "cmd.exe",
            args = ["/D", "/C", "set /p ready= & exit /b 7"],
            stdin = "pipe",
        )
    } else {
        baml.sys.subprocess("sh", args = ["-c", "read line; exit 7"], stdin = "pipe")
    };
    defer {
        child.kill();
    }
    own timed_out = false;
    {
        child.wait(timeout = baml.time.Duration.from_milliseconds(50));
    } catch (e) {
        baml.errors.Timeout => {
            timed_out = true;
        },
    }
    if (!timed_out) {
        return "a blocked child did not time out";
    }
    own rejected = {
        child.wait(timeout = baml.time.Duration.from_milliseconds(-1));
        false
    } catch (e) {
        baml.errors.InvalidArgument => true,
    };
    if (!rejected) {
        return "a negative timeout was accepted";
    }
    borrow input = child.stdin ?? baml.sys.panic("stdin was not piped");
    input.write("finish\n");
    input.close();
    own status = child.wait(timeout = baml.time.Duration.from_seconds(5));
    if (status.exit_code != 7) {
        return `the timed-out wait disturbed the child: exit ${status.exit_code}`;
    }
    if (child.wait(timeout = baml.time.Duration.from_milliseconds(0)).exit_code != 7) {
        return "a repeated wait lost the exit status";
    }
    "ok"
}

test "subprocess_wait_timeout_does_not_terminate_child" {
    assert.equal(proc_wait_timeout_outcome(), "ok")
}

// ============================================================================
// POSIX-only behavior
// ============================================================================

function proc_run_drains_output_while_sending_input() -> bool {
    own output = baml.sys.run(
        "sh",
        args = ["-c", "head -c 200000 /dev/zero; wc -c"],
        input = "x".repeat(200000),
        timeout = baml.time.Duration.from_seconds(2),
        capture_output = true,
    );
    output.ok()
        && output.stdout
            .slice(200000, output.stdout.length())
            .to_string()
            .trim()
            == "200000"
}

// The `timeout` deadline covers writing `input`, even while the child never
// reads it and the pipe is full.
function proc_run_deadline_covers_blocked_stdin() -> bool {
    {
        baml.sys.run(
            "sleep",
            args = ["5"],
            input = "x".repeat(200000),
            timeout = baml.time.Duration.from_milliseconds(50),
            capture_output = true,
        );
        false
    } catch (e) {
        baml.errors.Timeout => true,
    }
}

// The timeout fires well before the 5 s child would have exited.
function proc_run_deadline_covers_blocked_stdin_promptly() -> bool {
    own started = baml.time.Instant.now();
    proc_run_deadline_covers_blocked_stdin();
    started.elapsed().to_milliseconds() < 4000n
}

// `baml.sys.pid` is the ID of the process running the VM, which is the parent
// of any child it spawns directly.
function proc_child_parent_pid() -> int {
    int.parse(
        baml.sys
            .run("sh", args = ["-c", "echo $PPID"], capture_output = true)
            .stdout.to_string()
            .trim(),
    )
}

// ---- environment ----

function proc_env_run_default() -> string {
    "\n"
        + baml.sys
            .run("env", capture_output = true)
            .stdout.to_string()
}

function proc_env_run_overridden() -> string {
    "\n"
        + baml.sys
            .run(
                "env",
                env = map { "BAML_PROCESS_TEST": "1" },
                capture_output = true,
            )
            .stdout.to_string()
}

function proc_env_run_isolated() -> string {
    baml.sys
        .run(
            "env",
            inherit_env = false,
            env = map { "BAML_PROCESS_TEST": "1" },
            capture_output = true,
        )
        .stdout.to_string()
}

function proc_env_run_removed() -> string {
    "\n"
        + baml.sys
            .run("env", env = map { "PATH": null }, capture_output = true)
            .stdout.to_string()
}

function proc_env_shell_inherited() -> string {
    "\n"
        + baml.sys
            .shell(
                "env",
                inherit_env = true,
                env = map { "BAML_PROCESS_TEST": "2" },
                capture_output = true,
            )
            .stdout.to_string()
}

function proc_env_shell_isolated() -> string {
    baml.sys
        .shell(
            "printf '%s' $BAML_PROCESS_TEST",
            inherit_env = false,
            env = map { "BAML_PROCESS_TEST": "3" },
            capture_output = true,
        )
        .stdout.to_string()
}

function proc_env_subprocess_isolated() -> string {
    own child = baml.sys.subprocess(
        "env",
        inherit_env = false,
        env = map { "BAML_PROCESS_TEST": "4" },
        stdout = "pipe",
    );
    defer {
        child.kill();
        child.close();
    }
    own child_env = "";
    for (borrow line in (child.stdout ?? baml.sys.panic("stdout was not piped")).lines()) {
        child_env += line;
    }
    if (!child.wait().ok()) {
        return "bad exit";
    }
    child_env
}

// ---- subprocess pipes ----

// The first line is readable while the child is still running.
function proc_subprocess_first_line_before_exit() -> string {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'first\n'; while :; do :; done"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }
    match (
        (process.stdout ?? baml.sys.panic("stdout is not piped"))
            .lines()
            .next()
    ) {
        borrow line: string => line,
        baml.iter.Done => "",
    }
}

// A child killed after its first line does not report success.
function proc_subprocess_killed_after_first_line_ok() -> bool {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'first\n'; while :; do :; done"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }
    own _ = (process.stdout ?? baml.sys.panic("stdout is not piped"))
        .lines()
        .next();
    process.kill();
    process
        .wait(timeout = baml.time.Duration.from_seconds(2))
        .ok()
}

// `lines()` yields a final line that has no trailing newline.
function proc_subprocess_lines() -> string[] {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'one\ntwo'"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }
    own lines = (process.stdout ?? baml.sys.panic("stdout is not piped"))
        .lines()
        .collect();
    if (!process.wait().ok()) {
        return ["bad exit"];
    }
    lines
}

function proc_subprocess_stdout_text() -> string {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'hello'"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }
    own stdout = (process.stdout ?? baml.sys.panic("stdout is not piped")).text();
    if (!process.wait().ok()) {
        return "bad exit";
    }
    stdout
}

// Each write to stdin is answered before the next one is sent.
function proc_subprocess_incremental_stdin() -> string[] {
    own process = baml.sys.subprocess("cat", args = [], stdin = "pipe", stdout = "pipe");
    defer {
        process.kill();
        process.close();
    }
    own out = (process.stdout ?? baml.sys.panic("stdout is not piped")).lines();
    (process.stdin ?? baml.sys.panic("stdin is not piped")).write("one\n");
    own one = match (out.next()) {
        borrow line: string => line,
        baml.iter.Done => "",
    };
    (process.stdin ?? baml.sys.panic("stdin is not piped")).write("two\n");
    own two = match (out.next()) {
        borrow line: string => line,
        baml.iter.Done => "",
    };
    (process.stdin ?? baml.sys.panic("stdin is not piped")).close();
    if (!process.wait().ok()) {
        return ["bad exit"];
    }
    [one, two]
}

// A read blocked on a silent child ends when its task is cancelled.
function proc_subprocess_read_cancelled() -> string {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "while :; do :; done"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }

    own tok = baml.spawn.CancelToken.new();
    own outcome = scope {
        own read = spawn with tok {
            (process.stdout ?? baml.sys.panic("stdout is not piped"))
                .lines()
                .next()
        };
        own deadline = spawn {
            baml.sys.sleep(baml.time.Duration.from_milliseconds(25n));
            tok.cancel()
        };
        (await read) catch (e) {
            baml.panics.Cancelled => "cancelled",
        }
    };
    match (outcome) {
        borrow line: string => line,
        baml.iter.Done => "eof",
    }
}

// Closing the pipe fails a read that is pending on it.
function proc_subprocess_close_fails_pending_read() -> string {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "while :; do :; done"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }

    own closed = scope {
        own read = spawn { (process.stdout ?? baml.sys.panic("stdout is not piped")).read(1024) };
        baml.sys.sleep(baml.time.Duration.from_milliseconds(25n));
        (process.stdout ?? baml.sys.panic("stdout is not piped")).close();
        {
            await read;
            false
        } catch (e) {
            baml.errors.Io => true,
        }
    };
    if (closed) {
        "closed"
    } else {
        "completed"
    }
}

function proc_subprocess_stderr_pipe_line() -> string {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'boom\n' >&2"],
        stdin = "pipe",
        stdout = "pipe",
        stderr = "pipe",
    );
    defer {
        process.kill();
        process.close();
    }
    match (process.stderr) {
        null => "no pipe",
        borrow err: baml.sys.ReadPipe => match (err.lines().next()) {
            borrow line: string => line,
            baml.iter.Done => "eof",
        },
    }
}

// Only `stderr = "pipe"` exposes a pipe; the default (inherit) and "ignore" do
// not, and neither disturbs the child.
function proc_subprocess_inherited_stderr_has_no_pipe() -> bool {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'x' >&2"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        child.kill();
        child.close();
    }
    child.stderr == null
}

function proc_subprocess_inherited_stderr_exit_ok() -> bool {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'x' >&2"],
        stdin = "pipe",
        stdout = "pipe",
    );
    defer {
        child.kill();
        child.close();
    }
    child.wait().ok()
}

function proc_subprocess_ignored_stderr_has_no_pipe() -> bool {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'x' >&2"],
        stdin = "pipe",
        stdout = "pipe",
        stderr = "ignore",
    );
    defer {
        child.kill();
        child.close();
    }
    child.stderr == null
}

function proc_subprocess_ignored_stderr_exit_ok() -> bool {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "printf 'x' >&2"],
        stdin = "pipe",
        stdout = "pipe",
        stderr = "ignore",
    );
    defer {
        child.kill();
        child.close();
    }
    child.wait().ok()
}

// ---- binary input and backpressure ----

function proc_run_binary_input_round_trips() -> bool {
    own bytes = b"\x00\xff\x80";
    baml.sys.run("cat", input = bytes, capture_output = true).stdout == bytes
}

// The child writes 200 000 bytes before it reads its 200 000 bytes of input,
// so the input writer and the output reader must make progress together.
function proc_subprocess_backpressure_outcome() -> string {
    own process = baml.sys.subprocess(
        "sh",
        args = ["-c", "head -c 200000 /dev/zero; wc -c"],
        stdin = "pipe",
        stdout = "pipe",
        input = "x".repeat(200000),
    );
    defer {
        process.kill();
        process.close();
    }
    own stdout = (process.stdout ?? baml.sys.panic("stdout is not piped")).bytes();
    if (
        !process
            .wait(timeout = baml.time.Duration.from_seconds(2))
            .ok()
    ) {
        return "bad exit";
    }
    stdout.slice(200000, stdout.length()).to_string().trim()
}

// ---- handle lifetime ----

// Launches a child that writes `marker` after 2 s, then drops the handle
// (explicitly closing it twice, or leaving it to the GC). Returns whether
// releasing the handle was prompt.
function proc_launch_marker_child(marker: string, explicit: bool) -> bool {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "sleep 2; printf completed > \"$1\"", "sh", marker],
        stdin = "ignore",
        stdout = "ignore",
        stderr = "ignore",
    );
    own started = baml.time.Instant.now();
    if (explicit) {
        child.close();
        child.close();
    }
    started.elapsed().to_milliseconds() < 1000n
}

function proc_read_marker(marker: string) -> string {
    baml.fs.read(marker) catch (e) {
        baml.errors.Io => "",
        baml.errors.ParseError => "",
    }
}

// Releasing a handle neither blocks nor kills the child: it runs to completion
// and performs its side effect.
function proc_released_child_outcome(explicit: bool) -> string {
    own dir = baml.fs.make_temp_dir("baml-process-test-");
    defer { baml.fs.remove_dir_all(dir) }
    own marker = baml.path.join([dir, "completed"]);
    own released = proc_launch_marker_child(marker, explicit);
    baml.sys.collect_garbage();
    if (!released) {
        return "releasing the handle blocked";
    }
    own started = baml.time.Instant.now();
    // Opening the marker creates it before printf writes the contents, so wait
    // for the contents rather than the file's existence.
    while (proc_read_marker(marker) != "completed") {
        if (started.elapsed().to_milliseconds() > 5000n) {
            return "losing the handle terminated the child";
        }
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20n));
    }
    "ok"
}

// A `defer`red kill in the creating scope terminates the child; further kills
// are harmless and the status stays the same.
function proc_scoped_kill(child: baml.sys.Subprocess) -> void {
    defer {
        child.kill();
    }
}

function proc_scoped_kill_outcome() -> string {
    own child = baml.sys.subprocess("sleep", args = ["5"]);
    proc_scoped_kill(child);
    own status = child.wait();
    child.kill();
    child.kill();
    if (status.signal != 9) {
        return `signal ${status.signal ?? -1}`;
    }
    if (status.exit_code != 137) {
        return `exit ${status.exit_code}`;
    }
    if (child.wait().signal != 9) {
        return "a repeated wait lost the signal";
    }
    "ok"
}

// Closing the child handle does not close a pipe the caller already holds.
function proc_close_keeps_owned_pipe() -> string {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "sleep 0.2; printf completed"],
        stdout = "pipe",
    );
    own lines = (child.stdout ?? baml.sys.panic("stdout missing")).lines();
    own baml.sys.ReadPipeLines { pipe } = lines;
    scope {
        own read = spawn { pipe.bytes().to_string() };
        child.close();
        await read
    }
}

function proc_launch_returning_stdout() -> baml.sys.ReadPipe {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "sleep 0.2; printf completed"],
        stdout = "pipe",
    );
    own lines = (child.stdout ?? baml.sys.panic("stdout missing")).lines();
    own baml.sys.ReadPipeLines { pipe } = lines;
    pipe
}

// Collecting the child handle does not close a pipe that is still reachable.
function proc_gc_keeps_owned_pipe() -> string {
    own pipe = proc_launch_returning_stdout();
    baml.sys.collect_garbage();
    pipe.bytes().to_string()
}

// Killing a child whose input is still being written reports the kill.
function proc_kill_with_pending_input_signal() -> int? {
    own child = baml.sys.subprocess("sleep", args = ["5"], input = "x".repeat(200000));
    child.kill();
    child.kill();
    child.wait().signal
}

// `wait` returns when the child exits, even though a grandchild still holds the
// inherited stdin open.
function proc_wait_before_inherited_stdin_closes_outcome() -> string {
    own child = baml.sys.subprocess(
        "sh",
        args = ["-c", "sleep 2 <&0 & exit 7"],
        input = "x".repeat(200000),
        stdout = "ignore",
        stderr = "ignore",
    );
    own started = baml.time.Instant.now();
    own status = child.wait();
    child.close();
    if (status.exit_code != 7) {
        return `exit ${status.exit_code}`;
    }
    if (started.elapsed().to_milliseconds() >= 1000n) {
        return "wait blocked on the grandchild";
    }
    "ok"
}

testset "process_unix" {
    if (baml.sys.platform() != "windows") {
        test "shell_pipe_connects_commands" {
            assert.equal(proc_shell_pipe(), "HELLO WORLD\n")
        }

        test "shell_captures_stderr" {
            assert.is_true(proc_shell_stderr().includes("error output"))
        }

        test "shell_stderr_is_raw_bytes" {
            assert.equal(proc_shell_stderr_prefix(), b"err")
        }

        test "run_drains_output_while_sending_input" {
            assert.is_true(proc_run_drains_output_while_sending_input())
        }

        test "run_deadline_covers_blocked_stdin" {
            assert.is_true(proc_run_deadline_covers_blocked_stdin())
        }

        test "run_deadline_covers_blocked_stdin_promptly" {
            assert.is_true(proc_run_deadline_covers_blocked_stdin_promptly())
        }

        test "pid_is_the_parent_of_spawned_children" {
            assert.equal(proc_child_parent_pid(), baml.sys.pid())
        }

        test "run_inherits_env_by_default" {
            assert.is_true(proc_env_run_default().includes("\nPATH="))
        }

        test "run_env_overrides_keep_inherited_variables" {
            assert.is_true(proc_env_run_overridden().includes("\nPATH="))
        }

        test "run_env_overrides_apply" {
            assert.is_true(proc_env_run_overridden().includes("BAML_PROCESS_TEST=1\n"))
        }

        test "run_can_disable_env_inheritance" {
            assert.equal(proc_env_run_isolated(), "BAML_PROCESS_TEST=1\n")
        }

        test "run_null_env_value_removes_variable" {
            assert.is_true(!proc_env_run_removed().includes("\nPATH="))
        }

        test "shell_can_inherit_env_explicitly" {
            assert.is_true(proc_env_shell_inherited().includes("\nPATH="))
        }

        test "shell_env_overrides_apply" {
            assert.is_true(proc_env_shell_inherited().includes("BAML_PROCESS_TEST=2\n"))
        }

        test "shell_can_disable_env_inheritance" {
            assert.equal(proc_env_shell_isolated(), "3")
        }

        test "subprocess_can_disable_env_inheritance" {
            assert.equal(proc_env_subprocess_isolated(), "BAML_PROCESS_TEST=4")
        }

        test "subprocess_yields_stdout_before_exit" {
            assert.equal(proc_subprocess_first_line_before_exit(), "first")
        }

        test "subprocess_killed_child_is_not_ok" {
            assert.is_true(!proc_subprocess_killed_after_first_line_ok())
        }

        test "subprocess_lines_include_unterminated_last_line" {
            assert.equal(proc_subprocess_lines(), ["one", "two"])
        }

        test "subprocess_reads_complete_stdout_as_text" {
            assert.equal(proc_subprocess_stdout_text(), "hello")
        }

        test "subprocess_supports_incremental_stdin" {
            assert.equal(proc_subprocess_incremental_stdin(), ["one", "two"])
        }

        test "subprocess_stdout_read_is_cancellable" {
            assert.equal(proc_subprocess_read_cancelled(), "cancelled")
        }

        test "subprocess_stdout_close_fails_pending_read" {
            assert.equal(proc_subprocess_close_fails_pending_read(), "closed")
        }

        test "subprocess_stderr_pipe_is_readable" {
            assert.equal(proc_subprocess_stderr_pipe_line(), "boom")
        }

        test "subprocess_inherited_stderr_has_no_pipe" {
            assert.is_true(proc_subprocess_inherited_stderr_has_no_pipe())
        }

        test "subprocess_inherited_stderr_exits_ok" {
            assert.is_true(proc_subprocess_inherited_stderr_exit_ok())
        }

        test "subprocess_ignored_stderr_has_no_pipe" {
            assert.is_true(proc_subprocess_ignored_stderr_has_no_pipe())
        }

        test "subprocess_ignored_stderr_exits_ok" {
            assert.is_true(proc_subprocess_ignored_stderr_exit_ok())
        }

        test "run_binary_input_round_trips" {
            assert.is_true(proc_run_binary_input_round_trips())
        }

        test "subprocess_input_and_output_progress_together" {
            assert.equal(proc_subprocess_backpressure_outcome(), "200000")
        }

        test "subprocess_explicit_close_keeps_child_running" {
            assert.equal(proc_released_child_outcome(true), "ok")
        }

        test "subprocess_gc_keeps_child_running" {
            assert.equal(proc_released_child_outcome(false), "ok")
        }

        test "subprocess_scoped_kill_and_repeated_kill" {
            assert.equal(proc_scoped_kill_outcome(), "ok")
        }

        test "subprocess_close_keeps_owned_pipe" {
            assert.equal(proc_close_keeps_owned_pipe(), "completed")
        }

        test "subprocess_gc_keeps_owned_pipe" {
            assert.equal(proc_gc_keeps_owned_pipe(), "completed")
        }

        test "subprocess_kill_with_pending_input_reports_signal" {
            assert.equal(proc_kill_with_pending_input_signal(), 9)
        }

        test "subprocess_wait_ignores_grandchild_holding_stdin" {
            assert.equal(proc_wait_before_inherited_stdin_closes_outcome(), "ok")
        }
    }
}

// Forwarding signals needs a host that installed a signal dispatcher; without
// one, `run` rejects the request before spawning anything.
function proc_forward_signals_without_dispatcher() -> string {
    {
        baml.sys.run("must-not-be-spawned", forward_signals = true);
        "spawned"
    } catch (error) {
        baml.errors.InvalidArgument { message } => message,
    }
}

test "run_forward_signals_needs_a_dispatcher" {
    assert.is_true(
        proc_forward_signals_without_dispatcher().includes("signal dispatcher"),
    )
}
