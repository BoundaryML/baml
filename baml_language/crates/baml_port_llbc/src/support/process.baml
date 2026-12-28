/// The process of a `process::Child`.
rust class Process {}

/// `process::ChildStdout` and `process::ChildStderr`.
rust class ReadPipe {
  function close(self) -> void {
    os_close_read(self);
  }
}

/// `process::ChildStdin`.
rust class WritePipe {
  function close(self) -> void {
    os_close_write(self);
  }
}

/// `process::Stdio`.
class Stdio {
  kind: "inherit" | "null" | "piped" | "file",
  /// What a "file" is.
  file: File?,

  function close(self) -> void {
    self.file?.close();
  }
}

function stdio(kind: "inherit" | "null" | "piped") -> Stdio {
  Stdio { kind: kind, file: null }
}

function stdio_file(file: File) -> Stdio {
  Stdio { kind: "file", file: file }
}

/// `process::ExitStatus`.
class ExitStatus {
  code: int?,
  signal: int?,
  text: string,
  debug: string,

  function success(self) -> bool {
    self.code == 0
  }

  implements baml.ToString {
    function to_string(self) -> string {
      self.text
    }
  }
}

/// `process::Output`.
class Output {
  status: ExitStatus,
  stdout: int[],
  stderr: int[],
}

/// `process::Command`.
class Command {
  program: string,
  args: string[],
  dir: string?,
  /// The variables set, and those removed, as `null`.
  env: map<string, string?>,
  /// Whether it starts without the variables of this process.
  clear: bool,
  stdin_to: Stdio?,
  stdout_to: Stdio?,
  stderr_to: Stdio?,

  function arg(self, arg: string) -> Command {
    self.args.push(arg);
    self
  }

  function add_args(self, args: string[]) -> Command {
    list_append(self.args, args);
    self
  }

  function current_dir(self, dir: string) -> Command {
    self.dir = dir;
    self
  }

  function set_env(self, name: string, value: string?) -> Command {
    self.env.set(name, value);
    self
  }

  function clear_env(self) -> Command {
    self.env = {};
    self.clear = true;
    self
  }

  function stdin(self, to: Stdio) -> Command {
    self.stdin_to?.close();
    self.stdin_to = to;
    self
  }

  function stdout(self, to: Stdio) -> Command {
    self.stdout_to?.close();
    self.stdout_to = to;
    self
  }

  function stderr(self, to: Stdio) -> Command {
    self.stderr_to?.close();
    self.stderr_to = to;
    self
  }

  /// Dropping a command closes the files it would give to a child.
  function close(self) -> void {
    self.stdin_to?.close();
    self.stdout_to?.close();
    self.stderr_to?.close();
  }

  /// Starts it, with the streams given for those not set.
  function start(self, stdin: Stdio, stdout: Stdio, stderr: Stdio) -> root.Ok<Child> | root.Err<IoError> {
    let stdin = self.stdin_to ?? stdin;
    let stdout = self.stdout_to ?? stdout;
    let stderr = self.stderr_to ?? stderr;
    os_result<Child>(() -> {
      let process = os_spawn(
        self.program, self.args, self.dir, self.env, self.clear,
        stdin.kind, stdin.file, stdout.kind, stdout.file, stderr.kind, stderr.file,
      );
      Child {
        process: process,
        stdin: os_child_stdin(process),
        stdout: os_child_stdout(process),
        stderr: os_child_stderr(process),
      }
    })
  }

  function launch(self) -> root.Ok<Child> | root.Err<IoError> {
    let inherit = stdio("inherit");
    self.start(inherit, inherit, inherit)
  }

  function status(self) -> root.Ok<ExitStatus> | root.Err<IoError> {
    match (self.launch()) {
      let e: root.Err<IoError> => e,
      let child: root.Ok<Child> => child.value.wait(),
    }
  }

  function output(self) -> root.Ok<Output> | root.Err<IoError> {
    match (self.start(stdio("null"), stdio("piped"), stdio("piped"))) {
      let e: root.Err<IoError> => e,
      let child: root.Ok<Child> => child.value.wait_with_output(),
    }
  }
}

function command(program: string) -> Command {
  Command {
    program: program,
    args: [],
    env: {},
    clear: false,
  }
}

/// What `{:?}` prints for a command.
function debug_command(c: Command) -> string {
  let dir = c.dir;
  let parts: string[] = if (dir == null) { [] } else { [`cd ${debug_str(dir)} &&`] };
  let names = c.env.keys().collect().sort_by_key((name) -> { name });
  if (c.clear) {
    parts.push("env -i");
  } else {
    let removed = names.filter((name) -> { c.env[name] == null });
    if (removed.length() > 0) {
      parts.push(`env ${removed.map((name) -> { `-u ${name}` }).join(" ")}`);
    }
  }
  for (let name in names) {
    let value = c.env[name];
    if (value != null) {
      parts.push(`${name}=${debug_str(value)}`);
    }
  }
  [...parts, debug_str(c.program), ...c.args.map(debug_str)].join(" ")
}

/// `process::Child`.
class Child {
  process: Process,
  stdin: WritePipe?,
  stdout: ReadPipe?,
  stderr: ReadPipe?,

  function wait(self) -> root.Ok<ExitStatus> | root.Err<IoError> {
    self.stdin?.close();
    self.stdin = null;
    os_result<ExitStatus>(() -> { os_wait(self.process) })
  }

  function kill(self) -> root.Ok<null> | root.Err<IoError> {
    os_result<null>(() -> { os_kill(self.process) })
  }

  function wait_with_output(self) -> root.Ok<Output> | root.Err<IoError> {
    self.stdin?.close();
    self.stdin = null;
    let stdout = spawn { read_pipe(self.stdout) };
    let stderr = read_pipe(self.stderr);
    let stdout = await stdout;
    match (stdout) {
      let e: root.Err<IoError> => return e,
      let stdout: root.Ok<int[]> => match (stderr) {
        let e: root.Err<IoError> => return e,
        let stderr: root.Ok<int[]> => match (self.wait()) {
          let e: root.Err<IoError> => return e,
          let status: root.Ok<ExitStatus> => root.Ok {
            value: Output { status: status.value, stdout: stdout.value, stderr: stderr.value },
          },
        },
      },
    }
  }

  /// Dropping a child closes its pipes, and leaves the process running.
  function close(self) -> void {
    self.stdin?.close();
    self.stdout?.close();
    self.stderr?.close();
  }
}

/// All that `pipe` gives, which is then closed.
function read_pipe(pipe: ReadPipe?) -> root.Ok<int[]> | root.Err<IoError> {
  let pipe = pipe ?? return root.Ok { value: [] };
  let bytes: int[] = [];
  let read = pipe.read_to_end(bytes);
  pipe.close();
  match (read) {
    let e: root.Err<IoError> => e,
    root.Ok<bigint> => root.Ok { value: bytes },
  }
}

rust function os_spawn(
  program: string,
  args: string[],
  dir: string?,
  env: map<string, string?>,
  clear: bool,
  stdin: string,
  stdin_file: File?,
  stdout: string,
  stdout_file: File?,
  stderr: string,
  stderr_file: File?,
) -> Process throws IoError
rust function os_child_stdin(child: Process) -> WritePipe?
rust function os_child_stdout(child: Process) -> ReadPipe?
rust function os_child_stderr(child: Process) -> ReadPipe?
rust function os_child_id(child: Process) -> bigint
//rust:async
rust function os_wait(child: Process) -> ExitStatus throws IoError
rust function os_kill(child: Process) -> null throws IoError
//rust:async
rust function os_pipe_read(pipe: ReadPipe, limit: int) -> uint8array throws IoError
//rust:async
rust function os_pipe_write(pipe: WritePipe, bytes: uint8array) -> bigint throws IoError
rust function os_close_read(pipe: ReadPipe) -> null
rust function os_close_write(pipe: WritePipe) -> null

implements Read for ReadPipe {
  function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    os_fill(buf, (limit) -> { os_pipe_read(self, limit) })
  }
}

implements Write for WritePipe {
  function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    let bytes = baml.Uint8Array.from_array(buf) catch (e) {
      baml.errors.InvalidArgument => baml.sys.panic("bytes"),
    };
    os_result<bigint>(() -> { os_pipe_write(self, bytes) })
  }

  function flush(self) -> root.Ok<null> | root.Err<IoError> {
    root.Ok { value: null }
  }
}
