/// Rust `Option` and `Result` combinators over their BAML forms: `T?` and
/// `Ok<T> | Err<E>`.
function option_map<T, U>(x: T?, f: (T) -> U) -> U? {
  match (x) {
    null => null,
    let v: T => f(v),
  }
}

function option_and_then<T, U>(x: T?, f: (T) -> U?) -> U? {
  match (x) {
    null => null,
    let v: T => f(v),
  }
}

// `&` and `|` of `bool`s, which evaluate both.

function bool_and(a: bool, b: bool) -> bool {
  a && b
}

function bool_or(a: bool, b: bool) -> bool {
  a || b
}

function bool_then<T>(b: bool, f: () -> T) -> T? {
  if (b) { f() } else { null }
}

function bool_then_some<T>(b: bool, x: T) -> T? {
  if (b) { x } else { null }
}

function option_map_or<T, U>(x: T?, d: U, f: (T) -> U) -> U {
  match (x) {
    null => d,
    let v: T => f(v),
  }
}

function option_map_or_else<T, U>(x: T?, d: () -> U, f: (T) -> U) -> U {
  match (x) {
    null => d(),
    let v: T => f(v),
  }
}

function option_unwrap_or_else<T>(x: T?, d: () -> T) -> T {
  match (x) {
    null => d(),
    let v: T => v,
  }
}

function option_or_else<T>(x: T?, d: () -> T?) -> T? {
  match (x) {
    null => d(),
    let v: T => v,
  }
}

/// `Option::unwrap_or` of a value that can be `null`.
function some_or<T>(x: root.Some<T>?, default: T) -> T {
  match (x) {
    null => default,
    let some: root.Some<T> => some.value,
  }
}

/// An `Option` whose value is in a `Some`, as code that knows the value is
/// never `null` holds it.
function some_value<T>(x: root.Some<T>?) -> T? {
  match (x) {
    null => null,
    let some: root.Some<T> => some.value,
  }
}

/// `some_value` of what a `Result` holds.
function ok_some_value<T, E>(r: root.Ok<root.Some<T>?> | root.Err<E>) -> root.Ok<T?> | root.Err<E> {
  match (r) {
    let o: root.Ok<root.Some<T>?> => root.Ok { value: some_value(o.value) },
    let e: root.Err<E> => e,
  }
}

function option_filter<T>(x: T?, p: (T) -> bool) -> T? {
  match (x) {
    null => null,
    let v: T => if (p(v)) { v } else { null },
  }
}

function option_ok_or<T, E>(x: T?, e: E) -> root.Ok<T> | root.Err<E> {
  match (x) {
    null => root.Err { error: e },
    let v: T => root.Ok { value: v },
  }
}

function option_ok_or_else<T, E>(x: T?, e: () -> E) -> root.Ok<T> | root.Err<E> {
  match (x) {
    null => root.Err { error: e() },
    let v: T => root.Ok { value: v },
  }
}

/// What `?` gives of a `Result`.
function result_value<T, E>(r: root.Ok<T> | root.Err<E>) -> T throws E {
  match (r) {
    let ok: root.Ok<T> => ok.value,
    let err: root.Err<E> => throw err.error,
  }
}

function result_map<T, E, U>(r: root.Ok<T> | root.Err<E>, f: (T) -> U) -> root.Ok<U> | root.Err<E> {
  match (r) {
    let o: root.Ok<T> => root.Ok { value: f(o.value) },
    let e: root.Err<E> => e,
  }
}

function result_and<T, E, U>(r: root.Ok<T> | root.Err<E>, other: root.Ok<U> | root.Err<E>) -> root.Ok<U> | root.Err<E> {
  match (r) {
    root.Ok<T> => other,
    let e: root.Err<E> => e,
  }
}

function result_is_ok_and<T, E>(r: root.Ok<T> | root.Err<E>, f: (T) -> bool) -> bool {
  match (r) {
    let v: root.Ok<T> => f(v.value),
    root.Err<E> => false,
  }
}

function result_is_err_and<T, E>(r: root.Ok<T> | root.Err<E>, f: (E) -> bool) -> bool {
  match (r) {
    root.Ok<T> => false,
    let v: root.Err<E> => f(v.error),
  }
}

function result_map_or<T, E, U>(r: root.Ok<T> | root.Err<E>, d: U, f: (T) -> U) -> U {
  match (r) {
    let o: root.Ok<T> => f(o.value),
    root.Err<E> => d,
  }
}

function result_map_err<T, E, F>(r: root.Ok<T> | root.Err<E>, f: (E) -> F) -> root.Ok<T> | root.Err<F> {
  match (r) {
    let o: root.Ok<T> => o,
    let e: root.Err<E> => root.Err { error: f(e.error) },
  }
}

function result_and_then<T, E, U>(r: root.Ok<T> | root.Err<E>, f: (T) -> root.Ok<U> | root.Err<E>) -> root.Ok<U> | root.Err<E> {
  match (r) {
    let o: root.Ok<T> => f(o.value),
    let e: root.Err<E> => e,
  }
}

function result_ok<T, E>(r: root.Ok<T> | root.Err<E>) -> T? {
  match (r) {
    let o: root.Ok<T> => o.value,
    root.Err<E> => null,
  }
}

function result_ok_some<T, E>(r: root.Ok<T> | root.Err<E>) -> root.Some<T>? {
  match (r) {
    let o: root.Ok<T> => root.Some { value: o.value },
    root.Err<E> => null,
  }
}

function result_err_some<T, E>(r: root.Ok<T> | root.Err<E>) -> root.Some<E>? {
  match (r) {
    root.Ok<T> => null,
    let e: root.Err<E> => root.Some { value: e.error },
  }
}

function result_err<T, E>(r: root.Ok<T> | root.Err<E>) -> E? {
  match (r) {
    root.Ok<T> => null,
    let e: root.Err<E> => e.error,
  }
}

function result_unwrap_or<T, E>(r: root.Ok<T> | root.Err<E>, d: T) -> T {
  match (r) {
    let o: root.Ok<T> => o.value,
    root.Err<E> => d,
  }
}

function result_unwrap_or_else<T, E>(r: root.Ok<T> | root.Err<E>, f: (E) -> T) -> T {
  match (r) {
    let o: root.Ok<T> => o.value,
    let e: root.Err<E> => f(e.error),
  }
}

/// `TryFrom` between integer types failed: the value is out of range. Its text
/// is that of Rust 1.100.
class TryFromIntError {
  too_small: bool,

  implements baml.ToString {
    function to_string(self) -> string {
      `number too ${if (self.too_small) { "small" } else { "large" }} to fit in target type`
    }
  }
}

/// `TryFrom` of a slice failed: the array has another length.
class TryFromSliceError {
  implements baml.ToString {
    function to_string(self) -> string {
      "could not convert slice to array"
    }
  }
}

/// `TryFrom<char>` failed: the character is above U+00FF.
class TryFromCharError {
  implements baml.ToString {
    function to_string(self) -> string {
      "unicode code point out of range"
    }
  }
}

class ParseIntError {
  message: string,

  implements baml.ToString {
    function to_string(self) -> string {
      self.message
    }
  }
}

function char_to_byte(c: string) -> root.Ok<int> | root.Err<TryFromCharError> {
  let code = c.to_code_points()[0];
  if (code < 256) { root.Ok { value: code } } else { root.Err { error: TryFromCharError {} } }
}

/// `char::to_digit`.
function char_to_digit(c: string, radix: int) -> int? {
  let value = digit_value(c) ?? return null;
  if (value < radix) { value } else { null }
}

/// `char::from_digit`.
function char_from_digit(digit: int, radix: int) -> string? {
  if (digit >= radix) {
    null
  } else if (digit < 10) {
    char_from(48 + digit)
  } else {
    char_from(87 + digit)
  }
}

/// The character of a code point, unless it is a surrogate or past the last.
function char_from_u32(n: int) -> string? {
  if (n > 1114111 || (n >= 55296 && n <= 57343)) { null } else { char_from(n) }
}

function char_is_control(c: string) -> bool {
  let code = c.to_code_points()[0];
  code < 32 || (code >= 127 && code < 160)
}

/// `u8::escape_ascii`.
function byte_escape_ascii(b: int) -> string {
  match (b) {
    9 => "\\t",
    10 => "\\n",
    13 => "\\r",
    34 => "\\\"",
    39 => "\\'",
    92 => "\\\\",
    let b if b >= 32 && b < 127 => char_from(b),
    let b => {
      let hex = int_hex(b, false, false);
      if (hex.length() == 1) { `\\x0${hex}` } else { `\\x${hex}` }
    },
  }
}

/// The digits `0` to `9`, then letters of either case; null for anything else.
function digit_value(c: string) -> int? {
  let code = c.to_code_points()[0];
  if (code >= 48 && code <= 57) {
    code - 48
  } else if (code >= 65 && code <= 90) {
    code - 55
  } else if (code >= 97 && code <= 122) {
    code - 87
  } else {
    null
  }
}

/// `from_str_radix`, which reports the first thing wrong from the left.
function big_parse(text: string, radix: int, bits: int, signed: bool) -> root.Ok<bigint> | root.Err<ParseIntError> {
  let fail = (message: string) -> root.Err<ParseIntError> {
    root.Err { error: ParseIntError { message: message } }
  };
  if (text == "") {
    return fail("cannot parse integer from empty string");
  }
  let negative = signed && text.starts_with("-");
  let digits = if (negative || text.starts_with("+")) { text.slice(1, text.length()) } else { text };
  if (digits == "") {
    return fail("invalid digit found in string");
  }
  let (let lo, let hi) = big_range(bits, signed);
  let base = 0n + radix;
  let n = 0n;
  for (let c in digits.chars()) {
    let d = digit_value(c) ?? radix;
    if (d >= radix) {
      return fail("invalid digit found in string");
    }
    n = if (negative) { n * base - d } else { n * base + d };
    if (n > hi) {
      return fail("number too large to fit in target type");
    }
    if (n < lo) {
      return fail("number too small to fit in target type");
    }
  }
  root.Ok { value: n }
}

function int_parse(text: string, radix: int, bits: int, signed: bool) -> root.Ok<int> | root.Err<ParseIntError> {
  match (big_parse(text, radix, bits, signed)) {
    let n: root.Ok<bigint> => root.Ok { value: root.to_int(n.value) },
    let e: root.Err<ParseIntError> => e,
  }
}

/// `Path::strip_prefix` failed.
class StripPrefixError {
  implements baml.ToString {
    function to_string(self) -> string {
      "prefix not found"
    }
  }
}

class Utf8Error {
  valid_up_to: bigint,
  /// `null` when the text ends within a character.
  error_len: bigint?,

  implements baml.ToString {
    function to_string(self) -> string {
      match (self.error_len) {
        null => `incomplete utf-8 byte sequence from index ${self.valid_up_to}`,
        let n: bigint => `invalid utf-8 sequence of ${n} bytes from index ${self.valid_up_to}`,
      }
    }
  }
}

/// The `Utf8Error` of a `String::from_utf8`, with the bytes it took.
class FromUtf8Error {
  bytes: int[],
  error: Utf8Error,

  implements baml.ToString {
    function to_string(self) -> string {
      self.error.to_string()
    }
  }
}

/// `Utf8Chunk`: text, then the bytes after it that are none.
class Utf8Chunk {
  valid: string,
  invalid: int[],
}

/// `io::Error`: the name of its `ErrorKind`, and what it displays as.
class IoError {
  kind: string,
  message: string,
  /// The system's error code, when the error came from it.
  code: int?,

  implements baml.ToString {
    function to_string(self) -> string {
      self.message
    }
  }
}

/// `{}` of an `io::ErrorKind`, held as its name.
function io_kind_text(kind: string) -> string {
  match (kind) {
    "AddrInUse" => "address in use",
    "AddrNotAvailable" => "address not available",
    "AlreadyExists" => "entity already exists",
    "ArgumentListTooLong" => "argument list too long",
    "BrokenPipe" => "broken pipe",
    "ConnectionAborted" => "connection aborted",
    "ConnectionRefused" => "connection refused",
    "ConnectionReset" => "connection reset",
    "CrossesDevices" => "cross-device link or rename",
    "Deadlock" => "deadlock",
    "DirectoryNotEmpty" => "directory not empty",
    "ExecutableFileBusy" => "executable file busy",
    "FileTooLarge" => "file too large",
    "HostUnreachable" => "host unreachable",
    "Interrupted" => "operation interrupted",
    "InvalidData" => "invalid data",
    "InvalidFilename" => "invalid filename",
    "InvalidInput" => "invalid input parameter",
    "IsADirectory" => "is a directory",
    "NetworkDown" => "network down",
    "NetworkUnreachable" => "network unreachable",
    "NotADirectory" => "not a directory",
    "NotConnected" => "not connected",
    "NotFound" => "entity not found",
    "NotSeekable" => "seek on unseekable file",
    "Other" => "other error",
    "OutOfMemory" => "out of memory",
    "PermissionDenied" => "permission denied",
    "QuotaExceeded" => "quota exceeded",
    "ReadOnlyFilesystem" => "read-only filesystem or storage medium",
    "ResourceBusy" => "resource busy",
    "StaleNetworkFileHandle" => "stale network file handle",
    "StorageFull" => "no storage space",
    "TimedOut" => "timed out",
    "TooManyLinks" => "too many links",
    "UnexpectedEof" => "unexpected end of file",
    "Unsupported" => "unsupported",
    "WouldBlock" => "operation would block",
    "WriteZero" => "write zero",
    _ => "uncategorized error",
  }
}

/// One error of a chain: what it displays as, and the name of its `ErrorKind`
/// when it is an `io::Error`.
class ErrorCause {
  message: string,
  kind: string?,
}

/// `dyn Error`: an error and what caused it, from the
/// outside in.
class AnyError {
  causes: ErrorCause[],

  implements baml.ToString {
    function to_string(self) -> string {
      self.causes[0].message
    }
  }
}

function any_error(message: string) -> AnyError {
  AnyError { causes: [ErrorCause { message: message }] }
}

/// An error that displays as `message`, with the source it has, if any.
function any_error_of(message: string, source: AnyError?) -> AnyError {
  AnyError { causes: [ErrorCause { message: message }, ...(source?.causes ?? [])] }
}

function any_io(e: IoError) -> AnyError {
  AnyError { causes: [ErrorCause { message: e.message, kind: e.kind }] }
}

function any_source(e: AnyError) -> AnyError? {
  if (e.causes.length() > 1) { AnyError { causes: e.causes.slice(1, e.causes.length()) } } else { null }
}

/// The error itself as an `io::Error`, when it is one.
function any_as_io(e: AnyError) -> IoError? {
  let cause = e.causes[0];
  let kind = cause.kind ?? return null;
  IoError { kind: kind, message: cause.message }
}

/// `{}`, and `{:#}` when `alternate`.
function any_text(e: AnyError, alternate: bool) -> string {
  if (alternate) { e.causes.map((c) -> { c.message }).join(": ") } else { e.causes[0].message }
}

/// `io::Stdout` and `io::Stderr`, and their locks.
class StdStream {
  stderr: bool,
}

function stream_write(s: StdStream, text: string) -> root.Ok<null> | root.Err<IoError> {
  {
    if (s.stderr) { baml.io.eprint(text) } else { baml.io.print(text) };
    root.Ok { value: null }
  } catch (e) {
    let p: baml.panics.HostUnavailable => root.Err { error: IoError { kind: "Other", message: p.message } },
  }
}

/// `io::Stdin` and its lock.
class Stdin {}

/// `io::Write`.
interface Write {
  function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> throws never;
  function flush(self) -> root.Ok<null> | root.Err<IoError> throws never;
  function write_all(self, buf: int[]) -> root.Ok<null> | root.Err<IoError> throws never {
    let rest = buf;
    while (rest) {
      match (self.write(rest)) {
        let n: root.Ok<bigint> => {
          if (n.value == 0n) {
            let error = IoError { kind: "WriteZero", message: "failed to write whole buffer" };
            return root.Err { error: error };
          }
          rest = rest.slice(root.to_int(n.value), rest.length());
        },
        let e: root.Err<IoError> => {
          if (e.error.kind != "Interrupted") {
            return e;
          }
        },
      }
    }
    root.Ok { value: null }
  }
  function write_fmt(self, text: string) -> root.Ok<null> | root.Err<IoError> throws never {
    self.write_all(text.to_utf8().to_array())
  }
}

/// What an enum's own `Write` impl does.
class WriteBy {
  write_with: (int[]) -> root.Ok<bigint> | root.Err<IoError> throws never,
  flush_with: () -> root.Ok<null> | root.Err<IoError> throws never,
  implements Write {
    function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> throws never {
      let write_with = self.write_with;
      write_with(buf)
    }
    function flush(self) -> root.Ok<null> | root.Err<IoError> throws never {
      let flush_with = self.flush_with;
      flush_with()
    }
  }
}

/// `io::Read`.
interface Read {
  /// Fills `buf` from its start; how many bytes it gave.
  function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> throws never;
  function read_exact(self, buf: int[]) -> root.Ok<null> | root.Err<IoError> throws never {
    let at = 0;
    while (at < buf.length()) {
      let part = buf.slice(at, buf.length());
      match (self.read(part)) {
        let n: root.Ok<bigint> => {
          if (n.value == 0n) {
            let error = IoError { kind: "UnexpectedEof", message: "failed to fill whole buffer" };
            return root.Err { error: error };
          }
          fill_part<int>(buf, at, part);
          at += root.to_int(n.value);
        },
        let e: root.Err<IoError> => {
          if (e.error.kind != "Interrupted") {
            return e;
          }
        },
      }
    }
    root.Ok { value: null }
  }
  /// Adds the rest to `buf`; how many bytes that was.
  function read_to_end(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> throws never {
    let before = buf.length();
    let part = baml.Array.filled(READ_SIZE, 0);
    while (true) {
      match (self.read(part)) {
        let n: root.Ok<bigint> => {
          if (n.value == 0n) {
            return root.Ok { value: root.to_bigint(buf.length() - before) };
          }
          for (let byte in part.slice(0, root.to_int(n.value))) {
            buf.push(byte);
          }
        },
        let e: root.Err<IoError> => {
          if (e.error.kind != "Interrupted") {
            return e;
          }
        },
      }
    }
  }
}

/// The size of the buffers `io::BufReader` and `io::BufWriter` have.
const READ_SIZE = 8192;

/// `io::BufWriter`: the bytes of `buf` are still to be written to `inner`.
class BufWriter<W> {
  inner: W,
  buf: int[],
  capacity: int,
}

function buf_writer<W>(inner: W, capacity: int) -> BufWriter<W> {
  BufWriter<W> { inner: inner, buf: [], capacity: capacity }
}

/// Writes out what `to` holds; what could not be written stays there.
function flush_buffer<W extends Write>(to: BufWriter<W>) -> root.Ok<null> | root.Err<IoError> {
  while (to.buf) {
    match (to.inner.write(to.buf)) {
      let n: root.Ok<bigint> => {
        if (n.value == 0n) {
          let error = IoError { kind: "WriteZero", message: "failed to write the buffered data" };
          return root.Err { error: error };
        }
        to.buf = to.buf.slice(root.to_int(n.value), to.buf.length());
      },
      let e: root.Err<IoError> => {
        if (e.error.kind != "Interrupted") {
          return e;
        }
      },
    }
  }
  root.Ok { value: null }
}

implements<W extends Write> Write for BufWriter<W> {
  function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    if (self.buf.length() + buf.length() > self.capacity) {
      if let e: root.Err<IoError> = flush_buffer<W>(self) {
        return e;
      }
    }
    if (buf.length() >= self.capacity) {
      return self.inner.write(buf);
    }
    for (let byte in buf) {
      self.buf.push(byte);
    }
    root.Ok { value: root.to_bigint(buf.length()) }
  }
  function flush(self) -> root.Ok<null> | root.Err<IoError> {
    match (flush_buffer<W>(self)) {
      let e: root.Err<IoError> => e,
      _ => self.inner.flush(),
    }
  }
}

/// `io::BufRead`.
interface BufRead requires Read {
  /// The bytes read and not consumed yet, after reading more if there are
  /// none; empty at the end.
  function fill_buf(self) -> root.Ok<int[]> | root.Err<IoError> throws never;
  function consume(self, n: bigint) -> void throws never;
  /// Adds the bytes up to `byte`, and that, to `buf`; how many that was.
  function read_until(self, byte: int, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> throws never {
    let count = 0;
    while (true) {
      match (self.fill_buf()) {
        let have: root.Ok<int[]> => {
          let at = have.value.index_of(byte);
          let used = if let at: int = at { at + 1 } else { have.value.length() };
          for (let byte in have.value.slice(0, used)) {
            buf.push(byte);
          }
          self.consume(root.to_bigint(used));
          count += used;
          if (at != null || used == 0) {
            return root.Ok { value: root.to_bigint(count) };
          }
        },
        let e: root.Err<IoError> => {
          if (e.error.kind != "Interrupted") {
            return e;
          }
        },
      }
    }
  }
}

/// `io::Empty`.
class Empty {
  implements Read {
    function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
      root.Ok { value: 0n }
    }
  }
  implements BufRead {
    function fill_buf(self) -> root.Ok<int[]> | root.Err<IoError> {
      root.Ok { value: [] }
    }
    function consume(self, n: bigint) -> void {}
  }
}

function empty() -> Empty {
  Empty {}
}

/// `io::BufReader`: the bytes of `buf` from `at` on are still to be read.
class BufReader<R> {
  inner: R,
  buf: int[],
  at: int,
}

function buf_reader<R>(inner: R) -> BufReader<R> {
  BufReader<R> { inner: inner, buf: [], at: 0 }
}

implements<R extends Read> Read for BufReader<R> {
  function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    if (self.at == self.buf.length() && buf.length() >= READ_SIZE) {
      return self.inner.read(buf);
    }
    match (self.fill_buf()) {
      let e: root.Err<IoError> => e,
      let have: root.Ok<int[]> => {
        let part = have.value.slice(0, buf.length());
        fill_part<int>(buf, 0, part);
        self.consume(root.to_bigint(part.length()));
        root.Ok { value: root.to_bigint(part.length()) }
      },
    }
  }
}

implements<R extends Read> BufRead for BufReader<R> {
  function fill_buf(self) -> root.Ok<int[]> | root.Err<IoError> {
    if (self.at == self.buf.length()) {
      let part = baml.Array.filled(READ_SIZE, 0);
      match (self.inner.read(part)) {
        let n: root.Ok<bigint> => {
          self.buf = part.slice(0, root.to_int(n.value));
          self.at = 0;
        },
        let e: root.Err<IoError> => return e,
      }
    }
    root.Ok { value: self.buf.slice(self.at, self.buf.length()) }
  }
  function consume(self, n: bigint) -> void {
    self.at = (self.at + root.to_int(n)).min(self.buf.length());
  }
}

/// `io::Take`: at most `limit` more bytes of `inner`.
class Take<R> {
  inner: R,
  limit: bigint,
}

function read_take<R>(inner: R, limit: bigint) -> Take<R> {
  Take<R> { inner: inner, limit: limit }
}

implements<R extends Read> Read for Take<R> {
  function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    if (self.limit == 0n) {
      return root.Ok { value: 0n };
    }
    if (root.to_bigint(buf.length()) <= self.limit) {
      let n = self.inner.read(buf);
      if let n: root.Ok<bigint> = n {
        self.limit -= n.value;
      }
      return n;
    }
    let part = buf.slice(0, root.to_int(self.limit));
    let n = self.inner.read(part);
    if let n: root.Ok<bigint> = n {
      fill_part<int>(buf, 0, part);
      self.limit -= n.value;
    }
    n
  }
}

/// A `&[u8]` that is read from: the bytes from `at` on are still to be read.
class SliceReader {
  bytes: int[],
  at: int,
  implements Read {
    function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
      let part = self.bytes.slice(self.at, self.at + buf.length());
      fill_part<int>(buf, 0, part);
      self.at += part.length();
      root.Ok { value: root.to_bigint(part.length()) }
    }
  }
  implements BufRead {
    function fill_buf(self) -> root.Ok<int[]> | root.Err<IoError> {
      root.Ok { value: self.bytes.slice(self.at, self.bytes.length()) }
    }
    function consume(self, n: bigint) -> void {
      self.at = (self.at + root.to_int(n)).min(self.bytes.length());
    }
  }
}

function slice_reader(bytes: int[]) -> SliceReader {
  SliceReader { bytes: bytes, at: 0 }
}

const NOT_UTF8 = "stream did not contain valid UTF-8";

/// `BufRead::lines`.
function buf_lines<R extends BufRead>(r: R) -> baml.iter.Iterator<Item = root.Ok<string> | root.Err<IoError>> {
  pull<R, root.Ok<string> | root.Err<IoError>>(r, (r) -> {
    let line: int[] = [];
    match (r.read_until(10, line)) {
      let e: root.Err<IoError> => e,
      let n: root.Ok<bigint> => {
        if (n.value == 0n) {
          return null;
        }
        if (line.at(-1) == 10) {
          line.pop();
          if (line.at(-1) == 13) {
            line.pop();
          }
        }
        read_text(line)
      },
    }
  })
}

function read_text(bytes: int[]) -> root.Ok<string> | root.Err<IoError> {
  match (str_from_utf8(bytes)) {
    let text: root.Ok<string> => text,
    root.Err<Utf8Error> => root.Err {
      error: IoError { kind: "InvalidData", message: NOT_UTF8 },
    },
  }
}

/// `io::read_to_string`.
function read_to_string<R extends Read>(r: R) -> root.Ok<string> | root.Err<IoError> {
  let bytes: int[] = [];
  match (r.read_to_end(bytes)) {
    let e: root.Err<IoError> => e,
    root.Ok<bigint> => read_text(bytes),
  }
}

/// Stores `part` in `xs` from `start` on.
function fill_part<T>(xs: T[], start: int, part: T[]) -> void {
  let length = part.length();
  for (let i = 0; i < length; i += 1) {
    xs[start + i] = part[i];
  }
}

implements Write for StdStream {
  function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    match (stream_write(self, str_from_utf8_lossy(buf))) {
      root.Ok<null> => root.Ok { value: root.to_bigint(buf.length()) },
      let e: root.Err<IoError> => e,
    }
  }
  function flush(self) -> root.Ok<null> | root.Err<IoError> {
    root.Ok { value: null }
  }
  function write_fmt(self, text: string) -> root.Ok<null> | root.Err<IoError> {
    stream_write(self, text)
  }
}

implements Write for int[] {
  function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
    for (let byte in buf) {
      self.push(byte);
    }
    root.Ok { value: root.to_bigint(buf.length()) }
  }
  function flush(self) -> root.Ok<null> | root.Err<IoError> {
    root.Ok { value: null }
  }
}

function io_error(kind: string, message: string) -> IoError {
  IoError { kind: kind, message: message }
}

/// The `io::Error` that is only an `io::ErrorKind`.
function io_error_of(kind: string) -> IoError {
  IoError { kind: kind, message: io_kind_text(kind) }
}

function ascii_case(bytes: int[], upper: bool) -> int[] {
  bytes.map((b) -> { byte_ascii_case(b, upper) })
}

function byte_ascii_case(b: int, upper: bool) -> int {
  if (upper && byte_is_lowercase(b)) {
    b - 32
  } else if (!upper && byte_is_uppercase(b)) {
    b + 32
  } else {
    b
  }
}

// `u8::is_ascii_alphabetic` and the like; each also takes a code point.

function byte_is_lowercase(b: int) -> bool {
  b >= 97 && b <= 122
}

function byte_is_uppercase(b: int) -> bool {
  b >= 65 && b <= 90
}

function byte_is_alphabetic(b: int) -> bool {
  byte_is_lowercase(b) || byte_is_uppercase(b)
}

function byte_is_digit(b: int) -> bool {
  b >= 48 && b <= 57
}

function byte_is_alphanumeric(b: int) -> bool {
  byte_is_alphabetic(b) || byte_is_digit(b)
}

function byte_is_hexdigit(b: int) -> bool {
  byte_is_digit(b) || (b >= 65 && b <= 70) || (b >= 97 && b <= 102)
}

function byte_is_graphic(b: int) -> bool {
  b >= 33 && b <= 126
}

function byte_is_punctuation(b: int) -> bool {
  byte_is_graphic(b) && !byte_is_alphanumeric(b)
}

/// Unlike `char::is_whitespace`, without the vertical tab.
function byte_is_whitespace(b: int) -> bool {
  b == 32 || b == 9 || b == 10 || b == 12 || b == 13
}

function byte_is_control(b: int) -> bool {
  (b >= 0 && b < 32) || b == 127
}

/// `str::to_ascii_uppercase`, or `to_ascii_lowercase`.
function str_ascii_case(s: string, upper: bool) -> string {
  str_from_utf8_lossy(ascii_case(s.to_utf8().to_array(), upper))
}

/// `IsTerminal` of the standard stream named `stream`.
function std_is_terminal(stream: string) -> bool {
  {
    let info = baml.sys.host_info();
    match (stream) {
      "stdin" => info.stdin_is_terminal,
      "stdout" => info.stdout_is_terminal,
      _ => info.stderr_is_terminal,
    }
  } catch (e) {
    baml.errors.Io => false,
  }
}

/// `env::current_dir` and `env::current_exe`. BAML's `Io` error doesn't say
/// what kind it is.
function env_path(get: () -> string throws baml.errors.Io) -> root.Ok<string> | root.Err<IoError> throws never {
  root.Ok { value: get() } catch (e) {
    let io: baml.errors.Io => root.Err { error: io_error("Other", io.message) },
  }
}

function env_current_dir() -> root.Ok<string> | root.Err<IoError> {
  env_path(() -> { baml.sys.current_dir() })
}

function env_current_exe() -> root.Ok<string> | root.Err<IoError> {
  env_path(() -> { baml.sys.current_exe() })
}

/// `thread::available_parallelism`. BAML gives 0 when the system can't say.
function available_parallelism() -> root.Ok<bigint> | root.Err<IoError> {
  let count = baml.sys.host_info().cpu_count catch (e) {
    baml.errors.Io => 0,
  };
  if (count == 0) {
    let message = "The number of hardware threads is not known for the target platform";
    return root.Err { error: io_error("NotFound", message) };
  }
  root.Ok { value: 0n + count }
}

/// `x` as a `T`, for a place that does not say what type it needs.
function typed<T>(x: T) -> T {
  x
}

/// `x`, which is a `T`: a variant the code around has already tested for.
function as_variant<T>(x: unknown) -> T {
  match (x) {
    let v: T => v,
    _ => baml.sys.panic("internal error: entered unreachable code"),
  }
}

/// `OnceLock::get_or_init`. Another task that asks meanwhile waits, as a
/// thread does in Rust; one that asks from inside `init` has no value to get.
function once_get_or_init<T>(c: root.Cell<T?>, init: () -> T) -> T {
  match (c.value) {
    null => baml.sync.atomic(c, () -> {
      match (c.value) {
        null => {
          let value = init();
          if (c.value != null) {
            baml.sys.panic("reentrant init");
          }
          c.value = value;
          value
        },
        let value: T => value,
      }
    }),
    let value: T => value,
  }
}

/// `OnceLock::set`, which gives `value` back when there is one already.
function once_set<T>(c: root.Cell<T?>, value: T) -> root.Ok<null> | root.Err<T> {
  let old = atomic_update<T?>(c, (old) -> { old ?? value });
  if (old == null) { root.Ok { value: null } } else { root.Err { error: value } }
}

/// `get_or_init` of a cell whose value can be null, and so is in a `Some`.
function once_some_get_or_init<T>(c: root.Cell<root.Some<T>?>, init: () -> T) -> T {
  once_get_or_init<root.Some<T>>(c, () -> { root.Some { value: init() } }).value
}

function once_some_set<T>(c: root.Cell<root.Some<T>?>, value: T) -> root.Ok<null> | root.Err<T> {
  match (once_set<root.Some<T>>(c, root.Some { value: value })) {
    let o: root.Ok<null> => o,
    root.Err<root.Some<T>> => root.Err { error: value },
  }
}

/// Replaces what an atomic holds with what `f` makes of it, with no other
/// task's write in between. Returns what it held.
function atomic_update<T>(c: root.Cell<T>, f: (T) -> T throws never) -> T {
  baml.sync.atomic(c, () -> {
    let old = c.value;
    c.value = f(old);
    old
  })
}

function atomic_swap<T>(c: root.Cell<T>, value: T) -> T {
  atomic_update<T>(c, (_) -> { value })
}

function atomic_compare_exchange<T>(c: root.Cell<T>, current: T, new: T) -> root.Ok<T> | root.Err<T> {
  let old = atomic_update<T>(c, (old) -> { if (old == current) { new } else { old } });
  if (old == current) { root.Ok { value: old } } else { root.Err { error: old } }
}

function int_fetch_add(c: root.Cell<int>, n: int, bits: int, signed: bool) -> int {
  atomic_update<int>(c, (old) -> { root.to_int(big_wrapping(0n + old + n, bits, signed)) })
}

function int_fetch_sub(c: root.Cell<int>, n: int, bits: int, signed: bool) -> int {
  atomic_update<int>(c, (old) -> { root.to_int(big_wrapping(0n + old - n, bits, signed)) })
}

function big_fetch_add(c: root.Cell<bigint>, n: bigint, bits: int, signed: bool) -> bigint {
  atomic_update<bigint>(c, (old) -> { big_wrapping(old + n, bits, signed) })
}

function big_fetch_sub(c: root.Cell<bigint>, n: bigint, bits: int, signed: bool) -> bigint {
  atomic_update<bigint>(c, (old) -> { big_wrapping(old - n, bits, signed) })
}

/// `fmt::Formatter`: the text written so far.
class Formatter {
  out: string,
  /// Whether the format asked for the alternate form, as `{:#}` does.
  alternate: bool,
}

/// What `write` writes to a formatter.
function written(write: (Formatter) -> void) -> string {
  let f = Formatter { out: "", alternate: false };
  write(f);
  f.out
}

/// `fmt::DebugStruct`, or a `DebugTuple` when it is not `named`.
class DebugBuilder {
  f: Formatter,
  name: string,
  fields: string[],
  kind: "struct" | "tuple" | "list" | "set",

  function field(self, text: string) -> Self {
    self.fields.push(text);
    self
  }

  function entries(self, texts: string[]) -> Self {
    self.fields = [...self.fields, ...texts];
    self
  }
}

function debug_builder(f: Formatter, name: string, kind: "struct" | "tuple" | "list" | "set") -> DebugBuilder {
  DebugBuilder { f: f, name: name, fields: [], kind: kind }
}

/// What the builder shows, then `..` if it is not `exhaustive`.
function debug_finish<E>(b: DebugBuilder, exhaustive: bool) -> root.Ok<null> | root.Err<E> {
  let fields = if (exhaustive) { b.fields } else { [...b.fields, ".."] };
  let shown = if (b.kind == "list") {
    `[${fields.join(", ")}]`
  } else if (b.kind == "set") {
    `{${fields.join(", ")}}`
  } else if (!fields) {
    b.name
  } else if (b.kind == "struct") {
    `${b.name} { ${fields.join(", ")} }`
  } else if (b.name == "" && fields.length() == 1) {
    `(${fields[0]},)`
  } else {
    `${b.name}(${fields.join(", ")})`
  };
  formatter_write<E>(b.f, shown)
}

/// What a derived `Debug` writes: `names` has the name of the type, then
/// those of its fields, if they have any.
function debug_fields<E>(f: Formatter, names: string, values: string[]) -> root.Ok<null> | root.Err<E> {
  let names = names.split(" ");
  let name = names[0];
  let shown = if (names.length() == 1) {
    `${name}(${values.join(", ")})`
  } else {
    `${name} { ${values.enumerate().collect().map((v) -> { `${names[v.0 + 1]}: ${v.1}` }).join(", ")} }`
  };
  formatter_write<E>(f, shown)
}

function formatter_write<E>(f: Formatter, s: string) -> root.Ok<null> | root.Err<E> {
  f.out = f.out + s;
  root.Ok { value: null }
}

/// `n` as a `bits`-wide integer when it fits, else null.
function int_checked(n: int, bits: int, signed: bool) -> int? {
  let (let lo, let hi) = int_range(bits, signed);
  if (n < lo || n > hi) { null } else { n }
}

function big_checked(n: bigint, bits: int, signed: bool) -> bigint? {
  let (let lo, let hi) = big_range(bits, signed);
  if (n < lo || n > hi) { null } else { n }
}

/// `checked_add` and the like of an `i64`, given the exact result.
function long_checked(n: bigint) -> int? {
  match (big_checked(n, 64, true)) {
    null => null,
    let n: bigint => root.to_int(n),
  }
}

function int_try(n: bigint, bits: int, signed: bool) -> root.Ok<int> | root.Err<TryFromIntError> {
  match (big_checked(n, bits, signed)) {
    null => root.Err { error: TryFromIntError { too_small: n < 0n } },
    let v: bigint => root.Ok { value: root.to_int(v) },
  }
}

function big_try(n: bigint, bits: int, signed: bool) -> root.Ok<bigint> | root.Err<TryFromIntError> {
  match (big_checked(n, bits, signed)) {
    null => root.Err { error: TryFromIntError { too_small: n < 0n } },
    let v: bigint => root.Ok { value: v },
  }
}

function int_wrapping(n: int, bits: int, signed: bool) -> int {
  root.to_int(big_wrapping(0n + n, bits, signed))
}

function big_wrapping(n: bigint, bits: int, signed: bool) -> bigint {
  let m = big_pow2(bits);
  let r = ((n % m) + m) % m;
  if (signed && r >= m / 2n) { r - m } else { r }
}

function int_saturating(n: int, bits: int, signed: bool) -> int {
  let (let lo, let hi) = int_range(bits, signed);
  if (n < lo) { lo } else if (n > hi) { hi } else { n }
}

function big_saturating(n: bigint, bits: int, signed: bool) -> bigint {
  let (let lo, let hi) = big_range(bits, signed);
  if (n < lo) { lo } else if (n > hi) { hi } else { n }
}

/// An index BAML gives as an `int`, as a `usize`.
function option_big(n: int?) -> bigint? {
  match (n) {
    null => null,
    let n: int => 0n + n,
  }
}

/// `n`, or the largest `int` when it is more than that.
function clamped(n: bigint) -> int {
  let most = int.max_value();
  if (n > 0n + most) { most } else { root.to_int(n) }
}

/// The index `i`, which must not be past `last`.
function index_up_to(i: bigint, last: int) -> int {
  if (i > 0n + last) {
    baml.sys.panic("index out of bounds");
  }
  root.to_int(i)
}

/// The length of `xs[start..end]`, for an `xs` of this length.
function length_between(length: int, start: int, end: int) -> int {
  if (start < 0 || start > end || end > length) {
    baml.sys.panic(`range ${start}..${end} out of range for slice of length ${length}`);
  }
  end - start
}

/// The length of `xs[start..]`.
function length_from(length: int, start: int) -> int {
  length_between(length, start, length)
}

/// A `char` as a number. A method would do, but BAML has none on the union of
/// the literals a `match` has narrowed one to.
function char_code(c: string) -> int {
  c.to_code_points()[0]
}

/// `ascii::escape_default`, the bytes it gives.
function ascii_escape(byte: int) -> int[] {
  byte_escape_ascii(byte).to_utf8().to_array()
}

/// The item at `at`, or that far from the end when negative: `[T]::get` for
/// items that can be `null`.
function list_at<T>(xs: T[], at: int) -> root.Some<T>? {
  let i = if (at < 0) { xs.length() + at } else { at };
  if (i < 0 || i >= xs.length()) { null } else { root.Some<T> { value: xs[i] } }
}

/// `Vec::insert`.
function list_insert<T>(xs: T[], i: bigint, x: T) -> null {
  xs.insert(x, index_up_to(i, xs.length())) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("insertion index out of bounds"),
  };
  null
}

/// `[T]::swap`.
function list_swap<T>(xs: T[], a: bigint, b: bigint) -> null {
  let last = xs.length() - 1;
  let (let a, let b) = (index_up_to(a, last), index_up_to(b, last));
  let x = xs[a];
  xs[a] = xs[b];
  xs[b] = x;
  null
}

/// `Vec::split_off`.
function list_split_off<T>(xs: T[], at: bigint) -> T[] {
  let at = index_up_to(at, xs.length());
  let rest = xs.slice(at, xs.length());
  while (xs.length() > at) {
    xs.pop();
  }
  rest
}

/// `xs` as an array of `length` items, or `TryFromSliceError`.
function array_from<T>(xs: T[], length: int) -> root.Ok<T[]> | root.Err<TryFromSliceError> {
  if (xs.length() != length) {
    return root.Err { error: TryFromSliceError {} };
  }
  root.Ok { value: xs.slice(0, length) }
}

/// The number of bits set among the low `bits` of `n`.
function count_ones(n: bigint, bits: int) -> int {
  let rest = big_wrapping(n, bits, false);
  let count = 0;
  while (rest != 0n) {
    rest = rest & (rest - 1n);
    count += 1;
  }
  count
}

function count_zeros(n: bigint, bits: int) -> int {
  bits - count_ones(n, bits)
}

function trailing_zeros(n: bigint, bits: int) -> int {
  let rest = big_wrapping(n, bits, false);
  if (rest == 0n) {
    return bits;
  }
  let count = 0;
  while ((rest & 255n) == 0n) {
    rest = rest >> 8;
    count += 8;
  }
  while ((rest & 1n) == 0n) {
    rest = rest >> 1;
    count += 1;
  }
  count
}

function leading_zeros(n: bigint, bits: int) -> int {
  let rest = big_wrapping(n, bits, false);
  let left = bits;
  while (rest > 255n) {
    rest = rest >> 8;
    left -= 8;
  }
  while (rest != 0n) {
    rest = rest >> 1;
    left -= 1;
  }
  left
}

function trailing_ones(n: bigint, bits: int) -> int {
  trailing_zeros(-1n - n, bits)
}

function leading_ones(n: bigint, bits: int) -> int {
  leading_zeros(-1n - n, bits)
}

function is_power_of_two(n: bigint) -> bool {
  n != 0n && (n & (n - 1n)) == 0n
}

function next_power_of_two(n: bigint) -> bigint {
  let power = 1n;
  while (power < n) {
    power = power << 1;
  }
  power
}

function big_wrapping_shl(n: bigint, by: int, bits: int, signed: bool) -> bigint {
  big_wrapping(n << by, bits, signed)
}

function int_wrapping_shl(n: int, by: int, bits: int, signed: bool) -> int {
  root.to_int(big_wrapping(root.to_bigint(n) << by, bits, signed))
}

function big_wrapping_shr(n: bigint, by: int, bits: int, signed: bool) -> bigint {
  n >> by
}

function int_wrapping_shr(n: int, by: int, bits: int, signed: bool) -> int {
  n >> by
}

function big_checked_shl(n: bigint, by: int, bits: int, signed: bool) -> bigint? {
  if (by >= bits) { null } else { big_wrapping_shl(n, by, bits, signed) }
}

function int_checked_shl(n: int, by: int, bits: int, signed: bool) -> int? {
  if (by >= bits) { null } else { int_wrapping_shl(n, by, bits, signed) }
}

function big_checked_shr(n: bigint, by: int, bits: int, signed: bool) -> bigint? {
  if (by >= bits) { null } else { n >> by }
}

function int_checked_shr(n: int, by: int, bits: int, signed: bool) -> int? {
  if (by >= bits) { null } else { n >> by }
}

/// The `size` bytes of the integer `n`, the least significant first unless
/// `big_endian`.
function number_bytes(n: bigint, size: int, big_endian: bool) -> int[] {
  let bytes: int[] = [];
  let rest = n;
  while (bytes.length() < size) {
    bytes.push(root.to_int(rest & 255n));
    rest = rest >> 8;
  }
  if (big_endian) {
    bytes.reverse();
  }
  bytes
}

/// The number those bytes are, taken as one without a sign.
function bytes_number(bytes: int[], big_endian: bool) -> bigint {
  let place = 0;
  let n = 0n;
  for (let byte in bytes) {
    if (big_endian) {
      n = (n << 8) | (0n + byte);
    } else {
      n = n | ((0n + byte) << place);
      place += 8;
    }
  }
  n
}

/// `n` unless it is `excluded`: what `NonZero::new` gives.
function not_equal_to<T>(n: T, excluded: T) -> T? {
  if (n == excluded) { null } else { n }
}

function int_sum(xs: baml.iter.Iterable<Item = int, Error = never>, bits: int, signed: bool) -> int {
  let (let lo, let hi) = int_range(bits, signed);
  let sum = 0;
  for (let x in xs) {
    // Tested before it is made: an `int` wraps.
    if (if (x > 0) { sum > hi - x } else { sum < lo - x }) {
      baml.sys.panic("attempt to add with overflow");
    }
    sum += x;
  }
  sum
}

function big_sum(xs: baml.iter.Iterable<Item = bigint, Error = never>, bits: int, signed: bool) -> bigint {
  let (let lo, let hi) = big_range(bits, signed);
  let sum = 0n;
  for (let x in xs) {
    sum += x;
    if (sum < lo || sum > hi) {
      baml.sys.panic("attempt to add with overflow");
    }
  }
  sum
}

/// Rust gives `-0.0` for the sum of nothing.
function float_sum(xs: baml.iter.Iterable<Item = float, Error = never>) -> float {
  let sum = -0.0;
  for (let x in xs) {
    sum += x;
  }
  sum
}

/// `Iterator::nth` of what is not a list.
function iter_nth<T>(it: baml.iter.Iterator<Item = T>, n: bigint) -> T? {
  let left = n;
  while (left > 0n) {
    if (next_or_null<T>(it) == null) {
      return null;
    }
    left -= 1n;
  }
  next_or_null<T>(it)
}

function big_pow2(bits: int) -> bigint {
  1n << bits
}

function big_range(bits: int, signed: bool) -> (bigint, bigint) {
  let m = big_pow2(bits);
  if (signed) { (0n - m / 2n, m / 2n - 1n) } else { (0n, m - 1n) }
}

function int_range(bits: int, signed: bool) -> (int, int) {
  let (let lo, let hi) = big_range(bits, signed);
  (root.to_int(lo), root.to_int(hi))
}

/// The values of `start..end`, which Rust iterates lazily.
function range_list(start: int, end: int) -> int[] {
  if (end <= start) {
    return [];
  }
  baml.Array.generate(end - start, (i) -> { start + i })
}

function big_range_list(start: bigint, end: bigint) -> bigint[] {
  let out: bigint[] = [];
  let i = start;
  while (i < end) {
    out.push(i);
    i = i + 1n;
  }
  out
}

function enumerate<T>(xs: T[]) -> (bigint, T)[] {
  let out: (bigint, T)[] = [];
  let i = 0n;
  for (let x in xs) {
    out.push((i, x));
    i = i + 1n;
  }
  out
}

/// `[T]::chunks`
function chunks<T>(xs: T[], size: int) -> T[][] {
  if (size == 0) {
    baml.sys.panic("chunk size must be non-zero");
  }
  baml.Array.generate((xs.length() + size - 1) / size, (i) -> { xs.slice(i * size, (i + 1) * size) })
}

/// `[T]::chunks_exact`: the chunks still to come, and the items that don't
/// fill one.
class ChunksExact<T> {
  chunks: T[][],
  rest: T[],
}

function chunks_exact<T>(xs: T[], size: int) -> ChunksExact<T> {
  if (size == 0) {
    baml.sys.panic("chunk size must be non-zero");
  }
  let whole = xs.length() / size * size;
  ChunksExact<T> { chunks: chunks<T>(xs.slice(0, whole), size), rest: xs.slice(whole, xs.length()) }
}

function chunks_exact_next<T>(it: ChunksExact<T>) -> T[]? {
  it.chunks.shift()
}

/// `[T]::windows`
function windows<T>(xs: T[], size: int) -> T[][] {
  if (size == 0) {
    baml.sys.panic("window size must be non-zero");
  }
  if (xs.length() < size) {
    return [];
  }
  baml.Array.generate(xs.length() - size + 1, (i) -> { xs.slice(i, i + size) })
}

/// `xs.zip(it)`, which takes from `it` only what it pairs.
function zip_iter<A, B>(a: A[], b: baml.iter.Iterator<Item = B>) -> (A, B)[] {
  zip(a, b.take(a.length()).collect())
}

function zip<A, B>(a: A[], b: B[]) -> (A, B)[] {
  let n = if (a.length() < b.length()) { a.length() } else { b.length() };
  baml.Array.generate(n, (i) -> { (a[i], b[i]) })
}

/// The result of an operation on 32-bit or narrower integers, which panics
/// when it overflows.
function int_fits(n: int, bits: int, signed: bool) -> int {
  int_checked(n, bits, signed) ?? baml.sys.panic("arithmetic operation overflowed")
}

function big_fits(n: bigint, bits: int, signed: bool) -> bigint {
  big_checked(n, bits, signed) ?? baml.sys.panic("arithmetic operation overflowed")
}

function int_signed_div(x: int, y: int, bits: int) -> int {
  if (y == -1 && x == int_range(bits, true).0) {
    baml.sys.panic("attempt to divide with overflow");
  }
  x / y
}

function int_signed_rem(x: int, y: int, bits: int) -> int {
  if (y == -1 && x == int_range(bits, true).0) {
    baml.sys.panic("attempt to calculate the remainder with overflow");
  }
  x % y
}

function big_signed_div(x: bigint, y: bigint, bits: int) -> bigint {
  if (y == -1n && x == big_range(bits, true).0) {
    baml.sys.panic("attempt to divide with overflow");
  }
  x / y
}

function big_signed_rem(x: bigint, y: bigint, bits: int) -> bigint {
  if (y == -1n && x == big_range(bits, true).0) {
    baml.sys.panic("attempt to calculate the remainder with overflow");
  }
  x % y
}

/// The result of a subtraction of unsigned integers, which panics when it
/// would be negative.
function unsigned(n: bigint) -> bigint {
  if (n < 0n) {
    baml.sys.panic("attempt to subtract with overflow");
  }
  n
}

/// Fails the test that gave `r` if that is an `Err`.
function test_result<T, E>(r: root.Ok<T> | root.Err<E>) -> void {
  match (r) {
    root.Ok<T> => {},
    root.Err<E> => baml.sys.panic("the test returned an `Err`"),
  }
}

/// Whether `f` panics.
function panics(f: () -> void) -> bool {
  {
    f();
    false
  } catch_all (e) {
    baml.panics.Panic => true,
    _ => false,
  }
}

/// `&s[start..end]`, by byte offsets.
function str_slice(s: string, start: bigint, end: bigint) -> string {
  let first = root.to_int(start);
  let last = root.to_int(end);
  if (first > last || last > s.byte_length()) {
    baml.sys.panic("byte range is out of bounds of the string");
  }
  if (s.byte_length() == s.length()) {
    return s.slice(first, last);
  }
  let bytes = s.to_utf8().to_array().slice(first, last);
  baml.String.from_utf8(baml.Uint8Array.from_array(bytes)) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("byte index is not a char boundary"),
  }
}

function is_char_boundary(s: string, at: bigint) -> bool {
  let end = root.to_bigint(s.byte_length());
  if (at == 0n || at >= end) {
    return at == 0n || at == end;
  }
  // Only the first byte of a character is not `0b10xxxxxx`.
  s.byte_length() == s.length() || (s.to_utf8().to_array()[root.to_int(at)] & 192) != 128
}

function str_split(s: string, by: string) -> string[] {
  // Rust also splits before the first character and after the last.
  if (by == "") { ["", ...s.chars(), ""] } else { s.split(by) }
}

function str_split_whitespace(s: string) -> string[] {
  str_split_where(s, (c) -> { c.is_whitespace() }).filter((word) -> { word != "" })
}

function str_split_ascii_whitespace(s: string) -> string[] {
  str_split_where(s, (c) -> { c.is_ascii_whitespace() }).filter((word) -> { word != "" })
}

// The `str` methods that take a pattern, for one that tests a character.

function str_split_where(s: string, matches: (string) -> bool) -> string[] {
  let chars = s.chars();
  let out: string[] = [];
  let start = 0;
  for (let (let i, let c) in chars.enumerate()) {
    if (matches(c)) {
      out.push(chars.slice(start, i).join(""));
      start = i + 1;
    }
  }
  out.push(chars.slice(start, chars.length()).join(""));
  out
}

function str_find_where(s: string, matches: (string) -> bool) -> bigint? {
  let at = 0n;
  for (let c in s.chars()) {
    if (matches(c)) {
      return at;
    }
    at += 0n + c.byte_length();
  }
  null
}

function str_rfind_where(s: string, matches: (string) -> bool) -> bigint? {
  let at = 0n + s.byte_length();
  for (let c in s.chars().reverse()) {
    at -= 0n + c.byte_length();
    if (matches(c)) {
      return at;
    }
  }
  null
}

function str_contains_where(s: string, matches: (string) -> bool) -> bool {
  s.chars().some(matches)
}

function str_starts_with_where(s: string, matches: (string) -> bool) -> bool {
  match (s.chars().at(0)) {
    null => false,
    let c: string => matches(c),
  }
}

function str_ends_with_where(s: string, matches: (string) -> bool) -> bool {
  match (s.chars().at(-1)) {
    null => false,
    let c: string => matches(c),
  }
}

function str_strip_prefix_where(s: string, matches: (string) -> bool) -> string? {
  if (str_starts_with_where(s, matches)) { s.slice(1, s.length()) } else { null }
}

function str_strip_suffix_where(s: string, matches: (string) -> bool) -> string? {
  if (str_ends_with_where(s, matches)) { s.slice(0, s.length() - 1) } else { null }
}

function str_trim_start_matches_where(s: string, matches: (string) -> bool) -> string {
  match (s.chars().find_index((c) -> { !matches(c) })) {
    null => "",
    let i: int => s.slice(i, s.length()),
  }
}

function str_trim_end_matches_where(s: string, matches: (string) -> bool) -> string {
  match (s.chars().find_last_index((c) -> { !matches(c) })) {
    null => "",
    let i: int => s.slice(0, i + 1),
  }
}

/// Tests no character twice.
function str_trim_matches_where(s: string, matches: (string) -> bool) -> string {
  let chars = s.chars();
  match (chars.find_index((c) -> { !matches(c) })) {
    null => "",
    let start: int => {
      let end = chars.length();
      while (end > start + 1 && matches(chars[end - 1])) {
        end -= 1;
      }
      chars.slice(start, end).join("")
    },
  }
}

// These take text too.

function str_trim_start_matches(s: string, by: string) -> string {
  let rest = s;
  while (by != "" && rest.starts_with(by)) {
    rest = rest.slice(by.length(), rest.length());
  }
  rest
}

function str_trim_end_matches(s: string, by: string) -> string {
  let rest = s;
  while (by != "" && rest.ends_with(by)) {
    rest = rest.slice(0, rest.length() - by.length());
  }
  rest
}

function str_trim_matches(s: string, by: string) -> string {
  str_trim_matches_where(s, (c) -> { c == by })
}

function str_split_once(s: string, by: string) -> (string, string)? {
  match (s.index_of(by)) {
    null => null,
    let i: int => (s.slice(0, i), s.slice(i + by.length(), s.length())),
  }
}

/// `str::replacen` of a text: the first `count` of them. An empty `from` is
/// found before each character and at the end.
function str_replacen(s: string, from: string, to: string, count: bigint) -> string {
  let (let out, let rest, let left) = ("", s, count);
  if (from == "") {
    for (let c in s.chars()) {
      if (left == 0n) {
        break;
      }
      out = `${out}${to}${c}`;
      rest = rest.slice(1, rest.length());
      left -= 1n;
    }
    return if (left > 0n) { `${out}${to}` } else { `${out}${rest}` };
  }
  while (left > 0n) {
    match (str_split_once(rest, from)) {
      null => {
        left = 0n;
      },
      let found: (string, string) => {
        out = `${out}${found.0}${to}`;
        rest = found.1;
        left -= 1n;
      },
    }
  }
  `${out}${rest}`
}

function str_rsplit_once(s: string, by: string) -> (string, string)? {
  match (s.last_index_of(by)) {
    null => null,
    let i: int => (s.slice(0, i), s.slice(i + by.length(), s.length())),
  }
}

function str_strip_prefix(s: string, prefix: string) -> string? {
  if (s.starts_with(prefix)) { s.slice(prefix.length(), s.length()) } else { null }
}

function str_strip_suffix(s: string, suffix: string) -> string? {
  if (s.ends_with(suffix)) { s.slice(0, s.length() - suffix.length()) } else { null }
}

/// `str::find` and `str::rfind`, which give byte offsets.
function str_find(s: string, what: string) -> bigint? {
  match (s.index_of(what)) {
    null => null,
    let i: int => 0n + s.slice(0, i).byte_length(),
  }
}

function str_rfind(s: string, what: string) -> bigint? {
  match (s.last_index_of(what)) {
    null => null,
    let i: int => 0n + s.slice(0, i).byte_length(),
  }
}

function sorted_keys<K extends baml.ops.Compare, V>(m: map<K, V>) -> K[] {
  m.keys().collect().sort()
}

function sorted_values<K extends baml.ops.Compare, V>(m: map<K, V>) -> V[] {
  sorted_entries<K, V>(m).map((entry) -> { entry.1 })
}

function sorted_entries<K extends baml.ops.Compare, V>(m: map<K, V>) -> (K, V)[] {
  m.entries().collect().sort_by((a, b) -> { a.0.cmp(b.0) })
}

/// The entries of a map whose keys are lists, in their order.
function list_entries<T extends baml.ops.Compare, V>(m: map<T[], V>) -> (T[], V)[] {
  m.entries().collect().sort_by((a, b) -> { list_cmp<T>(a.0, b.0) })
}

function entries_by_key<K, V>(m: map<K, V>, cmp: (K, K) -> baml.ops.Ordering) -> (K, V)[] {
  m.entries().collect().sort_by((a, b) -> { cmp(a.0, b.0) })
}

function keys_of<K, V>(entries: (K, V)[]) -> K[] {
  entries.map((entry) -> { entry.0 })
}

function values_of<K, V>(entries: (K, V)[]) -> V[] {
  entries.map((entry) -> { entry.1 })
}

/// Lists in the order `Ord` gives slices: by the first item that differs.
function sorted_lists<T extends baml.ops.Compare>(xs: T[][]) -> T[][] {
  xs.sort_by((a, b) -> { list_cmp<T>(a, b) })
}

function list_max<T extends baml.ops.Compare>(xs: T[]) -> T? {
  if (xs.length() == 0) { null } else { xs.reduce((a, b) -> { a.max(b) }, xs[0]) }
}

function list_min<T extends baml.ops.Compare>(xs: T[]) -> T? {
  if (xs.length() == 0) { null } else { xs.reduce((a, b) -> { a.min(b) }, xs[0]) }
}

/// `None` comes first.
function option_cmp<T extends baml.ops.Compare>(a: T?, b: T?) -> baml.ops.Ordering {
  match (a) {
    null => if (b == null) { baml.ops.Ordering.Equal } else { baml.ops.Ordering.Less },
    let x => match (b) {
      null => baml.ops.Ordering.Greater,
      let y => x.cmp(y),
    },
  }
}

function list_cmp<T extends baml.ops.Compare>(a: T[], b: T[]) -> baml.ops.Ordering {
  for (let (let i, let x) in a.enumerate()) {
    if (i >= b.length()) {
      return baml.ops.Ordering.Greater;
    }
    let order = x.cmp(b[i]);
    if (order != baml.ops.Ordering.Equal) {
      return order;
    }
  }
  a.length().cmp(b.length())
}

function is_lt(o: baml.ops.Ordering?) -> bool {
  o == baml.ops.Ordering.Less
}

function is_le(o: baml.ops.Ordering?) -> bool {
  o == baml.ops.Ordering.Less || o == baml.ops.Ordering.Equal
}

function is_gt(o: baml.ops.Ordering?) -> bool {
  o == baml.ops.Ordering.Greater
}

function is_ge(o: baml.ops.Ordering?) -> bool {
  o == baml.ops.Ordering.Greater || o == baml.ops.Ordering.Equal
}

/// `Vec::resize`; each new item is a copy of its own when `copies`.
function resized<T>(xs: T[], length: bigint, x: T, copies: bool) -> T[] {
  let n = root.to_int(length);
  let more = n - xs.length();
  if (more <= 0) {
    xs.slice(0, n)
  } else if (copies) {
    xs.concat(repeated<T>(x, more))
  } else {
    xs.concat(baml.Array.filled(more, x))
  }
}

/// `[T]::repeat`.
function list_repeat<T>(xs: T[], n: int) -> T[] {
  baml.Array.generate(xs.length() * n, (i) -> { xs[i % xs.length()] })
}

function repeated<T>(x: T, n: int) -> T[] {
  baml.Array.filled(n, null).map((_) -> { baml.deep_copy(x) })
}

/// What `{:?}` prints of an `Option`, given what it prints of its value.
function options_equal<A, B>(a: A?, b: B?, equal: (A, B) -> bool) -> bool {
  match (a) {
    null => b == null,
    let a: A => match (b) {
      null => false,
      let b: B => equal(a, b),
    },
  }
}

function option_items<T>(x: T?) -> T[] {
  match (x) {
    null => [],
    let v: T => [v],
  }
}

function next_front<T>(items: T[]) -> root.Some<T>? {
  if (items.length() == 0) {
    return null;
  }
  let first = items[0];
  items.shift();
  root.Some<T> { value: first }
}

function next_back<T>(items: T[]) -> T? {
  items.pop()
}

/// What a parameter that Rust can iterate from both ends is given.
class BothEnds<T> {
  items T[]
  start int
  end int

  function next_back(self) -> T? {
    if (self.start >= self.end) {
      return null;
    }
    self.end -= 1;
    self.items[self.end]
  }

  implements baml.iter.Iterable {
    type Item = T
    function iter(self) -> baml.iter.Iterator<Item = T> {
      self
    }
  }

  implements baml.iter.Iterator {
    type Item = T
    function next(self) -> T | baml.iter.Done {
      if (self.start >= self.end) {
        return baml.iter.Done {};
      }
      self.start += 1;
      self.items[self.start - 1]
    }
  }
}

function both_ends<T>(items: T[]) -> baml.iter.Iterator<Item = T> {
  BothEnds<T> { items: items, start: 0, end: items.length() }
}

function iter_both_ends<T>(it: baml.iter.Iterator<Item = T>) -> baml.iter.Iterator<Item = T> {
  match (it) {
    let ends: BothEnds<T> => ends,
    _ => both_ends<T>(it.collect()),
  }
}

function iter_next_back<T>(it: baml.iter.Iterator<Item = T>) -> T? {
  match (it) {
    let ends: BothEnds<T> => ends.next_back(),
    _ => baml.sys.panic("an iterator without its end"),
  }
}

/// Lists, each as an iterator.
function list_iters<T>(lists: T[][]) -> baml.iter.Iterator<Item = baml.iter.Iterator<Item = T>> {
  lists.map((xs: T[]) -> baml.iter.Iterator<Item = T> { xs.iter() }).iter()
}

function iter_iters<T>(
  lists: baml.iter.Iterator<Item = T[]>,
) -> baml.iter.Iterator<Item = baml.iter.Iterator<Item = T>> {
  lists.map((xs: T[]) -> baml.iter.Iterator<Item = T> { xs.iter() })
}

function list_size_hint(length: int) -> (bigint, bigint?) {
  (root.to_bigint(length), root.to_bigint(length))
}

function split_first<T>(xs: T[]) -> (T, T[])? {
  if (xs.length() == 0) {
    return null;
  }
  (xs[0], xs.slice(1, xs.length()))
}

function split_last<T>(xs: T[]) -> (T, T[])? {
  let last = xs.length() - 1;
  if (last < 0) {
    return null;
  }
  (xs[last], xs.slice(0, last))
}

// The name of the `FpCategory` of `x`, whose type has no normal number between
// 0 and `least`.
function float_category(x: float, least: float) -> string {
  if (x.is_nan()) {
    "Nan"
  } else if (x.is_infinite()) {
    "Infinite"
  } else if (x == 0.0) {
    "Zero"
  } else if (x > 0.0 - least && x < least) {
    "Subnormal"
  } else {
    "Normal"
  }
}

function lists_equal<A, B>(a: A[], b: B[], equal: (A, B) -> bool) -> bool {
  if (a.length() != b.length()) {
    return false;
  }
  let i = 0;
  while (i < a.length() && equal(a[i], b[i])) {
    i += 1;
  }
  i == a.length()
}

/// `{:?}` of an `io::Error`. One made from another error shows that as its
/// message, the only part of it that is kept.
function debug_io(e: IoError) -> string {
  let code = e.code;
  if (code == null) {
    return match (e.message) {
      // std's own.
      "failed to fill whole buffer"
      | "failed to write whole buffer"
      | "stream did not contain valid UTF-8" => {
        `Error { kind: ${e.kind}, message: ${debug_str(e.message)} }`
      },
      _ => `Custom { kind: ${e.kind}, error: ${debug_str(e.message)} }`,
    };
  }
  let message = str_strip_suffix(e.message, ` (os error ${code})`) ?? e.message;
  `Os { code: ${code}, kind: ${e.kind}, message: ${debug_str(message)} }`
}

function debug_option<T>(x: T?, show: (T) -> string) -> string {
  match (x) {
    null => "None",
    let v: T => `Some(${show(v)})`,
  }
}

function debug_result<T, E>(x: root.Ok<T> | root.Err<E>, ok: (T) -> string, err: (E) -> string) -> string {
  match (x) {
    let x: root.Ok<T> => `Ok(${ok(x.value)})`,
    let x: root.Err<E> => `Err(${err(x.error)})`,
  }
}

function debug_list<T>(xs: T[], show: (T) -> string) -> string {
  `[${xs.map(show).join(", ")}]`
}

/// What Rust's `{:?}` prints for a string.
function debug_str(s: string) -> string {
  let parts = s.chars().map((c) -> { if (c == "\"") { "\\\"" } else { escape_debug(c, false) } });
  // Only the first character has none before it to combine with.
  if (parts) {
    let first = s.chars()[0];
    if (first != "\"") {
      parts[0] = escape_debug(first, true);
    }
  }
  `"${parts.join("")}"`
}

/// What Rust's `{:?}` prints for a character.
function debug_char(c: string) -> string {
  `'${if (c == "'") { "\\'" } else { escape_debug(c, true) }}'`
}

/// `char::escape_unicode`.
function char_escape_unicode(c: string) -> string {
  `\\u{${int_hex(c.to_code_points()[0], false, false)}}`
}

/// `char::escape_default`.
function char_escape_default(c: string) -> string {
  match (c) {
    "\t" => "\\t",
    "\r" => "\\r",
    "\n" => "\\n",
    "\\" => "\\\\",
    "'" => "\\'",
    "\"" => "\\\"",
    _ => {
      let code = c.to_code_points()[0];
      if (code >= 32 && code < 127) { c } else { char_escape_unicode(c) }
    },
  }
}

/// `str::escape_default`.
function str_escape_default(s: string) -> string {
  s.chars().map((c) -> { char_escape_default(c) }).join("")
}

/// `char::escape_debug`.
function char_escape_debug(c: string) -> string {
  if (c == "'" || c == "\"") { `\\${c}` } else { escape_debug(c, true) }
}

/// Characters `{:?}` escapes because they combine with the one before.
const COMBINING = baml.regex.new("\\p{Grapheme_Extend}");

/// Characters `{:?}` escapes because they show as nothing: controls, such as
/// U+200B, private and unassigned ones, and spaces other than " ".
const UNPRINTABLE = baml.regex.new("[\\p{Other}\\p{Separator}--\\x20]");

/// A character as `{:?}` prints it between quotes, other than a quote. One that
/// combines with the character before it is escaped if it is `alone`.
function escape_debug(c: string, alone: bool) -> string {
  match (c) {
    "\\" => "\\\\",
    "\n" => "\\n",
    "\r" => "\\r",
    "\t" => "\\t",
    _ => {
      let code = c.to_code_points()[0];
      if (code == 0) {
        "\\0"
      } else if (code >= 32 && code < 127) {
        c
      } else if (UNPRINTABLE.has_match(c) || (alone && COMBINING.has_match(c))) {
        `\\u{${int_hex(code, false, false)}}`
      } else {
        c
      }
    },
  }
}

/// `n`, which is not negative, in hexadecimal, after `0x` if `prefixed`.
function int_hex(n: int | bigint, upper: bool, prefixed: bool) -> string {
  let digits: string = if (upper) { "0123456789ABCDEF" } else { "0123456789abcdef" };
  let digits = digits.chars();
  let rest = 0n + n;
  let out = digits[root.to_int(rest % 16n)];
  while (rest >= 16n) {
    rest = rest / 16n;
    out = `${digits[root.to_int(rest % 16n)]}${out}`;
  }
  if (prefixed) { `0x${out}` } else { out }
}

/// `{}` of an `f64`: the fewest digits that read back as it, with no exponent.
function float_text(x: float) -> string {
  if (x.is_infinite()) {
    return if (x > 0.0) { "inf" } else { "-inf" };
  }
  let text = `${x}`;
  str_strip_suffix(text, ".0") ?? text
}

/// `{:.digits}` of a float: its exact value, rounded half to even.
function float_fixed(x: float, digits: int) -> string {
  if (x.is_nan()) {
    return "NaN";
  }
  let sign = if (x < 0.0 || 1.0 / x < 0.0) { "-" } else { "" };
  if (x.is_infinite()) {
    return `${sign}inf`;
  }
  let whole = x.abs();
  let (let up, let down) = (1n, 1n);
  while (whole >= 9007199254740992.0) {
    whole = whole / 2.0;
    up *= 2n;
  }
  while (whole.fract() != 0.0) {
    whole = whole * 2.0;
    down *= 2n;
  }
  let n = float_to_big(whole, 64, false) * up * 10n.pow(root.to_bigint(digits));
  let (let shown, let rest) = (n / down, n % down * 2n);
  if (rest > down || (rest == down && shown % 2n == 1n)) {
    shown += 1n;
  }
  let text = pad(shown.to_string(), digits + 1, "0", "right").chars();
  let point = text.length() - digits;
  let tail = text.slice(point, text.length()).join("");
  `${sign}${text.slice(0, point).join("")}${if (digits > 0) { `.${tail}` } else { "" }}`
}

/// `{:.most}` of text: its first characters.
function str_first(s: string | bool, most: int) -> string {
  s.to_string().chars().slice(0, most).join("")
}

/// `{:width}` with a fill character and an alignment.
function pad<T>(x: T, width: int, fill: string, align: "left" | "right" | "center") -> string {
  let text = x.to_string();
  let missing = width - text.chars().length();
  if (missing <= 0) {
    return text;
  }
  let before = match (align) {
    "left" => 0,
    "right" => missing,
    "center" => missing / 2,
  };
  `${fill.repeat(before)}${text}${fill.repeat(missing - before)}`
}

/// `{:0width}` of a number: zeros go after its sign or prefix.
function pad_zeros<T>(x: T, width: int) -> string {
  let text = x.to_string();
  let sign = if (text.starts_with("-0x")) {
    3
  } else if (text.starts_with("0x")) {
    2
  } else if (text.starts_with("-")) {
    1
  } else {
    0
  };
  let digits = text.slice(sign, text.length());
  `${text.slice(0, sign)}${pad(digits, width - sign, "0", "right")}`
}

/// `Duration::as_secs_f64`.
function duration_secs(d: baml.time.Duration) -> float {
  let nanos = d.to_nanoseconds();
  big_to_float(nanos / 1000000000n) + big_to_float(nanos % 1000000000n) / 1000000000.0
}

/// What is left of `d` after whole seconds, in units of `unit` nanoseconds.
function duration_subsec(d: baml.time.Duration, unit: bigint) -> int {
  root.to_int(d.to_nanoseconds() % 1000000000n / unit)
}

/// `xs[start..end]`.
function list_slice<T>(xs: T[], start: int, end: int) -> T[] throws never {
  if (start < 0 || start > end || end > xs.length()) {
    baml.sys.panic(`range ${start}..${end} out of range for slice of length ${xs.length()}`);
  }
  xs.slice(start, end)
}

/// `xs[start..]`.
function list_slice_from<T>(xs: T[], start: int) -> T[] throws never {
  list_slice<T>(xs, start, xs.length())
}

/// `xs.drain(start..end)`: takes the items out of `xs`.
function list_drain<T>(xs: T[], start: int, end: int) -> T[] throws never {
  let items = list_slice<T>(xs, start, end);
  xs.splice(start, end - start, []) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("the range is in the list"),
  };
  items
}

/// `xs.splice(start..end, items)`: gives what `items` replace.
function list_splice<T>(xs: T[], start: int, end: int, items: T[]) -> T[] throws never {
  let replaced = list_slice<T>(xs, start, end);
  xs.splice(start, end - start, items) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("the range is in the list"),
  };
  replaced
}

/// `xs.drain(start..)`.
function list_drain_from<T>(xs: T[], start: int) -> T[] throws never {
  list_drain<T>(xs, start, xs.length())
}

/// `xs.get(start..end)`.
function list_get<T>(xs: T[], start: bigint, end: bigint) -> T[]? {
  if (start > end || end > root.to_bigint(xs.length())) {
    return null;
  }
  xs.slice(root.to_int(start), root.to_int(end))
}

/// `s.get(start..end)`.
function str_get(s: string, start: bigint, end: bigint) -> string? {
  let bytes = list_get(s.to_utf8().to_array(), start, end);
  if (bytes == null) {
    return null;
  }
  baml.String.from_utf8(baml.Uint8Array.from_array(bytes)) catch (e) {
    baml.errors.InvalidArgument => null,
  }
}

/// Makes `to` hold the items of `from`.
function list_set<T>(to: T[], from: T[]) -> void throws never {
  to.splice(0, to.length(), from) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("the range is in the list"),
  };
}

/// `to.extend(more)`.
function list_append<T>(to: T[], more: T[]) -> void throws never {
  to.splice(to.length(), 0, more) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("the range is in the list"),
  };
}

/// `dst.copy_from_slice(src)`: overwrites `dst` in place.
function copy_into<T>(dst: T[], src: T[]) -> void {
  if (dst.length() != src.length()) {
    baml.sys.panic("copy_from_slice: source slice length does not match destination slice length");
  }
  let i = 0;
  while (i < src.length()) {
    dst[i] = src[i];
    i += 1;
  }
}

function str_from_utf8(bytes: int[]) -> root.Ok<string> | root.Err<Utf8Error> {
  root.Ok { value: baml.String.from_utf8(baml.Uint8Array.from_array(bytes)) } catch (e) {
    baml.errors.InvalidArgument => root.Err { error: utf8_error(bytes, 0) },
  }
}

/// `String::from_utf8`.
function string_from_utf8(bytes: int[]) -> root.Ok<string> | root.Err<FromUtf8Error> {
  match (str_from_utf8(bytes)) {
    let text: root.Ok<string> => text,
    let e: root.Err<Utf8Error> => root.Err {
      error: FromUtf8Error { bytes: bytes, error: e.error },
    },
  }
}

/// `from_utf8_unchecked`, whose caller has to know that `bytes` are text.
function str_from_utf8_unchecked(bytes: int[]) -> string {
  baml.String.from_utf8(baml.Uint8Array.from_array(bytes)) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic("the bytes are not UTF-8"),
  }
}

/// How many bytes the character that starts with the byte `lead` has, and the
/// least and greatest second byte it can have.
function utf8_sequence(lead: int) -> (int, int, int)? {
  match (lead) {
    let b if b < 128 => (1, 0, 0),
    let b if b >= 194 && b <= 223 => (2, 128, 191),
    224 => (3, 160, 191),
    237 => (3, 128, 159),
    let b if b >= 225 && b <= 239 => (3, 128, 191),
    240 => (4, 144, 191),
    let b if b >= 241 && b <= 243 => (4, 128, 191),
    244 => (4, 128, 143),
    _ => null,
  }
}

/// The first thing in `bytes` from `start` on that is not UTF-8, as Rust
/// reports it; `valid_up_to` is the length of `bytes` when there is none.
function utf8_error(bytes: int[], start: int) -> Utf8Error {
  let at = start;
  while (at < bytes.length()) {
    let (let width, let low, let high) = utf8_sequence(bytes[at]) ?? return Utf8Error {
      valid_up_to: root.to_bigint(at),
      error_len: 1n,
    };
    for (let i in baml.Array.generate(width - 1, (i) -> { i + 1 })) {
      let next = bytes.at(at + i);
      let fits = match (next) {
        null => false,
        let b => if (i == 1) { b >= low && b <= high } else { b >= 128 && b <= 191 },
      };
      if (!fits) {
        return Utf8Error {
          valid_up_to: root.to_bigint(at),
          error_len: if (next == null) { null } else { root.to_bigint(i) },
        };
      }
    }
    at += width;
  }
  Utf8Error { valid_up_to: root.to_bigint(at), error_len: null }
}

/// `[u8]::utf8_chunks`.
function utf8_chunks(bytes: int[]) -> Utf8Chunk[] {
  let out: Utf8Chunk[] = [];
  let at = 0;
  while (at < bytes.length()) {
    let error = utf8_error(bytes, at);
    let valid = root.to_int(error.valid_up_to);
    let end = match (error.error_len) {
      null => bytes.length(),
      let n => valid + root.to_int(n),
    };
    out.push(Utf8Chunk {
      valid: str_from_utf8_unchecked(bytes.slice(at, valid)),
      invalid: bytes.slice(valid, end),
    });
    at = end;
  }
  out
}

/// `String::from_utf8_lossy`.
function str_from_utf8_lossy(bytes: int[]) -> string {
  match (str_from_utf8(bytes)) {
    let o: root.Ok<string> => o.value,
    root.Err<Utf8Error> => utf8_chunks(bytes)
      .map((c) -> { if (c.invalid) { `${c.valid}\u{FFFD}` } else { c.valid } })
      .join(""),
  }
}

/// `[T]::starts_with`.
function list_starts_with<T>(xs: T[], prefix: T[]) -> bool {
  xs.length() >= prefix.length() && xs.slice(0, prefix.length()) == prefix
}

/// `compare_bytes`: how the first `n` bytes of `a` compare with those of `b`,
/// as `memcmp` has it.
function compare_bytes(a: int[], b: int[], n: bigint) -> int {
  let count = root.to_int(n);
  let i = 0;
  while (i < count) {
    if (a[i] != b[i]) {
      return if (a[i] < b[i]) { -1 } else { 1 };
    }
    i += 1;
  }
  0
}

/// `[T]::ends_with`.
function list_ends_with<T>(xs: T[], suffix: T[]) -> bool {
  xs.length() >= suffix.length()
    && xs.slice(xs.length() - suffix.length(), xs.length()) == suffix
}

/// `[T]::strip_prefix`.
function list_strip_prefix<T>(xs: T[], prefix: T[]) -> T[]? {
  if (list_starts_with(xs, prefix)) { xs.slice(prefix.length(), xs.length()) } else { null }
}

/// `[T]::strip_suffix`.
function list_strip_suffix<T>(xs: T[], suffix: T[]) -> T[]? {
  if (list_ends_with(xs, suffix)) { xs.slice(0, xs.length() - suffix.length()) } else { null }
}

/// `[T]::split_at`.
function list_split_at<T>(xs: T[], at: int) -> (T[], T[]) throws never {
  (list_slice<T>(xs, 0, at), list_slice_from<T>(xs, at))
}

/// `[T]::binary_search_by`, with the choice Rust makes among equal items.
function list_binary_search_by<T>(xs: T[], cmp: (T) -> baml.ops.Ordering) -> root.Ok<bigint> | root.Err<bigint> {
  let size = xs.length();
  if (size == 0) {
    return root.Err { error: 0n };
  }
  let base = 0;
  while (size > 1) {
    let half = size / 2;
    if (cmp(xs[base + half]) != baml.ops.Ordering.Greater) {
      base += half;
    }
    size -= half;
  }
  match (cmp(xs[base])) {
    baml.ops.Ordering.Equal => root.Ok { value: root.to_bigint(base) },
    baml.ops.Ordering.Less => root.Err { error: root.to_bigint(base + 1) },
    baml.ops.Ordering.Greater => root.Err { error: root.to_bigint(base) },
  }
}

function list_binary_search_by_key<T, K extends baml.ops.Compare>(xs: T[], key: K, of: (T) -> K) -> root.Ok<bigint> | root.Err<bigint> {
  list_binary_search_by(xs, (x) -> { of(x).cmp(key) })
}

/// `enumerate` on an iterator that is no list.
function iter_enumerate<T>(it: baml.iter.Iterator<Item = T>) -> baml.iter.Iterator<Item = (bigint, T)> {
  let n = 0n;
  it.map((x: T) -> (bigint, T) {
    n += 1n;
    (n - 1n, x)
  })
}

/// What `peek` gives, as an `Option`.
function or_null<T>(x: T | baml.iter.Done) -> T? {
  match (x) {
    baml.iter.Done => null,
    let x: T => x,
  }
}

/// `str::char_indices`.
function str_char_indices(s: string) -> (bigint, string)[] {
  let at = 0n;
  s.chars().map((c) -> {
    let start = at;
    at += root.to_bigint(c.byte_length());
    (start, c)
  })
}

/// `str::split_terminator`.
/// `str::split_at`, which panics within a character.
function str_split_at(s: string, at: bigint) -> (string, string) {
  let end = root.to_bigint(s.byte_length());
  (str_slice(s, 0n, at), str_slice(s, at, end))
}

/// What `String::insert` makes of `s`.
function str_inserted(s: string, at: bigint, more: string) -> string {
  let (let before, let after) = str_split_at(s, at);
  `${before}${more}${after}`
}

/// What `String::truncate` leaves.
function str_truncated(s: string, length: bigint) -> string {
  if (length >= root.to_bigint(s.byte_length())) { s } else { str_slice(s, 0n, length) }
}

function str_match_indices(s: string, what: string) -> (bigint, string)[] {
  let found: (bigint, string)[] = [];
  let at = 0n;
  let rest = s;
  while let skipped: bigint = str_find(rest, what) {
    found.push((at + skipped, what));
    // An empty pattern is found before each character and at the end.
    let step = if (what) { root.to_bigint(what.byte_length()) } else { root.to_bigint((rest.chars().at(0) ?? break).byte_length()) };
    at += skipped + step;
    rest = str_slice(rest, skipped + step, root.to_bigint(rest.byte_length()));
  }
  found
}

function str_split_terminator(s: string, by: string) -> string[] {
  let parts = str_split(s, by);
  if (parts.at(-1) == "") {
    parts.pop();
  }
  parts
}

function map_new<K, V>() -> map<K, V> {
  {}
}

/// The clone of `r`, whose parts `value` and `error` clone.
function result_cloned<T, E>(r: root.Ok<T> | root.Err<E>, value: (T) -> T, error: (E) -> E) -> root.Ok<T> | root.Err<E> {
  match (r) {
    let ok: root.Ok<T> => root.Ok { value: value(ok.value) },
    let e: root.Err<E> => root.Err { error: error(e.error) },
  }
}

/// The variants of `ops::Bound`.
class Included<T> {
  value: T,
}

class Excluded<T> {
  value: T,
}

class Unbounded {}

/// The variants of `ops::ControlFlow`.
class Continue<T> {
  value: T,
}

class Break<T> {
  value: T,
}

function flow_is_break<B, C>(flow: Continue<C> | Break<B>) -> bool {
  flow is Break<B>
}

function flow_is_continue<B, C>(flow: Continue<C> | Break<B>) -> bool {
  flow is Continue<C>
}

/// What a `?` goes on with, or the whole of what it returns.
function flow_branch<B, C>(flow: Continue<C> | Break<B>) -> Continue<C> | Break<Break<B>> {
  match (flow) {
    let c: Continue<C> => c,
    let b: Break<B> => Break { value: b },
  }
}

/// `start..end`, which Rust code reads, mutates and iterates. One of `int`s
/// or of `bigint`s is a class without parameters, which a binding can take
/// and give by value.
class Range {
  start: int,
  end: int,
}

class BigRange {
  start: bigint,
  end: bigint,
}

class RangeOf<T> {
  start: T,
  end: T,
}

/// `Iterator::next` on an `int` range: the next value, consumed from the front.
function int_range_next(r: Range) -> int? {
  if (r.start >= r.end) {
    return null;
  }
  r.start += 1;
  r.start - 1
}

function big_range_next(r: BigRange) -> bigint? {
  if (r.start >= r.end) {
    return null;
  }
  r.start += 1n;
  r.start - 1n
}

/// The end of a range whose last character is `c`: text right after `c`, and
/// before any other character, in the order of strings.
function char_end(c: string) -> string {
  `${c}\u{0}`
}

/// The last character of a range with the end `char_end` gives.
function char_last(end: string) -> string {
  end.chars()[0]
}

/// The characters of a range with the end `char_end` gives, or whose end is a
/// character that is not in it.
function char_range_list(start: string, end: string) -> string[] {
  let stop = end.to_code_points()[0];
  let last = if (end.chars().length() > 1) { stop + 1 } else { stop };
  root.rstd.range_list(start.to_code_points()[0], last)
    .filter((n) -> { n < 55296 || n > 57343 })
    .map(char_from)
}

/// `n as char`: callers only cast values Rust already knows are scalar values.
function char_from(n: int) -> string {
  baml.String.from_code_points([n]) catch (e) {
    baml.errors.InvalidArgument => baml.sys.panic(`not a char: ${n}`),
  }
}

/// `n as f64` for a 64- or 128-bit integer, exact up to float precision.
function big_to_float(n: bigint) -> float {
  if (n < 0n) {
    return 0.0 - big_to_float(0n - n);
  }
  let out = 0.0;
  let scale = 1.0;
  let rest = n;
  while (rest > 0n) {
    out = out + root.to_int(rest % 65536n) * scale;
    scale = scale * 65536.0;
    rest = rest / 65536n;
  }
  out
}

/// `x as iN`/`x as uN`: truncates toward zero and saturates at the type's
/// bounds; NaN becomes 0.
function float_to_int(x: float, bits: int, signed: bool) -> int {
  let (let lo, let hi) = int_range(bits, signed);
  if (x.is_nan()) {
    return 0;
  }
  if (x <= lo * 1.0) {
    return lo;
  }
  if (x >= hi * 1.0) {
    return hi;
  }
  x.itrunc() catch (e) {
    baml.errors.InvalidArgument => 0,
  }
}

function float_to_big(x: float, bits: int, signed: bool) -> bigint {
  let (let lo, let hi) = big_range(bits, signed);
  if (x.is_nan()) {
    return 0n;
  }
  if (x <= big_to_float(lo)) {
    return lo;
  }
  if (x >= big_to_float(hi)) {
    return hi;
  }
  let whole = x.trunc();
  let out = 0n;
  let scale = 1n;
  let rest = if (whole < 0.0) { 0.0 - whole } else { whole };
  while (rest >= 1.0) {
    let digit = (rest - (rest / 65536.0).trunc() * 65536.0).itrunc() catch (e) {
      baml.errors.InvalidArgument => 0,
    };
    out = out + root.to_bigint(digit) * scale;
    scale = scale * 65536n;
    rest = (rest / 65536.0).trunc();
  }
  if (whole < 0.0) { 0n - out } else { out }
}

/// An iterator over what `advance` gives for `source`, until it gives `null`.
class Pull<S, T> {
  source: S,
  advance: (S) -> T? throws never,

  implements baml.iter.Iterable {
    type Item = T
    function iter(self) -> baml.iter.Iterator<Item = T> {
      self
    }
  }

  implements baml.iter.Iterator {
    type Item = T
    function next(self) -> T | baml.iter.Done {
      match ((self.advance)(self.source)) {
        null => baml.iter.Done {},
        let x: T => x,
      }
    }
  }
}

/// `iter::repeat`.
function iter_repeat<T>(x: T) -> baml.iter.Iterator<Item = T> {
  pull<T, T>(x, (x: T) -> T? { x })
}

function pull<S, T>(source: S, advance: (S) -> T? throws never) -> baml.iter.Iterator<Item = T> {
  Pull<S, T> { source: source, advance: advance }
}

/// [`pull`] for items that can be `null` themselves.
function pull_some<S, T>(
  source: S,
  advance: (S) -> root.Some<T>? throws never,
) -> baml.iter.Iterator<Item = T> {
  PullSome<S, T> { source: source, advance: advance }
}

class PullSome<S, T> {
  source: S,
  advance: (S) -> root.Some<T>? throws never,

  implements baml.iter.Iterable {
    type Item = T
    function iter(self) -> baml.iter.Iterator<Item = T> {
      self
    }
  }

  implements baml.iter.Iterator {
    type Item = T
    function next(self) -> T | baml.iter.Done {
      match ((self.advance)(self.source)) {
        null => baml.iter.Done {},
        let x: root.Some<T> => x.value,
      }
    }
  }
}

/// A `Box<dyn Trait>` of something that does more than free memory when it is
/// dropped.
class Owner<T> {
  value T
  drop_value () -> void throws never

  function close(self) -> void {
    (self.drop_value)();
  }
}

/// `value` as a `T`, with what dropping it does.
function owner<T, S>(value: S, cast: (S) -> T throws never, drop: (S) -> void throws never) -> Owner<T> {
  Owner<T> { value: cast(value), drop_value: () -> { drop(value); } }
}

/// What each call of `f` gives, until it gives `null`.
function generated<T>(f: () -> T? throws never) -> baml.iter.Iterator<Item = T> {
  pull<null, T>(null, (_) -> { f() })
}

/// An iterator over a list, lent: what it gives leaves the list.
function shifted<T>(xs: T[]) -> baml.iter.Iterator<Item = T> {
  pull<T[], T>(xs, (xs) -> { xs.shift() })
}

function list_cycle<T>(xs: T[]) -> baml.iter.Iterator<Item = T> {
  let at = -1;
  generated<T>(() -> {
    at = if (at + 1 == xs.length()) { 0 } else { at + 1 };
    xs.at(at)
  })
}

function list_find_map<T, U>(xs: T[], f: (T) -> U?) -> U? {
  for (let x in xs) {
    let found = f(x);
    if (found != null) {
      return found;
    }
  }
  null
}

function iter_position<T>(it: baml.iter.Iterator<Item = T>, f: (T) -> bool) -> bigint? {
  let at = 0n;
  for (let x in it) {
    if (f(x)) {
      return at;
    }
    at = at + 1n;
  }
  null
}

function iter_try_for_each<T, E>(it: baml.iter.Iterator<Item = T>, f: (T) -> root.Ok<null> | root.Err<E>) -> root.Ok<null> | root.Err<E> {
  for (let x in it) {
    if let e: root.Err<E> = f(x) {
      return e;
    }
  }
  root.Ok { value: null }
}

function iter_last<T>(it: baml.iter.Iterator<Item = T>) -> T? {
  let last: T? = null;
  for (let x in it) {
    last = x;
  }
  last
}

function next_or_null<T>(it: baml.iter.Iterator<Item = T>) -> T? {
  match (it.next()) {
    baml.iter.Done => null,
    let x: T => x,
  }
}

function collect_results<T, E>(
  it: baml.iter.Iterator<Item = root.Ok<T> | root.Err<E>>,
) -> root.Ok<T[]> | root.Err<E> {
  let found: T[] = [];
  for (let r in it) {
    match (r) {
      let ok: root.Ok<T> => { found.push(ok.value); },
      let e: root.Err<E> => { return e; },
    }
  }
  root.Ok<T[]> { value: found }
}

function collect_options<T>(it: baml.iter.Iterator<Item = T?>) -> T[]? {
  let found: T[] = [];
  for (let x in it) {
    match (x) {
      null => { return null; },
      let x: T => { found.push(x); },
    }
  }
  found
}

function result_transpose<T, E>(r: root.Ok<T?> | root.Err<E>) -> (root.Ok<T> | root.Err<E>)? {
  match (r) {
    let e: root.Err<E> => e,
    let ok: root.Ok<T?> => match (ok.value) {
      null => null,
      let x: T => root.Ok<T> { value: x },
    },
  }
}

function option_transpose<T, E>(x: (root.Ok<T> | root.Err<E>)?) -> root.Ok<T?> | root.Err<E> {
  match (x) {
    null => root.Ok<T?> { value: null },
    let e: root.Err<E> => e,
    let ok: root.Ok<T> => root.Ok<T?> { value: ok.value },
  }
}

/// An `Option<Result<T, E>>` from a function that returns its `T` or `null`
/// and throws its `E`.
function transposed<T, E>(f: () -> T? throws E) -> (root.Ok<T> | root.Err<E>)? {
  match (f()) {
    null => null,
    let x: T => root.Ok { value: x },
  } catch (e) {
    let error: E => root.Err { error: error },
  }
}

/// The `Result` of a `rust function` that returns its error and its value
/// apart, each `null` when there is the other.
function settled<T, E>(error: E?, value: T?) -> root.Ok<T> | root.Err<E> {
  match (error) {
    let e: E => root.Err { error: e },
    null => match (value) {
      let x: T => root.Ok { value: x },
      null => baml.sys.panic("neither a value nor an error"),
    },
  }
}

/// The same for an `Option<Result>`, which is `None` when there is neither.
function settled_option<T, E>(error: E?, value: T?) -> (root.Ok<T> | root.Err<E>)? {
  match (error) {
    let e: E => root.Err { error: e },
    null => match (value) {
      let x: T => root.Ok { value: x },
      null => null,
    },
  }
}

/// The same when the value can itself be `null`.
function settled_nullable<T, E>(error: E?, value: T) -> root.Ok<T> | root.Err<E> {
  match (error) {
    let e: E => root.Err { error: e },
    null => root.Ok { value: value },
  }
}

function settled_unit<E>(error: E?) -> root.Ok<null> | root.Err<E> {
  match (error) {
    let e: E => root.Err { error: e },
    null => root.Ok { value: null },
  }
}

function ordering_then(o: baml.ops.Ordering, next: () -> baml.ops.Ordering throws never) -> baml.ops.Ordering {
  if (o == baml.ops.Ordering.Equal) { next() } else { o }
}

function ordering_reverse(o: baml.ops.Ordering) -> baml.ops.Ordering {
  match (o) {
    baml.ops.Ordering.Less => baml.ops.Ordering.Greater,
    baml.ops.Ordering.Equal => baml.ops.Ordering.Equal,
    baml.ops.Ordering.Greater => baml.ops.Ordering.Less,
  }
}

/// `Path::ancestors`.
function path_ancestors(path: string) -> string[] {
  let all = [path];
  while let parent: string = baml.path.parent(all[all.length() - 1]) {
    all.push(parent);
  }
  all
}

/// The components a Unix path compares by: a leading `/` and a leading `.`
/// count, other empty and `.` segments don't.
function path_components(path: string) -> string[] {
  let segments = path.split("/").filter((s) -> { s != "" && s != "." });
  if (path.starts_with("/")) {
    ["/", ...segments]
  } else if (path == "." || path.starts_with("./")) {
    [".", ...segments]
  } else {
    segments
  }
}

function path_eq(a: string, b: string) -> bool {
  path_components(a) == path_components(b)
}

function path_starts_with(path: string, base: string) -> bool {
  let start = path_components(base);
  path_components(path).slice(0, start.length()) == start
}

function path_ends_with(path: string, child: string) -> bool {
  let all = path_components(path);
  let end = path_components(child);
  let skipped = all.length() - end.length();
  skipped >= 0 && all.slice(skipped, all.length()) == end
}

/// `Path::file_name`: the last component, unless it is `/`, `.` or `..`.
function path_file_name(path: string) -> string? {
  match (path_components(path).at(-1)) {
    null | "/" | "." | ".." => null,
    let name: string => name,
  }
}

/// `Path::extension`: what follows the last `.` of the file name, unless the
/// name starts with it.
function path_extension(path: string) -> string? {
  let name = path_file_name(path) ?? return null;
  match (name.last_index_of(".")) {
    null | 0 => null,
    let at: int => name.slice(at + 1, name.length()),
  }
}

/// `Path::with_extension`
function path_with_extension(path: string, extension: string) -> string {
  let name = path_file_name(path) ?? return path;
  let old = path_extension(path);
  let stem = if (old == null) { name } else { name.slice(0, name.length() - old.length() - 1) };
  let new = if (extension == "") { stem } else { stem + "." + extension };
  match (baml.path.parent(path)) {
    null | "" => new,
    let parent: string => baml.path.join([parent, new]),
  }
}

/// `Path::strip_prefix`: the rest of `path` as it is written, without the
/// separators and `.` segments around it.
function path_strip_prefix(path: string, base: string) -> root.Ok<string> | root.Err<StripPrefixError> {
  if (!path_starts_with(path, base)) {
    return root.Err { error: StripPrefixError {} };
  }
  let empty = (segment: string) -> bool { segment == "" || segment == "." };
  let segments = path.split("/");
  let skipped = path_components(base).length();
  let start = 0;
  // A leading `/` or `.` is the first segment, and the first component.
  if (skipped > 0) {
    start = 1;
    skipped -= 1;
  }
  while (skipped > 0) {
    if (!empty(segments[start])) {
      skipped -= 1;
    }
    start += 1;
  }
  let first = start;
  if (start > 0) {
    while (first < segments.length() && empty(segments[first])) {
      first += 1;
    }
  }
  let end = segments.length();
  // The first segment of a whole path is a component even when it is empty.
  let least = if (start > 0) { first } else { 1 };
  while (end > least && empty(segments[end - 1])) {
    end -= 1;
  }
  let rest = segments.slice(first, end).join("/");
  root.Ok { value: if (rest == "" && start == 0 && path != "") { "/" } else { rest } }
}

/// What is at `path`, or null when the system can't say.
function path_metadata(path: string) -> baml.fs.Metadata? {
  baml.fs.metadata(path) catch (e) {
    baml.errors.Io => null,
  }
}

function path_exists(path: string) -> bool {
  path_metadata(path) != null
}

function path_is_file(path: string) -> bool {
  path_metadata(path)?.is_file ?? false
}

function path_is_dir(path: string) -> bool {
  path_metadata(path)?.is_dir ?? false
}

/// `env::var_os`. BAML can't hold a value that isn't UTF-8.
function env_var_os(name: string) -> string? {
  baml.env.get(name) catch (e) {
    let e: baml.errors.ParseError => baml.sys.panic(e.message),
    let e: baml.errors.Io => baml.sys.panic(e.message),
  }
}

/// `char::encode_utf8`, which gives what it writes to `buffer`.
function char_encode_utf8(c: string, buffer: int[]) -> string {
  let i = 0;
  for (let b in c.to_utf8().to_array()) {
    buffer[i] = b;
    i += 1;
  }
  c
}

/// `env::home_dir`.
function env_home_dir() -> string? {
  baml.sys.home_dir() catch (e) {
    let e: baml.errors.Io => baml.sys.panic(e.message),
  }
}

/// `env::split_paths`, where `:` separates paths, which may be empty.
function env_split_paths(paths: string) -> string[] {
  paths.split(":")
}

/// `Instant::duration_since`, which is zero for a later `earlier`.
function duration_since(later: baml.time.Instant, earlier: baml.time.Instant) -> baml.time.Duration {
  if (later < earlier) {
    baml.time.Duration.from_nanoseconds(0)
  } else {
    later - earlier
  }
}

/// `Path::cmp`: component by component, a root first, then a leading `.`,
/// then `..`, then names.
function path_cmp(a: string, b: string) -> baml.ops.Ordering {
  let rank = (c: string) -> int {
    match (c) {
      "/" => 0,
      "." => 1,
      ".." => 2,
      _ => 3,
    }
  };
  let xs = path_components(a);
  let ys = path_components(b);
  for (let (let i, let x) in xs.enumerate()) {
    let y = ys.at(i);
    if (y == null) {
      return baml.ops.Ordering.Greater;
    }
    let order = if (rank(x) == rank(y)) { x.cmp(y) } else { rank(x).cmp(rank(y)) };
    if (order != baml.ops.Ordering.Equal) {
      return order;
    }
  }
  xs.length().cmp(ys.length())
}

/// `OsStr::to_str` and `OsString::into_string`: BAML holds paths as text, so
/// they never fail, but their callers test for it.
function path_to_str(path: string) -> string? {
  path
}

function path_into_string(path: string) -> root.Ok<string> | root.Err<string> {
  root.Ok { value: path }
}

// Gives `to` the items of `from`, in place.
function write_back<T>(to: T[], from: T[]) -> void {
  to.clear();
  for (let x in from) {
    to.push(x);
  }
}

/// `Vec::dedup_by`: `same` is given each item and the one kept last.
function deduped_by<T>(xs: T[], same: (T, T) -> bool) -> T[] {
  let out: T[] = [];
  for (let x in xs) {
    if (out.length() == 0 || !same(x, out[out.length() - 1])) {
      out.push(x);
    }
  }
  out
}

function deduped<T>(xs: T[]) -> T[] {
  deduped_by<T>(xs, (a, b) -> { a == b })
}

function deduped_by_key<T, K>(xs: T[], key: (T) -> K) -> T[] {
  deduped_by<T>(xs, (a, b) -> { key(a) == key(b) })
}

function set_union<K>(a: map<K, bool>, b: map<K, bool>) -> K[] {
  [...a.keys().collect(), ...b.keys().collect().filter((k) -> { !a.has(k) })]
}

function set_intersection<K>(a: map<K, bool>, b: map<K, bool>) -> K[] {
  a.keys().collect().filter((k) -> { b.has(k) })
}

function set_difference<K>(a: map<K, bool>, b: map<K, bool>) -> K[] {
  a.keys().collect().filter((k) -> { !b.has(k) })
}

function set_symmetric_difference<K>(a: map<K, bool>, b: map<K, bool>) -> K[] {
  [...set_difference<K>(a, b), ...set_difference<K>(b, a)]
}

function set_is_subset<K>(a: map<K, bool>, b: map<K, bool>) -> bool {
  set_difference<K>(a, b).length() == 0
}

function set_is_superset<K>(a: map<K, bool>, b: map<K, bool>) -> bool {
  set_is_subset<K>(b, a)
}

function set_is_disjoint<K>(a: map<K, bool>, b: map<K, bool>) -> bool {
  set_intersection<K>(a, b).length() == 0
}

function set_extend<K>(set: map<K, bool>, items: K[]) -> void {
  for (let k in items) {
    set.set(k, true);
  }
}

function set_from<K>(items: K[]) -> map<K, bool> {
  let set: map<K, bool> = {};
  set_extend<K>(set, items);
  set
}

function map_extend<K, V>(m: map<K, V>, entries: (K, V)[]) -> void {
  for (let entry in entries) {
    m.set(entry.0, entry.1);
  }
}

function map_from<K, V>(entries: (K, V)[]) -> map<K, V> {
  let m: map<K, V> = {};
  map_extend<K, V>(m, entries);
  m
}

/// The clone of a map, whose keys and values `key` and `value` clone.
function map_cloned<K, V>(m: map<K, V>, key: (K) -> K, value: (V) -> V) -> map<K, V> {
  map_from<K, V>(m.entries().map((e) -> { (key(e.0), value(e.1)) }).collect())
}

/// `Entry` of a map: the place for `key`, which may be absent.
class Entry<K, V> {
  map: map<K, V>,
  key: K,
}

function entry<K, V>(m: map<K, V>, key: K) -> Entry<K, V> {
  Entry<K, V> { map: m, key: key }
}

function entry_or_insert<K, V>(e: Entry<K, V>, value: V) -> V {
  entry_or_insert_with<K, V>(e, () -> { value })
}

function entry_or_insert_with<K, V>(e: Entry<K, V>, value: () -> V) -> V {
  entry_or_insert_with_key<K, V>(e, (_) -> { value() })
}

function entry_or_insert_with_key<K, V>(e: Entry<K, V>, value: (K) -> V) -> V {
  if (!e.map.has(e.key)) {
    e.map.set(e.key, value(e.key));
  }
  e.map[e.key]
}

function entry_and_modify<K, V>(e: Entry<K, V>, change: (V) -> void) -> Entry<K, V> {
  if (e.map.has(e.key)) {
    change(e.map[e.key]);
  }
  e
}

// `Ord::max` and `Ord::min`, given how `a` compares to `b`.
function later<T>(a: T, b: T, order: baml.ops.Ordering) -> T {
  if (order == baml.ops.Ordering.Greater) { a } else { b }
}

function earlier<T>(a: T, b: T, order: baml.ops.Ordering) -> T {
  if (order == baml.ops.Ordering.Greater) { b } else { a }
}

function ok<T, E>(value: T) -> root.Ok<T> | root.Err<E> {
  root.Ok { value: value }
}

/// A `dyn Read` as a value of a class, which a bounded type parameter needs.
class AnyRead {
  inner: Read,
  implements Read {
    function read(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
      self.inner.read(buf)
    }
  }
}

function any_read(inner: Read) -> AnyRead {
  AnyRead { inner: inner }
}

/// A `dyn Write` as a value of a class.
class AnyWrite {
  inner: Write,
  implements Write {
    function write(self, buf: int[]) -> root.Ok<bigint> | root.Err<IoError> {
      self.inner.write(buf)
    }
    function flush(self) -> root.Ok<null> | root.Err<IoError> {
      self.inner.flush()
    }
  }
}

function any_write(inner: Write) -> AnyWrite {
  AnyWrite { inner: inner }
}
