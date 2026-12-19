type ProcessInput = string | uint8array;

type Stdio = "inherit" | "pipe" | "ignore";

class _ProcessOptions {
    cwd: string?,
    env: map<string, string?>?,
    inherit_env: bool,
    timeout: root.time.Duration?,
    input: ProcessInput?,
    stdin: Stdio,
    stdout: Stdio,
    stderr: Stdio,
    detached: bool,
    forward_signals: bool,
}

class ProcessOutput {
    stdout: uint8array,
    stderr: uint8array,
    exit_code: int,
    signal: int?,

    function ok(self) -> bool throws never {
        self.exit_code == 0 && self.signal == null
    }
}

class ProcessExit {
    exit_code: int,
    signal: int?,

    function ok(self) -> bool throws never {
        self.exit_code == 0 && self.signal == null
    }
}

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

        function next(self) -> string | root.iter.Done throws root.errors.Io {
            let line: string | root.iter.Done = root.iter.Done {};
            let framing = true;
            while (framing) {
                match (self._pending.index_of(10)) {
                    let index: int => {
                        let bytes = self._pending.slice(0, index);
                        self._pending = self._pending.slice(index + 1, self._pending.length());
                        line = _strip_carriage_return(bytes).to_string();
                        framing = false;
                    },
                    null => {
                        match (self.pipe.read(65536)) {
                            let chunk: uint8array => {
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

class Subprocess {
    _state: _SubprocessState,
    _pid: int,
    stdin: WritePipe?,
    stdout: ReadPipe?,
    stderr: ReadPipe?,

    function pid(self) -> int throws never {
        self._pid
    }

    function wait(self, timeout: root.time.Duration? = null) -> ProcessExit
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument
    {
        self._state.wait(timeout?.to_nanoseconds())
    }

    function kill(self) -> void throws root.errors.Io {
        self._state.kill()
    }

    function close(self) -> null throws never {
        self._state.close()
    }

    implements root.Cleanup {
        function cleanup(self) -> void throws never {
            self.close();
        }
    }
}

rust "std_process" class _SubprocessState {
    //baml:effects Process
    //rust:async
    rust function wait(self, timeout_nanos: bigint?) -> ProcessExit
        throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

    //baml:effects Process
    //rust:async
    rust function kill(self) -> void throws root.errors.Io

    //baml:effects Process
    //rust:async
    rust function close(self) -> null throws never
}

rust "std_process" class ReadPipe {
    //baml:effects Process
    //rust:async
    rust function close(self) -> void throws root.errors.Io

    function lines(self) -> ReadPipeLines throws never {
        ReadPipeLines {
            pipe: self,
            _pending: b"",
        }
    }

    //baml:effects Process
    //rust:async
    rust function _read(self, limit: int) -> uint8array? throws root.errors.Io

    implements root.io.Read {
        function read(self, limit: int) -> uint8array? throws root.errors.Io {
            self._read(limit)
        }
    }
}

rust "std_process" class WritePipe {
    //baml:effects Process
    //rust:async
    rust function close(self) -> void throws root.errors.Io

    //baml:effects Process
    //rust:async
    rust function _write_some(self, data: uint8array) -> int throws root.errors.Io

    //baml:effects Process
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
    let options = _ProcessOptions {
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

//baml:effects Process
//rust:async
rust "std_process" function _run(
    program: string,
    args: string[],
    options: _ProcessOptions,
) -> ProcessOutput throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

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
    let options = _ProcessOptions {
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

//baml:effects Process
//rust:async
rust "std_process" function _shell(command: string, options: _ProcessOptions) -> ProcessOutput
    throws root.errors.Io | root.errors.Timeout | root.errors.InvalidArgument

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

//baml:effects Process
//rust:async
rust "std_process" function _subprocess(
    program: string,
    args: string[],
    options: _ProcessOptions,
) -> Subprocess throws root.errors.Io | root.errors.InvalidArgument

function sleep(delay: root.time.Duration) -> null throws never {
    _sleep(delay.to_nanoseconds())
}

//baml:effects Suspend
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

//baml:effects none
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

function panic(message: string) -> never throws never {
    throw root.panics.UserPanic { message };
}

function exit(code: int) -> never throws never {
    throw root.panics.Exit { code };
}

//rust:allow_object_writes
rust "std_sys" function argv() -> string[] throws never

//baml:effects Env
//rust:async
rust "std_sys" function pid() -> int throws never

//baml:effects Env
//rust:async
rust "std_sys" function current_dir() -> string throws root.errors.Io

//baml:effects Env
//rust:async
rust "std_sys" function current_exe() -> string throws root.errors.Io

//baml:effects Env
//rust:async
rust "std_sys" function home_dir() -> string? throws root.errors.Io

//baml:effects Env
//rust:async
rust "std_sys" function platform() -> string throws never

//baml:effects Env
//rust:async
rust "std_sys" function host_target() -> string throws root.errors.Io

class HostInfo {
    platform: string,
    architecture: string,
    cpu_count: int,
    stderr_is_terminal: bool,
}

//baml:effects Env
//rust:async
rust "std_sys" function host_info() -> HostInfo throws root.errors.Io
