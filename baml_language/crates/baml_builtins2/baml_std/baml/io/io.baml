/// Reads a line of text from stdin. If `prompt` is provided, it is printed first (without a newline).
///
/// The trailing newline is stripped; end-of-input reads as `""`.
///
/// Unlike the `print` family — which panics with `baml.panics.HostUnavailable`
/// on a dead output stream, as Rust's `println!` does — reading input is an
/// operation callers routinely want to handle, so a failed read is an error
/// value.
///
/// # Throws
///
/// - `Io` if the prompt cannot be written or stdin cannot be read.
//rust:async
rust "std_io" function input(prompt: string?) -> string throws root.errors.Io

/// (internal) Reads the input ahead of `input` from here on, and ends this process,
/// whatever it does, when the input ends.
//rust:async
rust "std_io" function _end_with_input() -> null throws never

/// Write `s` to stdout with no trailing newline. Flushes immediately so the
/// bytes are visible before the next sysop or await suspends the thread.
///
/// # Panics
///
/// - `baml.panics.HostUnavailable` if stdout cannot be written
//rust:async
rust "std_io" function print(s: string) -> null throws never

/// Write `s` to stdout followed by a newline.
///
/// # Panics
///
/// - `baml.panics.HostUnavailable` if stdout cannot be written
function println(s: string) -> null throws never {
    print(s + "\n")
}

/// Like `print` but writes to stderr.
///
/// # Panics
///
/// - `baml.panics.HostUnavailable` if stderr cannot be written
//rust:async
rust "std_io" function eprint(s: string) -> null throws never

/// Like `println` but writes to stderr.
///
/// # Panics
///
/// - `baml.panics.HostUnavailable` if stderr cannot be written
function eprintln(s: string) -> null throws never {
    eprint(s + "\n")
}
