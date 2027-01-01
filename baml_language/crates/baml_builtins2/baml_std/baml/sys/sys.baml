/// Text (UTF-8 encoded) or raw bytes to send to a process.
type ProcessInput = string | uint8array;

/// How a standard stream is connected to its parent.
type Stdio = "inherit" | "pipe" | "ignore";

class _ProcessOptions {
    cwd: string?,
    /// Set environment overrides; null removes a variable.
    env: map<string, string?>?,
    /// Start with the parent environment before applying overrides.
    inherit_env: bool,
    timeout: root.time.Duration?,
    input: ProcessInput?,
    stdin: Stdio,
    stdout: Stdio,
    stderr: Stdio,
    detached: bool,
    forward_signals: bool,
}

/// A completed command. Uncaptured output streams contain empty bytes.
class ProcessOutput {
    stdout: uint8array,
    stderr: uint8array,
    exit_code: int,
    /// Unix signal number, when terminated by a signal.
    signal: int?,

    function ok(self) -> bool throws never {
        self.exit_code == 0 && self.signal == null
    }
}

/// The exit status of a subprocess.
class ProcessExit {
    /// Exit code, or 128 + signal number on Unix when terminated by a signal.
    exit_code: int,
    signal: int?,

    function ok(self) -> bool throws never {
        self.exit_code == 0 && self.signal == null
    }
}

/// A line-oriented view over a `ReadPipe`.
///
/// It reads through to the pipe on demand and holds only bytes past the last
/// newline. The final unterminated line is yielded at EOF. Invalid UTF-8 is
/// replaced with U+FFFD.
class ReadPipeLines {
    pipe: ReadPipe,
    _pending: uint8array,

    implements root.iter.Iterable {
        type Item = string;
        type Error = root.errors.Io;

        function iter(self) -> root.iter.Iterator<Item = string, Error = root.errors.Io>
            throws never
        {
            self
        }
    }

    implements root.iter.Iterator {
        type Item = string;
        type Error = root.errors.Io;

        /// Wait for and return the next line, or `Done` at EOF.
        function next(self) -> string | root.iter.Done throws root.errors.Io {
            own line: string | root.iter.Done = root.iter.Done {};
            own framing = true;
            while (framing) {
                match (self._pending.index_of(10)) {
                    own index: int => {
                        own bytes = self._pending.slice(0, index);
                        self._pending = self._pending.slice(index + 1, self._pending.length());
                        line = _strip_carriage_return(bytes).to_string();
                        framing = false;
                    },
                    null => {
                        match (self.pipe.read(65536)) {
                            own chunk: uint8array => {
                                self._pending = self._pending.concat(chunk);
                            },
                            null => {
                                if (self._pending.length() > 0) {
                                    line = _strip_carriage_return(self._pending).to_string();
                                    self._pending = b"";
                                }
                                framing = false;
                            },
                        }
                    },
                }
            }
            line
        }
    }
}

function _strip_carriage_return(line: uint8array) -> uint8array throws never {
    match (line.at(line.length() - 1)) {
        13 => line.slice(0, line.length() - 1),
        _ => line,
    }
}

/// A handle to an OS process. Releasing or collecting this handle does not
/// terminate the process and does not wait for it. Use `defer { child.kill() }`
/// when termination should follow a BAML scope's lifetime.
class Subprocess {
    _state: _SubprocessState,
    _pid: int,
    /// A stream is present only when its configuration is "pipe".
    stdin: WritePipe?,
    stdout: ReadPipe?,
    stderr: ReadPipe?,

    /// The child's OS process ID.
    function pid(self) -> int throws never {
        self._pid
    }

    /// Wait for the child's exit status. The timeout applies to this call,
    /// without killing the child. A later call can wait again; completed
    /// processes return their status immediately, including repeated waits.
    function wait(self, timeout: root.time.Duration? = null) -> ProcessExit
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
    {
        self._state.wait(timeout?.to_nanoseconds())
    }

    /// Request termination. Safe to call repeatedly or after the child exits.
    function kill(self) -> void throws root.errors.Io {
        self._state.kill()
    }

    /// Release the process handle without terminating or waiting for the child.
    /// Stream handles have independent lifetimes; close those explicitly if needed.
    function close(self) -> null throws never {
        self._state.close()
    }

    implements root.Drop {
        /// Release the process handle; also invoked by GC. Termination stays explicit.
        function drop(last self) -> void throws never {
            self.close();
        }
    }
}

rust "std_process" class _SubprocessState {
    /// `timeout_nanos` is `null` to wait without a limit.
    //rust:async
    rust function wait(self, timeout_nanos: bigint?) -> ProcessExit
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

    //rust:async
    rust function kill(self) -> void throws root.errors.Io

    //rust:async
    rust function close(self) -> null throws never
}

/// A system pipe for reading data, typically from another process.
rust "std_process" class ReadPipe {
    /// Close the read pipe, releasing any resources.
    //rust:async
    rust function close(self) -> void throws root.errors.Io

    /// Return a line-oriented view over this pipe.
    function lines(self) -> ReadPipeLines throws never {
        ReadPipeLines {
            pipe: self,
            _pending: b"",
        }
    }

    //rust:async
    rust function _read(self, limit: int) -> uint8array? throws root.errors.Io

    implements root.io.Read {
        function read(self, limit: int) -> uint8array? throws root.errors.Io {
            self._read(limit)
        }
    }
}

/// A system pipe for writing data, typically to another process.
rust "std_process" class WritePipe {
    /// Close the write pipe, delivering EOF. Call flush() first if needed.
    //rust:async
    rust function close(self) -> void throws root.errors.Io

    //rust:async
    rust function _write_some(self, data: uint8array) -> int throws root.errors.Io

    //rust:async
    rust function _flush(self) -> void throws root.errors.Io

    implements root.io.Write {
        function write_some(self, data: uint8array) -> int throws root.errors.Io {
            self._write_some(data)
        }

        function flush(self) -> void throws root.errors.Io {
            self._flush()
        }
    }
}

/// Execute a program directly and wait for its result. Arguments are passed
/// literally. Standard streams inherit by default; `capture_output = true`
/// collects both stdout and stderr. Nonzero exit codes are returned normally.
/// A timeout terminates this command; cancelling the call releases the child
/// handle without killing the process. Explicit `input` is written to a pipe.
/// The parent environment is inherited by default. `env` overrides variables;
/// null values remove them. `inherit_env = false` starts with an empty environment.
/// With `forward_signals = true`, Unix SIGINT, SIGTERM and SIGHUP are forwarded
/// to this direct child until it exits. The CLI/pack host keeps waiting instead
/// of cancelling the root call. Terminal SIGINT already reaches children in
/// the same foreground process group and is not duplicated. A SIGINT sent
/// directly to the host is forwarded even when stdin is a terminal.
/// On Windows, console Ctrl-C/Break handling is left to the attached child.
/// Signal handling is process-wide: multiple opted-in children all receive it.
/// SIGKILL, abrupt host death and descendant termination are not covered.
/// Requires the `baml run`/pack host or an embedder with a signal dispatcher;
/// otherwise an `InvalidArgument` error is raised before spawning the child.
function run(
    program: string,
    args: string[] = [],
    cwd: string? = null,
    env: map<string, string?>? = null,
    inherit_env: bool = true,
    timeout: root.time.Duration? = null,
    input: ProcessInput? = null,
    stdin: Stdio = "inherit",
    stdout: Stdio = "inherit",
    stderr: Stdio = "inherit",
    capture_output: bool = false,
    forward_signals: bool = false,
) -> ProcessOutput throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument {
    own options = _ProcessOptions {
        cwd: cwd,
        env: env,
        inherit_env: inherit_env,
        timeout: timeout,
        input: input,
        stdin: stdin,
        stdout: stdout,
        stderr: stderr,
        detached: false,
        forward_signals: forward_signals,
    };
    if (capture_output) {
        options.stdout = "pipe";
        options.stderr = "pipe";
    }
    _run(program, args, options)
}

//rust:async
rust "std_process" function _run(
    program: string,
    args: string[],
    options: _ProcessOptions,
) -> ProcessOutput throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

/// Interpret a command string in the host's shell and wait for its result.
/// Supports pipes, redirection and other shell syntax. Output and timeout
/// behavior and environment options are the same as `run`; this function
/// always uses a shell. `forward_signals` has the same behavior as `run`;
/// signals target the shell, which is responsible for handling its children.
function shell(
    command: string,
    cwd: string? = null,
    env: map<string, string?>? = null,
    inherit_env: bool = true,
    timeout: root.time.Duration? = null,
    input: ProcessInput? = null,
    stdin: Stdio = "inherit",
    stdout: Stdio = "inherit",
    stderr: Stdio = "inherit",
    capture_output: bool = false,
    forward_signals: bool = false,
) -> ProcessOutput throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument {
    own options = _ProcessOptions {
        cwd: cwd,
        env: env,
        inherit_env: inherit_env,
        timeout: timeout,
        input: input,
        stdin: stdin,
        stdout: stdout,
        stderr: stderr,
        detached: false,
        forward_signals: forward_signals,
    };
    if (capture_output) {
        options.stdout = "pipe";
        options.stderr = "pipe";
    }
    _shell(command, options)
}

//rust:async
rust "std_process" function _shell(command: string, options: _ProcessOptions) -> ProcessOutput
    throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

/// Start a process and return its handle immediately. Only "pipe" streams
/// are exposed on the handle; callers must drain piped outputs concurrently.
/// Dropping, closing or collecting the handle never kills or waits for the
/// process. Use `child.wait(timeout = ...)` to limit a wait without terminating it.
/// `detached = true` creates a new session on Unix or detaches from the
/// Windows console. It does not change GC behavior or stream configuration.
/// Environment options are the same as `run`: inheritance is enabled by
/// default, then `env` overrides are applied.
/// `forward_signals` has the same behavior as `run` and remains active until
/// the child exits, including after closing or collecting its BAML handle.
/// On Windows it cannot be combined with `detached = true`.
function subprocess(
    program: string,
    args: string[] = [],
    cwd: string? = null,
    env: map<string, string?>? = null,
    inherit_env: bool = true,
    input: ProcessInput? = null,
    stdin: Stdio = "inherit",
    stdout: Stdio = "inherit",
    stderr: Stdio = "inherit",
    detached: bool = false,
    forward_signals: bool = false,
) -> Subprocess throws root.errors.Io | root.errors.InvalidArgument {
    _subprocess(program, args, _ProcessOptions {
        cwd: cwd,
        env: env,
        inherit_env: inherit_env,
        timeout: null,
        input: input,
        stdin: stdin,
        stdout: stdout,
        stderr: stderr,
        detached: detached,
        forward_signals: forward_signals,
    })
}

//rust:async
rust "std_process" function _subprocess(
    program: string,
    args: string[],
    options: _ProcessOptions,
) -> Subprocess throws root.errors.Io | root.errors.InvalidArgument

/// (internal) What a `mut` parameter is handed: the caller reads `value` back
/// when the call ends.
class _Place<T> {
    mut value: T,
}

/// (internal) Where a closure or a task keeps a value it owns.
class _Owned<T> {
    value: T,
    /// Whether the only call it gets has started, which then has the value.
    mut taken: bool,
}

/// (internal) `value` is at its end: runs the `drop` of every object in it.
function _end(value: unknown) -> void throws never {
    _drop_from(_drops_in(value, -1, null), 0);
}

/// (internal) A second owner for `value`, which both share. Only for what has
/// no `drop` in it and is safe to change from several tasks.
//baml:trust_me_bro
function _share<T>(value: T) -> T throws never {
    `
        bb0: {
            _0 = copy _1;
            return;
        }
    `
}

/// (internal) The `drop` of `object` has run: now what is inside it ends.
function _end_inside(object: unknown) -> void throws never {
    _drop_from(_drops_in(object, -2, null), 0);
}

/// (internal) A loop that took `passes` elements of `collection` is left.
function _end_rest(collection: unknown, passes: int) -> void throws never {
    _drop_from(_drops_in(collection, passes, null), 0);
}

/// (internal) `value` was taken apart: what isn't in `taken` ends.
function _end_left(value: unknown, taken: unknown) -> void throws never {
    _drop_from(_drops_in(value, -1, taken), 0);
}

/// (internal) An error is at its end: so are those whose cleanup failed with
/// it, the oldest first.
function _end_lost(context: root.errors.Context) -> void throws never {
    _drop_from(_drops_in(context, -4, null), 0);
}

/// (internal) The cleanup for the error of `lost` failed with the error of
/// `context`, which took its place.
function _lose(context: root.errors.Context, lost: root.errors.Context) -> void throws never {
    own _ = _drops_in(context, -5, lost);
}

/// (internal) The loan that `end` waits for is over. The borrowed place has
/// `value` by now.
function _end_loan(end: (unknown) -> void throws unknown, value: unknown) -> void throws unknown {
    end(value);
}

/// (internal) A function that lends leaves what still has to run when the loan
/// ends here, in its task, and its caller takes it. Gives what was there.
//baml:trust_me_bro
function _swap_loan_end(
    end: ((unknown) -> void throws unknown) | null,
) -> ((unknown) -> void throws unknown) | null throws never {
    `
        bb0: {
            _0 = heap.swap_loan_end(copy _1);
            return;
        }
    `
}

function _drop_from(found: root.Drop[], index: int) -> void throws never {
    if (index < found.length()) {
        // The others end too when this one panics.
        defer {
            _drop_from(found, index + 1);
        }
        found[index].drop();
    }
}

/// (internal) All `tasks` are done: ends the results and the errors that nobody
/// can await any more.
function _end_abandoned(tasks: unknown) -> void throws never {
    _drop_from(_drops_in(tasks, -3, null), 0);
}

/// (internal) The objects in `value` whose class has a `drop`, in the order
/// they end. What is inside one of them isn't listed: it ends with that object.
/// Neither is what is in `taken`, which has another owner.
///
/// `from` is -1 for all of `value`, and -2 for what is inside the object
/// `value`. -3 is for a list of futures whose tasks are done: the results and
/// the errors that nobody can await any more. -4 is for the context of an error:
/// the errors whose cleanup failed with it. -5 finds nothing, and notes that the
/// error of the context `value` took the place of the one of `taken`. Otherwise
/// it is how many items at the start of the list or the map `value` are left
/// out; anything else counts as a whole.
//baml:trust_me_bro
function _drops_in(value: unknown, from: int, taken: unknown) -> root.Drop[] throws never {
    `
        bb0: {
            _0 = heap.drops_in(copy _1, copy _2, copy _3);
            return;
        }
    `
}

/// Suspends the current thread for `delay`. A zero or negative `delay` does
/// not wait.
function sleep(delay: root.time.Duration) -> null throws never {
    _sleep(delay.to_nanoseconds())
}

//baml:trust_me_bro(suspend)
function _sleep(delay_nanos: bigint) -> null throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call sys_sleep(copy _1) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// Forces a full garbage collection and runs queued `drop()` finalizers before returning.
/// Intended for deterministic tests and runtime diagnostics; production code should normally
/// let the runtime schedule collections automatically.
//baml:trust_me_bro(suspend)
function collect_garbage() -> null throws never {
    `
        bb0: {
            _0 = do_not_use_heap_call sys_collect_garbage() -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

/// Panics with `message`.
///
/// # Panics
///
/// - Always panics with `baml.panics.UserPanic`.
function panic(message: string) -> never throws never {
    throw root.panics.UserPanic { message };
}

/// Terminates the process with the given exit `code`.
///
/// # Panics
///
/// - Always panics with `baml.panics.Exit` which, if unhandled, exits the process.
function exit(code: int) -> never throws never {
    throw root.panics.Exit { code };
}

/// Returns the command-line arguments passed to the BAML program, as an array of strings.
//rust:allow_object_writes
rust "std_sys" function argv() -> string[] throws never

/// Returns the process ID of the current process.
///
/// # Panics
///
/// - `baml.panics.HostUnavailable` if the environment does not support process IDs (e.g. in a browser).
//rust:async
rust "std_sys" function pid() -> int throws never

/// The program's working directory (the project directory for an embedded host).
//rust:async
rust "std_sys" function current_dir() -> string throws root.errors.Io

/// The running host executable's absolute path.
//rust:async
rust "std_sys" function current_exe() -> string throws root.errors.Io

/// The current user's home directory, when available.
//rust:async
rust "std_sys" function home_dir() -> string? throws root.errors.Io

/// Host operating system: linux, macos, windows, or the platform's Rust OS name.
//rust:async
rust "std_sys" function platform() -> string throws never

/// Target triple for this native host, including its libc.
//rust:async
rust "std_sys" function host_target() -> string throws root.errors.Io

/// Coarse host information for telemetry without spawning a program.
class HostInfo {
    platform: string,
    architecture: string,
    cpu_count: int,
    stderr_is_terminal: bool,
}

//rust:async
rust "std_sys" function host_info() -> HostInfo throws root.errors.Io

/// A dedicated OS thread with a cooperative FIFO mailbox.
///
/// Use with `spawn with thread { ... }` to schedule BAML tasks cooperatively onto
/// this real OS thread. Suspending at `await`, `sleep`, or I/O parks the task
/// without blocking the OS thread and resumes it back on the exact same OS thread.
/// Child `spawn { ... }` calls do not inherit `os_thread`.
rust "baml_runtime" class OsThread {
    /// Spawns a dedicated OS thread with an optional name and stack size (bytes).
    /// On `wasm32`, returns a handle backed by the single browser main thread.
    function new(name: string? = null, stack_size: int? = null) -> OsThread
        throws root.errors.InvalidArgument
    {
        _os_thread_spawn(name, stack_size)
    }

    /// Returns the built-in handle for OS Thread 0 (`main`).
    /// Throws `InvalidArgument` on embedded hosts where BAML does not own `main()`.
    /// Always succeeds on standalone binaries and `wasm32`.
    //baml:trust_me_bro
    function main() -> OsThread throws root.errors.InvalidArgument {
        `
            bb0: {
                _0 = do_not_use_heap_call os_thread_main() -> [bb1];
            }
            bb1: {
                return;
            }
        `
    }

    /// Returns `true` if the currently executing OS thread IS this `OsThread`.
    //baml:trust_me_bro
    function is_current(self) -> bool throws never {
        `
            bb0: {
                _0 = heap.os_thread_is_current(copy _1);
                return;
            }
        `
    }

    /// Runs `body` on this `OsThread` and awaits its result.
    ///
    /// Fast path: if already executing on this `OsThread` (`self.is_current()`),
    /// executes `body()` inline with zero thread hop.
    function run<R, E>(self, body: () -> R throws E) -> R throws E {
        if (self.is_current()) {
            return body();
        }
        await (spawn with self { body() })
    }

    implements root.ops.Equals {
        function eq(self, other: Self) -> bool throws never {
            _os_thread_eq(self, other)
        }

        function hash(self, state: root.hash.Hasher) -> void throws never {
            state.write(_os_thread_hash(self))
        }
    }
}

//baml:trust_me_bro
function _os_thread_eq(lhs: OsThread, rhs: OsThread) -> bool throws never {
    `
        bb0: {
            _0 = heap.os_thread_eq(copy _1, copy _2);
            return;
        }
    `
}

//baml:trust_me_bro
function _os_thread_hash(thread: OsThread) -> uint8array throws never {
    `
        bb0: {
            _0 = heap.os_thread_hash(copy _1);
            return;
        }
    `
}

//baml:trust_me_bro
function _os_thread_spawn(name: string?, stack_size: int?) -> OsThread
    throws root.errors.InvalidArgument
{
    `
        bb0: {
            _0 = do_not_use_heap_call os_thread_spawn(copy _1, copy _2) -> [bb1];
        }
        bb1: {
            return;
        }
    `
}

implement<T, E> root.spawn.Modifier<T, E> for OsThread {
    function apply(self, plan: root.spawn.Plan<T, E>) -> root.spawn.Plan<T, E> throws never {
        root.spawn.Plan {
            ...plan,
            os_thread: self,
        }
    }
}
