enum ErrorKind {
    Options,
    Quote,
    FieldCount,
    Encoding,
    Header,
    Decode,
    Encode,
    NotFound,
    TooManyRows,
    Closed,
}

class Error {
    kind: ErrorKind,
    message: string,
    line: int?,
    record: int?,
    field: int?,
    column: string?,
    expected: int?,
    found: int?,
}

class Position {
    byte: int,
    line: int,
    record: int,
}

class ReaderOptions {
    delimiter: string?,
    quote: string?,
    quoting: bool?,
    escape: string?,
    has_header: bool?,
    headers: string[]?,
    comment: string?,
    trim: ("none" | "headers" | "fields" | "all")?,
    skip_lines: int?,
    skip_blank_records: bool?,
    ragged: ("strict" | "pad" | "truncate")?,
    null_values: string[]?,
    encoding: ("utf8" | "utf8-lossy")?,
    bom: ("strip" | "keep")?,
    on_error: ("throw" | "skip")?,
    on_skip: ((Error) -> null throws never)?,
    max_skipped: int?,
    limit: int?,
}

class WriterOptions {
    delimiter: string?,
    quote: string?,
    quote_style: ("minimal" | "all" | "never")?,
    escape: string?,
    terminator: ("lf" | "crlf")?,
    write_header: bool?,
    headers: string[]?,
    null_value: string?,
    bom: bool?,
    sanitize_formulas: bool?,
}

type Value = null | bool | int | bigint | float | string;

class _NeedData {}

class _Skip {
    error: Error,
}

class _Headers {
    names: string[]?,
}

rust "std_csv" class Record {
    function get<T>(self, column: string) -> T? throws Error {
        _cell_by_name<T>(self, column)
    }

    function get_at<T>(self, index: int) -> T? throws Error {
        _cell_by_index<T>(self, index)
    }

    //rust:allow_object_writes
    rust function fields(self) -> string[] throws never

    //rust:allow_object_writes
    rust function length(self) -> int throws never

    //rust:allow_object_writes
    rust function position(self) -> Position throws never

    function decode<T>(self) -> T throws Error {
        _decode_record<T>(self)
    }

    //rust:allow_object_writes
    rust function to_map(self) -> map<string, string> throws Error
}

rust "std_csv" class _ReaderState {}

rust "std_csv" class _WriterState {}

class Reader {
    _state: _ReaderState,
    _file: root.fs.File?,
    _on_skip: ((Error) -> null throws never)?,
    _owns_file: bool,

    implements root.iter.Iterable {
        type Item = root.csv.Record;
        type Error = root.csv.Error | root.errors.Io;

        function iter(
            self,
        ) -> root.iter.Iterator<Item = Record, Error = root.csv.Error | root.errors.Io>
            throws never
        {
            self
        }
    }

    implements root.iter.Iterator {
        type Item = root.csv.Record;
        type Error = root.csv.Error | root.errors.Io;

        function next(self) -> Record | root.iter.Done throws Error | root.errors.Io {
            while (true) {
                match (self._poll()) {
                    let rec: Record => {
                        return rec;
                    },
                    let d: root.iter.Done => {
                        return d;
                    },
                    let s: _Skip => {
                        match (self._on_skip) {
                            null => null,
                            let cb: (Error) -> null throws never => cb(s.error),
                        };
                    },
                    _NeedData => {
                        self._read_chunk();
                    },
                }
            }
        }
    }

    function headers(self) -> string[]? throws Error | root.errors.Io {
        while (true) {
            match (self._poll_headers()) {
                let h: _Headers => {
                    return h.names;
                },
                _NeedData => {
                    self._read_chunk();
                },
            }
        }
    }

    function rows<T>(self) -> root.iter.Iterator<Item = T, Error = Error | root.errors.Io>
        throws Error | root.errors.Io
    {
        self.headers();
        _validate_columns<T>(self);
        Rows<T> { reader: self }
    }

    //rust:allow_object_writes
    rust "std_csv" function skipped(self) -> Error[] throws never

    //rust:allow_object_writes
    rust "std_csv" function skipped_count(self) -> int throws never

    //rust:allow_object_writes
    rust "std_csv" function position(self) -> Position throws never

    function close(self) -> null throws root.errors.Io {
        self._mark_closed();
        match (self._file) {
            null => null,
            let f: root.fs.File => {
                if (self._owns_file) {
                    f.close();
                }
                null
            },
        }
    }

    //rust:allow_object_writes
    rust "std_csv" function _poll(self) -> Record | _Skip | _NeedData | root.iter.Done throws Error

    //rust:allow_object_writes
    rust "std_csv" function _poll_headers(self) -> _Headers | _NeedData throws Error

    //rust:allow_object_writes
    rust "std_csv" function _feed(self, chunk: uint8array) -> null throws never

    //rust:allow_object_writes
    rust "std_csv" function _feed_eof(self) -> null throws never

    //rust:allow_object_writes
    rust "std_csv" function _mark_closed(self) -> null throws never

    //rust:allow_object_writes
    rust "std_csv" function _mark_exhausted(self) -> null throws never

    function _read_chunk(self) -> void throws root.errors.Io {
        let chunk = self._file?.read(65536) catch (e) {
            root.errors.Io => {
                self._mark_exhausted();
                throw e;
            },
        };
        match (chunk) {
            null => {
                self._feed_eof();
            },
            let bytes: uint8array => {
                self._feed(bytes);
            },
        }
    }
}

class Rows<T> {
    reader: Reader,

    implements root.iter.Iterable {
        type Item = T;
        type Error = root.csv.Error | root.errors.Io;

        function iter(self) -> root.iter.Iterator<Item = T, Error = root.csv.Error | root.errors.Io>
            throws never
        {
            self
        }
    }

    implements root.iter.Iterator {
        type Item = T;
        type Error = root.csv.Error | root.errors.Io;

        function next(self) -> T | root.iter.Done throws Error | root.errors.Io {
            while (true) {
                match (self.reader.next()) {
                    let d: root.iter.Done => {
                        return d;
                    },
                    let rec: Record => {
                        match (_try_decode<T>(rec, self.reader)) {
                            let s: _Skip => {
                                match (self.reader._on_skip) {
                                    null => null,
                                    let cb: (Error) -> null throws never => cb(s.error),
                                };
                            },
                            let v: T => {
                                return v;
                            },
                        }
                    },
                }
            }
        }
    }
}

class Writer {
    _state: _WriterState,
    _file: root.fs.File?,
    _owns_file: bool,

    function write_record(self, record: Value[]) -> null throws Error | root.errors.Io {
        self._emit(self._encode_record(record))
    }

    function write_row<T>(self, row: T) -> null throws Error | root.errors.Io {
        self._emit(_encode_row<T>(self, row))
    }

    function write_rows<T>(self, rows: T[]) -> null throws Error | root.errors.Io {
        self._emit(_encode_rows<T>(self, rows))
    }

    function write_header(self, names: string[]) -> null throws Error | root.errors.Io {
        self._emit(self._encode_header(names))
    }

    //rust:allow_object_writes
    rust "std_csv" function records_written(self) -> int throws never

    //rust:allow_object_writes
    rust "std_csv" function text(self) -> string throws Error

    function flush(self) -> null {
        null
    }

    function close(self) -> null throws root.errors.Io {
        self._mark_closed();
        match (self._file) {
            null => null,
            let f: root.fs.File => {
                if (self._owns_file) {
                    f.close();
                }
                null
            },
        }
    }

    //rust:allow_object_writes
    rust "std_csv" function _encode_record(self, record: Value[]) -> string throws Error

    //rust:allow_object_writes
    rust "std_csv" function _encode_header(self, names: string[]) -> string throws Error

    //rust:allow_object_writes
    rust "std_csv" function _bytes_written(self) -> int throws never

    //rust:allow_object_writes
    rust "std_csv" function _mark_closed(self) -> null throws never

    function _emit(self, out: string) -> null throws root.errors.Io {
        match (self._file) {
            null => null,
            let f: root.fs.File => {
                if (out.length() > 0) {
                    f.write(out);
                }
                null
            },
        }
    }
}

function reader(
    source: string | uint8array | root.fs.File,
    options: ReaderOptions? = null,
) -> Reader throws Error {
    _reader(source, options, false)
}

function open(path: string, options: ReaderOptions? = null) -> Reader
    throws Error | root.errors.Io
{
    let f = root.fs.open(path, "r") catch (_) {
        root.errors.InvalidArgument { message } => throw root.errors.Io { message: message },
    };
    _reader(f, options, true)
}

function read<T>(path: string, options: ReaderOptions? = null) -> T[]
    throws Error | root.errors.Io
{
    let r = open(path, options = options);
    let result = r.rows<T>().collect();
    r.close();
    result
}

function parse(source: string | uint8array, options: ReaderOptions? = null) -> string[][]
    throws Error
{
    {
        let r = reader(source, options = options);
        let out: string[][] = [];
        while (true) {
            match (r.next()) {
                root.iter.Done => {
                    break;
                },
                let rec: Record => {
                    out.push(rec.fields());
                },
            }
        }
        out
    } catch (_) {
        root.errors.Io { message } => {
            root.sys.panic("unreachable: in-memory CSV source raised Io: " + message)
        },
    }
}

function decode<T>(source: string | uint8array, options: ReaderOptions? = null) -> T[]
    throws Error
{
    { reader(source, options = options).rows<T>().collect() } catch (_) {
        root.errors.Io { message } => {
            root.sys.panic("unreachable: in-memory CSV source raised Io: " + message)
        },
    }
}

function decode_optional<T>(source: string | uint8array, options: ReaderOptions? = null) -> T?
    throws Error
{
    let all = decode<T>(source, options = options);
    if (all.length() > 1) {
        throw _error(
            ErrorKind.TooManyRows,
            `expected at most one data record, found ${all.length()}`,
        );
    }
    all.at(0)
}

function decode_one<T>(source: string | uint8array, options: ReaderOptions? = null) -> T
    throws Error
{
    let all = decode<T>(source, options = options);
    if (all.length() == 0) {
        throw _error(
            ErrorKind.NotFound,
            "expected exactly one data record, found none",
        );
    }
    if (all.length() > 1) {
        throw _error(
            ErrorKind.TooManyRows,
            `expected exactly one data record, found ${all.length()}`,
        );
    }
    match (all.at(0)) {
        null => root.sys.panic("unreachable: decode_one lost its record"),
        let v: T => v,
    }
}

function writer(file: root.fs.File, options: WriterOptions? = null) -> Writer throws Error {
    _writer(file, options, false)
}

function create(path: string, options: WriterOptions? = null) -> Writer
    throws Error | root.errors.Io
{
    let f = root.fs.open(path, "w") catch (_) {
        root.errors.InvalidArgument { message } => throw root.errors.Io { message: message },
    };
    _writer(f, options, true)
}

function buffer(options: WriterOptions? = null) -> Writer throws Error {
    _buffer(options = options)
}

function write<T>(path: string, rows: T[], options: WriterOptions? = null) -> int
    throws Error | root.errors.Io
{
    let w = create(path, options = options);
    w.write_rows<T>(rows);
    w.close();
    w._bytes_written()
}

function stringify<T>(rows: T[], options: WriterOptions? = null) -> string throws Error {
    {
        let w = buffer(options = options);
        w.write_rows<T>(rows);
        w.text()
    } catch (_) {
        root.errors.Io { message } => {
            root.sys.panic("unreachable: buffer writer raised Io: " + message)
        },
    }
}

function stringify_records(records: Value[][], options: WriterOptions? = null) -> string
    throws Error
{
    {
        let w = buffer(options = options);
        for (let rec in records) {
            w.write_record(rec);
        }
        w.text()
    } catch (_) {
        root.errors.Io { message } => {
            root.sys.panic("unreachable: buffer writer raised Io: " + message)
        },
    }
}

function to_markdown<T>(rows: T[], max_rows: int = 100) -> string throws never {
    _to_markdown<T>(rows, max_rows = max_rows)
}

function to_markdown_records(
    records: string[][],
    headers: string[]? = null,
    max_rows: int = 100,
) -> string throws never {
    let limit = if (max_rows > 0) { max_rows } else { 0 };
    let total_rows = records.length();
    let count = if (total_rows < limit) {
        total_rows
    } else {
        limit
    };
    let width = 0;
    let i = 0;
    while (i < count) {
        let rlen = records[i].length();
        if (rlen > width) {
            width = rlen;
        }
        i += 1;
    }
    let header_names: string[] = match (headers) {
        let hs: string[] => hs,
        null => {
            let generated: string[] = [];
            let c = 1;
            while (c <= width) {
                generated.push(`col${c}`);
                c += 1;
            }
            generated
        },
    };
    if (header_names.length() == 0 && count == 0) {
        return "";
    }
    let escape = (cell: string) -> string throws never {
        cell
            .replace_all("|", "\\|")
            .replace_all("\n", " ")
            .replace_all("\r", " ")
    };
    let lines: string[] = [];
    let header_parts: string[] = ["|"];
    for (let h in header_names) {
        header_parts.push(" " + escape(h) + " |");
    }
    lines.push(header_parts.join(""));
    let sep_parts: string[] = ["|"];
    for (let _ in header_names) {
        sep_parts.push(" --- |");
    }
    lines.push(sep_parts.join(""));
    let r = 0;
    while (r < count) {
        let row_parts: string[] = ["|"];
        for (let cell in records[r]) {
            row_parts.push(" " + escape(cell) + " |");
        }
        lines.push(row_parts.join(""));
        r += 1;
    }
    if (total_rows > count) {
        lines.push(`… (${total_rows - count} more rows)`);
    }
    lines.join("\n")
}

//rust:allow_object_writes
rust "std_csv" function _reader(
    source: string | uint8array | root.fs.File,
    options: ReaderOptions?,
    owns_file: bool,
) -> Reader throws Error

//rust:allow_object_writes
rust "std_csv" function _writer(
    file: root.fs.File,
    options: WriterOptions?,
    owns_file: bool,
) -> Writer throws Error

//rust:allow_object_writes
rust "std_csv" function _buffer(options: WriterOptions?) -> Writer throws Error

//rust:allow_object_writes
rust "std_csv" function _validate_columns<T>(r: Reader) -> void throws Error

//rust:allow_object_writes
rust "std_csv" function _try_decode<T>(rec: Record, r: Reader) -> T | _Skip throws Error

//rust:allow_object_writes
rust "std_csv" function _decode_record<T>(rec: Record) -> T throws Error

//rust:allow_object_writes
rust "std_csv" function _cell_by_name<T>(rec: Record, column: string) -> T? throws Error

//rust:allow_object_writes
rust "std_csv" function _cell_by_index<T>(rec: Record, index: int) -> T? throws Error

//rust:allow_object_writes
rust "std_csv" function _encode_row<T>(w: Writer, row: T) -> string throws Error

//rust:allow_object_writes
rust "std_csv" function _encode_rows<T>(w: Writer, rows: T[]) -> string throws Error

//rust:allow_object_writes
rust "std_csv" function _to_markdown<T>(rows: T[], max_rows: int) -> string throws never

function _error(kind: ErrorKind, message: string) -> Error throws never {
    Error {
        kind: kind,
        message: message,
        line: null,
        record: null,
        field: null,
        column: null,
        expected: null,
        found: null,
    }
}
