//! Native BEP-092 C-ABI implementations for `baml.csv` (BEP-060).
//!
//! Architecture: the streaming reader is the only parser. All tokenization,
//! typed decoding, and encoding happens here, synchronously, against an
//! in-memory byte buffer held in the reader's `rust class` state
//! (`baml.csv._ReaderState`). File I/O is *not* done here: the BAML-level
//! method bodies in `ns_csv/csv.baml` pump chunks from a `baml.fs.File` into
//! `_feed` / `_feed_eof` whenever a native poll returns `_NeedData`.
//!
//! Error values are `baml.csv.Error` instances built from plain-Rust
//! [`ErrInfo`] records; skip diagnostics are retained as `ErrInfo` and
//! materialized on demand by `skipped()`.

#![allow(
    clippy::struct_excessive_bools,
    clippy::cast_possible_wrap,
    clippy::result_large_err,
    clippy::used_underscore_items
)]

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt::Write as _,
    ptr,
    sync::Arc,
};

use baml_heap2_types::{
    ClassKind, ClassObject, EnumObject, EnumVariantObject, InstanceObject, InterfaceObject,
    ObjectHeader, ObjectLayout, ThinPtr, TypeHead, TypeObject, Value, tag,
};
use baml_type::{Literal, RealizedTy, TyTemplate};
use bex2_heap::OSWorker;
use num_bigint::BigInt;
use parking_lot::Mutex;
use time::{
    Date, OffsetDateTime, PrimitiveDateTime,
    format_description::well_known::{Iso8601, Rfc2822, Rfc3339},
    macros::{date, format_description},
};

use super::{
    alloc_baml_instance, alloc_baml_rust_class, alloc_bigint, alloc_string_array,
    alloc_string_keyed_map, alloc_value_array, arg, instance_class_ptr, read_baml_rust_class,
    read_bigint, read_bool, read_bool_opt, read_bytes_vec, read_float, read_instance_field,
    read_instance_field_by_name, read_int, read_int_opt, read_str_owned, read_string_array,
    read_value_array, write_out,
};
use crate::{
    json::stringify_json_value_structural,
    native_abi::{lookup_class, lookup_class_by_qtn, lookup_enum, lookup_enum_by_qtn},
    ops::{read_bytes_slice, read_str, read_string_bytes},
};

// =============================================================================
// Plain-Rust CSV State Types
// =============================================================================

/// The kind of a `baml.csv.Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Options,
    Quote,
    FieldCount,
    Encoding,
    Header,
    Decode,
    Encode,
    Closed,
}

impl Kind {
    const fn variant_name(self) -> &'static str {
        match self {
            Self::Options => "Options",
            Self::Quote => "Quote",
            Self::FieldCount => "FieldCount",
            Self::Encoding => "Encoding",
            Self::Header => "Header",
            Self::Decode => "Decode",
            Self::Encode => "Encode",
            Self::Closed => "Closed",
        }
    }
}

/// Plain-Rust mirror of `baml.csv.Error`, safe to retain in a reader's state
/// (no heap `Value`s).
#[derive(Clone, Debug)]
struct ErrInfo {
    kind: Kind,
    message: String,
    line: Option<i64>,
    record: Option<i64>,
    field: Option<i64>,
    column: Option<String>,
    expected: Option<i64>,
    found: Option<i64>,
}

impl ErrInfo {
    fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            record: None,
            field: None,
            column: None,
            expected: None,
            found: None,
        }
    }

    fn at(mut self, line: i64, record: i64) -> Self {
        self.line = Some(line);
        self.record = Some(record);
        self
    }
}

/// A CSV header row, shared by every record a reader produces after it.
#[derive(Debug)]
struct CsvHeader {
    names: Vec<String>,
    /// First index per name.
    index: HashMap<String, usize>,
    /// Names appearing more than once.
    dup: HashSet<String>,
}

impl CsvHeader {
    fn new(names: Vec<String>) -> Self {
        let mut index = HashMap::new();
        let mut dup = HashSet::new();
        for (i, n) in names.iter().enumerate() {
            if index.contains_key(n) {
                dup.insert(n.clone());
            } else {
                index.insert(n.clone(), i);
            }
        }
        Self { names, index, dup }
    }
}

/// One cell of a record, with whether its text was quoted.
#[derive(Debug, PartialEq, Eq)]
struct CsvCell {
    text: String,
    quoted: bool,
}

/// One parsed record and where it was read.
#[derive(Debug)]
struct CsvRecord {
    cells: Vec<CsvCell>,
    header: Option<Arc<CsvHeader>>,
    null_values: Arc<[String]>,
    byte: i64,
    line: i64,
    record: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ragged {
    Strict,
    Pad,
    Truncate,
}

/// The options a reader parses with, from its `baml.csv.ReaderOptions`.
#[derive(Clone)]
struct ReaderOpts {
    delimiter: u8,
    quote: u8,
    quoting: bool,
    escape: Option<u8>,
    has_header: bool,
    headers_override: Option<Vec<String>>,
    comment: Option<u8>,
    trim_headers: bool,
    trim_fields: bool,
    skip_lines: i64,
    skip_blank: bool,
    ragged: Ragged,
    null_values: Arc<[String]>,
    lossy: bool,
    strip_bom: bool,
    skip_on_error: bool,
    max_skipped: usize,
    limit: Option<i64>,
}

impl Default for ReaderOpts {
    fn default() -> Self {
        Self {
            delimiter: b',',
            quote: b'"',
            quoting: true,
            escape: None,
            has_header: true,
            headers_override: None,
            comment: None,
            trim_headers: false,
            trim_fields: false,
            skip_lines: 0,
            skip_blank: true,
            ragged: Ragged::Strict,
            null_values: Arc::from(Vec::new()),
            lossy: false,
            strip_bom: true,
            skip_on_error: false,
            max_skipped: 1000,
            limit: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum QuoteStyle {
    Minimal,
    All,
    Never,
}

/// The options a writer encodes with, from its `baml.csv.WriterOptions`.
struct WriterOpts {
    delimiter: u8,
    quote: u8,
    style: QuoteStyle,
    escape: Option<u8>,
    crlf: bool,
    auto_header: bool,
    headers_override: Option<Vec<String>>,
    null_value: String,
    bom: bool,
    sanitize: bool,
}

impl Default for WriterOpts {
    fn default() -> Self {
        Self {
            delimiter: b',',
            quote: b'"',
            style: QuoteStyle::Minimal,
            escape: None,
            crlf: false,
            auto_header: true,
            headers_override: None,
            null_value: String::new(),
            bom: false,
            sanitize: false,
        }
    }
}

/// A reader's input, position, and kept errors.
struct ReaderState {
    opts: ReaderOpts,
    buf: Vec<u8>,
    pos: usize,
    eof: bool,
    bom_done: bool,
    lines_to_skip: i64,
    header: Option<Arc<CsvHeader>>,
    header_done: bool,
    header_error: Option<ErrInfo>,
    expected_width: Option<usize>,
    /// Position of the next unread byte/record.
    byte: i64,
    line: i64,
    record: i64,
    yielded: i64,
    skipped: Vec<ErrInfo>,
    skipped_count: i64,
    closed: bool,
    finished: bool,
}

impl ReaderState {
    fn new(opts: ReaderOpts, initial: Vec<u8>, eof: bool) -> Self {
        let lines_to_skip = opts.skip_lines;
        Self {
            opts,
            buf: initial,
            pos: 0,
            eof,
            bom_done: false,
            lines_to_skip,
            header: None,
            header_done: false,
            header_error: None,
            expected_width: None,
            byte: 0,
            line: 1,
            record: 0,
            yielded: 0,
            skipped: Vec::new(),
            skipped_count: 0,
            closed: false,
            finished: false,
        }
    }

    fn register_skip(&mut self, info: &ErrInfo) {
        self.skipped_count += 1;
        if self.skipped.len() < self.opts.max_skipped {
            self.skipped.push(info.clone());
        }
    }

    /// Consume `n` bytes (with `nl` line terminators among them) and drop the
    /// consumed prefix once it grows large.
    fn consume(&mut self, n: usize, nl: i64) {
        self.pos += n;
        self.byte += i64::try_from(n).unwrap_or(i64::MAX);
        self.line += nl;
        if self.pos > 64 * 1024 && self.pos * 2 > self.buf.len() {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
    }
}

struct WriterState {
    opts: WriterOpts,
    header_written: bool,
    records_written: i64,
    bytes_written: i64,
    /// `Some` for buffer writers; file writers stream through `_emit`.
    buffer: Option<String>,
    bom_pending: bool,
    closed: bool,
}

impl WriterState {
    fn new(opts: WriterOpts, buffered: bool) -> Self {
        let bom_pending = opts.bom;
        Self {
            opts,
            header_written: false,
            records_written: 0,
            bytes_written: 0,
            buffer: buffered.then(String::new),
            bom_pending,
            closed: false,
        }
    }
}

// =============================================================================
// Error & Marker Value Helpers
// =============================================================================

#[inline]
const fn opt_int_value(o: Option<i64>) -> Value {
    match o {
        Some(i) => Value::int(i),
        None => Value::NULL,
    }
}

fn alloc_csv_error_kind(kind: Kind) -> Value {
    let Some(en) = lookup_enum("baml", "csv.ErrorKind") else {
        panic!("baml stdlib enum `baml.csv.ErrorKind` not found in registry");
    };
    let target = kind.variant_name();
    let en_ref = unsafe { en.as_ref() };
    for &ev in en_ref.variants() {
        let ev_ref = unsafe { ev.as_ref() };
        if &*ev_ref.name == target {
            return Value::ptr(tag::ENUM_VARIANT, ev.addr().as_ptr());
        }
    }
    Value::NULL
}

fn error_value(w: &mut OSWorker, e: &ErrInfo) -> Value {
    let kind = alloc_csv_error_kind(e.kind);
    let mark = w.root_mark();
    let msg_val = w.alloc_string(&e.message);
    let r_msg = w.push_root(msg_val);
    let col_val = match &e.column {
        Some(c) => w.alloc_string(c),
        None => Value::NULL,
    };
    let r_col = w.push_root(col_val);
    let cur_msg = w.get_root(r_msg);
    let cur_col = w.get_root(r_col);
    let err_val = alloc_baml_instance(
        w,
        "csv.Error",
        &[
            kind,
            cur_msg,
            opt_int_value(e.line),
            opt_int_value(e.record),
            opt_int_value(e.field),
            cur_col,
            opt_int_value(e.expected),
            opt_int_value(e.found),
        ],
    );
    w.pop_roots_to(mark);
    err_val
}

fn throw_err(w: &mut OSWorker, e: &ErrInfo) {
    let err_val = error_value(w, e);
    w.set_exception(err_val);
}

fn need_data_value(w: &mut OSWorker) -> Value {
    alloc_baml_instance(w, "csv._NeedData", &[])
}

fn done_value(w: &mut OSWorker) -> Value {
    alloc_baml_instance(w, "iter.Done", &[])
}

fn skip_value(w: &mut OSWorker, info: &ErrInfo) -> Value {
    let err = error_value(w, info);
    alloc_baml_instance(w, "csv._Skip", &[err])
}

// =============================================================================
// Handle-State Access
// =============================================================================

#[inline]
unsafe fn reader_state_of(reader: Value) -> Option<Arc<Mutex<ReaderState>>> {
    let state_val = unsafe { read_instance_field(reader, 0) };
    unsafe { read_baml_rust_class::<Mutex<ReaderState>>(state_val) }
}

#[inline]
unsafe fn writer_state_of(writer: Value) -> Option<Arc<Mutex<WriterState>>> {
    let state_val = unsafe { read_instance_field(writer, 0) };
    unsafe { read_baml_rust_class::<Mutex<WriterState>>(state_val) }
}

#[inline]
unsafe fn record_arc(rec: Value) -> Option<Arc<CsvRecord>> {
    unsafe { read_baml_rust_class::<CsvRecord>(rec) }
}

#[inline]
const fn is_absent(v: Value) -> bool {
    let t = v.type_id();
    t == tag::NULL || t == tag::OMITTED
}

#[inline]
fn read_type_arg(val: Value) -> *const TypeObject {
    if val.type_id() == tag::TYPE {
        val.as_ptr_unchecked().cast::<TypeObject>()
    } else {
        ptr::null()
    }
}

#[inline]
unsafe fn is_fs_file(val: Value) -> bool {
    unsafe { instance_class_ptr(val) }
        .is_some_and(|cls| lookup_class("baml", "fs.File") == Some(cls))
}

// =============================================================================
// Options Parsing
// =============================================================================

#[inline]
unsafe fn opt_field(inst: Value, name: &str) -> Value {
    unsafe { read_instance_field_by_name(inst, name) }.unwrap_or(Value::NULL)
}

#[inline]
unsafe fn opt_string(v: Value) -> Option<String> {
    if is_absent(v) {
        None
    } else {
        Some(unsafe { read_str_owned(v) })
    }
}

#[inline]
unsafe fn opt_string_list(v: Value) -> Option<Vec<String>> {
    if is_absent(v) {
        None
    } else {
        Some(unsafe { read_string_array(v) })
    }
}

fn single_ascii_byte(name: &str, s: &str) -> Result<u8, ErrInfo> {
    let bytes = s.as_bytes();
    if bytes.len() != 1 || !bytes[0].is_ascii() {
        return Err(ErrInfo::new(
            Kind::Options,
            format!("`{name}` must be exactly one ASCII byte, got {s:?}"),
        ));
    }
    let b = bytes[0];
    if b == b'\r' || b == b'\n' {
        return Err(ErrInfo::new(
            Kind::Options,
            format!("`{name}` must not be a CR or LF byte"),
        ));
    }
    Ok(b)
}

fn check_distinct(named: &[(&str, Option<u8>)]) -> Result<(), ErrInfo> {
    for (i, (name_a, a)) in named.iter().enumerate() {
        let Some(a) = a else { continue };
        for (name_b, b) in named.iter().skip(i + 1) {
            if Some(*a) == *b {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("`{name_a}` and `{name_b}` must be distinct bytes"),
                ));
            }
        }
    }
    Ok(())
}

unsafe fn parse_reader_options(opts_val: Value) -> Result<ReaderOpts, ErrInfo> {
    let mut o = ReaderOpts::default();
    if is_absent(opts_val) {
        return Ok(o);
    }

    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "delimiter")) } {
        o.delimiter = single_ascii_byte("delimiter", &s)?;
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "quote")) } {
        o.quote = single_ascii_byte("quote", &s)?;
    }
    if let Some(b) = read_bool_opt(unsafe { opt_field(opts_val, "quoting") }) {
        o.quoting = b;
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "escape")) } {
        o.escape = Some(single_ascii_byte("escape", &s)?);
    }
    if let Some(b) = read_bool_opt(unsafe { opt_field(opts_val, "has_header") }) {
        o.has_header = b;
    }
    o.headers_override = unsafe { opt_string_list(opt_field(opts_val, "headers")) };
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "comment")) } {
        o.comment = Some(single_ascii_byte("comment", &s)?);
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "trim")) } {
        match s.as_str() {
            "none" => {}
            "headers" => o.trim_headers = true,
            "fields" => o.trim_fields = true,
            "all" => {
                o.trim_headers = true;
                o.trim_fields = true;
            }
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `trim` value {other:?}"),
                ));
            }
        }
    }
    if let Some(n) = read_int_opt(unsafe { opt_field(opts_val, "skip_lines") }) {
        if n < 0 {
            return Err(ErrInfo::new(
                Kind::Options,
                "`skip_lines` must be non-negative",
            ));
        }
        o.skip_lines = n;
    }
    if let Some(b) = read_bool_opt(unsafe { opt_field(opts_val, "skip_blank_records") }) {
        o.skip_blank = b;
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "ragged")) } {
        o.ragged = match s.as_str() {
            "strict" => Ragged::Strict,
            "pad" => Ragged::Pad,
            "truncate" => Ragged::Truncate,
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `ragged` value {other:?}"),
                ));
            }
        };
    }
    if let Some(list) = unsafe { opt_string_list(opt_field(opts_val, "null_values")) } {
        o.null_values = Arc::from(list);
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "encoding")) } {
        o.lossy = match s.as_str() {
            "utf8" => false,
            "utf8-lossy" => true,
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `encoding` value {other:?}"),
                ));
            }
        };
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "bom")) } {
        o.strip_bom = match s.as_str() {
            "strip" => true,
            "keep" => false,
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `bom` value {other:?}"),
                ));
            }
        };
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "on_error")) } {
        o.skip_on_error = match s.as_str() {
            "throw" => false,
            "skip" => true,
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `on_error` value {other:?}"),
                ));
            }
        };
    }
    if let Some(n) = read_int_opt(unsafe { opt_field(opts_val, "max_skipped") }) {
        if n < 0 {
            return Err(ErrInfo::new(
                Kind::Options,
                "`max_skipped` must be non-negative",
            ));
        }
        o.max_skipped = usize::try_from(n).unwrap_or(usize::MAX);
    }
    if let Some(n) = read_int_opt(unsafe { opt_field(opts_val, "limit") }) {
        if n < 0 {
            return Err(ErrInfo::new(Kind::Options, "`limit` must be non-negative"));
        }
        o.limit = Some(n);
    }

    check_distinct(&[
        ("delimiter", Some(o.delimiter)),
        ("quote", Some(o.quote)),
        ("escape", o.escape),
        ("comment", o.comment),
    ])?;
    Ok(o)
}

unsafe fn parse_writer_options(opts_val: Value) -> Result<WriterOpts, ErrInfo> {
    let mut o = WriterOpts::default();
    if is_absent(opts_val) {
        return Ok(o);
    }

    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "delimiter")) } {
        o.delimiter = single_ascii_byte("delimiter", &s)?;
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "quote")) } {
        o.quote = single_ascii_byte("quote", &s)?;
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "quote_style")) } {
        o.style = match s.as_str() {
            "minimal" => QuoteStyle::Minimal,
            "all" => QuoteStyle::All,
            "never" => QuoteStyle::Never,
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `quote_style` value {other:?}"),
                ));
            }
        };
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "escape")) } {
        o.escape = Some(single_ascii_byte("escape", &s)?);
    }
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "terminator")) } {
        o.crlf = match s.as_str() {
            "lf" => false,
            "crlf" => true,
            other => {
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("invalid `terminator` value {other:?}"),
                ));
            }
        };
    }
    if let Some(b) = read_bool_opt(unsafe { opt_field(opts_val, "write_header") }) {
        o.auto_header = b;
    }
    o.headers_override = unsafe { opt_string_list(opt_field(opts_val, "headers")) };
    if let Some(s) = unsafe { opt_string(opt_field(opts_val, "null_value")) } {
        o.null_value = s;
    }
    if let Some(b) = read_bool_opt(unsafe { opt_field(opts_val, "bom") }) {
        o.bom = b;
    }
    if let Some(b) = read_bool_opt(unsafe { opt_field(opts_val, "sanitize_formulas") }) {
        o.sanitize = b;
    }

    check_distinct(&[
        ("delimiter", Some(o.delimiter)),
        ("quote", Some(o.quote)),
        ("escape", o.escape),
    ])?;
    Ok(o)
}

// =============================================================================
// Tokenizer & Reader State Machine
// =============================================================================

struct RawCell {
    bytes: Vec<u8>,
    quoted: bool,
}

enum Scan {
    NeedData,
    Eof,
    /// A non-data line (blank record or comment line).
    Skip {
        consumed: usize,
        lines: i64,
    },
    Record {
        cells: Vec<RawCell>,
        consumed: usize,
        lines: i64,
    },
    Malformed {
        kind: Kind,
        message: String,
        consumed: usize,
        lines: i64,
        exhausted: bool,
    },
}

/// Find the end of a raw (not quote-aware) line starting at `start`.
/// Returns `(consumed_including_terminator, terminator_count)`.
fn find_raw_line_end(buf: &[u8], start: usize, eof: bool) -> Option<(usize, i64)> {
    let mut i = start;
    while i < buf.len() {
        match buf[i] {
            b'\n' => return Some((i + 1 - start, 1)),
            b'\r' => {
                if i + 1 < buf.len() {
                    let len = if buf[i + 1] == b'\n' { 2 } else { 1 };
                    return Some((i + len - start, 1));
                }
                if eof {
                    return Some((i + 1 - start, 1));
                }
                return None; // need to see whether \n follows
            }
            _ => i += 1,
        }
    }
    if eof {
        Some((buf.len() - start, 0))
    } else {
        None
    }
}

#[inline]
const fn is_ws(b: u8) -> bool {
    b == b' ' || b == b'\t'
}

fn finish_cell(
    cells: &mut Vec<RawCell>,
    cell: &mut Vec<u8>,
    cell_quoted: &mut bool,
    after_close: &mut bool,
    trim: bool,
) {
    let mut bytes = std::mem::take(cell);
    if trim && !*cell_quoted {
        while bytes.last().copied().is_some_and(is_ws) {
            bytes.pop();
        }
        let lead = bytes.iter().position(|b| !is_ws(*b)).unwrap_or(bytes.len());
        bytes.drain(..lead);
    }
    cells.push(RawCell {
        bytes,
        quoted: *cell_quoted,
    });
    *cell_quoted = false;
    *after_close = false;
}

/// Scan one record starting at `start`, quote-aware. Does not mutate state;
/// the caller consumes the reported byte count.
fn scan_record(buf: &[u8], start: usize, eof: bool, o: &ReaderOpts, trim: bool) -> Scan {
    if start >= buf.len() {
        return if eof { Scan::Eof } else { Scan::NeedData };
    }

    // Comment lines are raw lines: a comment is not valid CSV.
    if let Some(c) = o.comment {
        if buf[start] == c {
            return match find_raw_line_end(buf, start, eof) {
                None => Scan::NeedData,
                Some((consumed, nl)) => Scan::Skip {
                    consumed,
                    lines: nl,
                },
            };
        }
    }

    let mut cells: Vec<RawCell> = Vec::new();
    let mut cell: Vec<u8> = Vec::new();
    let mut cell_quoted = false;
    let mut in_quotes = false;
    let mut after_close = false;
    let mut lines: i64 = 0;
    let mut err: Option<(Kind, String)> = None;
    let mut i = start;
    let span_end;

    loop {
        if i >= buf.len() {
            if !eof {
                return Scan::NeedData;
            }
            if in_quotes {
                let (kind, message) = err.unwrap_or((
                    Kind::Quote,
                    "unterminated quote at end of input".to_string(),
                ));
                return Scan::Malformed {
                    kind,
                    message,
                    consumed: buf.len() - start,
                    lines,
                    exhausted: true,
                };
            }
            span_end = i;
            finish_cell(
                &mut cells,
                &mut cell,
                &mut cell_quoted,
                &mut after_close,
                trim,
            );
            break;
        }
        let b = buf[i];

        if in_quotes {
            if let Some(e) = o.escape {
                if b == e {
                    if i + 1 >= buf.len() {
                        if !eof {
                            return Scan::NeedData;
                        }
                        err.get_or_insert((
                            Kind::Quote,
                            "dangling escape at end of input".to_string(),
                        ));
                        i += 1;
                        continue;
                    }
                    if buf[i + 1] == b'\n' {
                        lines += 1;
                    }
                    cell.push(buf[i + 1]);
                    i += 2;
                    continue;
                }
            }
            if b == o.quote {
                if o.escape.is_none() {
                    if i + 1 >= buf.len() && !eof {
                        return Scan::NeedData; // `""` vs closing quote undecided
                    }
                    if i + 1 < buf.len() && buf[i + 1] == o.quote {
                        cell.push(o.quote);
                        i += 2;
                        continue;
                    }
                }
                in_quotes = false;
                after_close = true;
                i += 1;
                continue;
            }
            if b == b'\n' {
                lines += 1;
            }
            cell.push(b);
            i += 1;
            continue;
        }

        if b == o.delimiter {
            finish_cell(
                &mut cells,
                &mut cell,
                &mut cell_quoted,
                &mut after_close,
                trim,
            );
            i += 1;
            continue;
        }
        if b == b'\r' {
            if i + 1 >= buf.len() && !eof {
                return Scan::NeedData; // need to see whether \n follows
            }
            span_end = i;
            finish_cell(
                &mut cells,
                &mut cell,
                &mut cell_quoted,
                &mut after_close,
                trim,
            );
            lines += 1;
            i += if i + 1 < buf.len() && buf[i + 1] == b'\n' {
                2
            } else {
                1
            };
            break;
        }
        if b == b'\n' {
            span_end = i;
            finish_cell(
                &mut cells,
                &mut cell,
                &mut cell_quoted,
                &mut after_close,
                trim,
            );
            lines += 1;
            i += 1;
            break;
        }
        if after_close {
            if trim && is_ws(b) {
                i += 1;
                continue;
            }
            err.get_or_insert((
                Kind::Quote,
                "unexpected data after closing quote".to_string(),
            ));
            after_close = false;
            cell.push(b);
            i += 1;
            continue;
        }
        if o.quoting && b == o.quote && !cell_quoted {
            if cell.is_empty() || (trim && cell.iter().copied().all(is_ws)) {
                cell.clear();
                in_quotes = true;
                cell_quoted = true;
                i += 1;
                continue;
            }
            err.get_or_insert((Kind::Quote, "stray quote in unquoted field".to_string()));
            cell.push(b);
            i += 1;
            continue;
        }
        cell.push(b);
        i += 1;
    }

    let consumed = i - start;
    if let Some((kind, message)) = err {
        return Scan::Malformed {
            kind,
            message,
            consumed,
            lines,
            exhausted: false,
        };
    }

    // Blank-record detection on the raw span (before ragged / decode).
    let raw = &buf[start..span_end];
    let blank = raw.is_empty() || (trim && raw.iter().copied().all(is_ws));
    if blank && o.skip_blank {
        return Scan::Skip { consumed, lines };
    }

    Scan::Record {
        cells,
        consumed,
        lines,
    }
}

fn cells_to_text(cells: Vec<RawCell>, lossy: bool) -> Result<Vec<CsvCell>, (usize, String)> {
    let mut out = Vec::with_capacity(cells.len());
    for (i, c) in cells.into_iter().enumerate() {
        let text = if lossy {
            String::from_utf8_lossy(&c.bytes).into_owned()
        } else {
            String::from_utf8(c.bytes)
                .map_err(|e| (i, format!("invalid UTF-8 in field {i}: {e}")))?
        };
        out.push(CsvCell {
            text,
            quoted: c.quoted,
        });
    }
    Ok(out)
}

enum Polled {
    NeedData,
    Done,
    Skipped(ErrInfo),
    Rec(CsvRecord),
}

enum HeadersPolled {
    NeedData,
    Ready(Option<Vec<String>>),
}

/// Consume the BOM and `skip_lines` preamble. Returns `false` when more input
/// is required.
fn ensure_preamble(s: &mut ReaderState) -> bool {
    if !s.bom_done {
        if s.opts.strip_bom {
            let avail = s.buf.len() - s.pos;
            if avail < 3 && !s.eof {
                return false;
            }
            if s.buf[s.pos..].starts_with(&[0xEF, 0xBB, 0xBF]) {
                s.consume(3, 0);
            }
        }
        s.bom_done = true;
    }
    while s.lines_to_skip > 0 {
        match find_raw_line_end(&s.buf, s.pos, s.eof) {
            None => return false,
            Some((consumed, nl)) => {
                // A preamble line with no trailing terminator still counts as
                // a consumed line.
                s.consume(consumed, if nl > 0 { nl } else { 1 });
                s.lines_to_skip -= 1;
                if consumed == 0 {
                    // EOF with nothing left.
                    s.lines_to_skip = 0;
                }
            }
        }
    }
    true
}

/// Resolve the header (consuming the header record if necessary).
/// `Ok(None)` means more input is required.
fn ensure_header(s: &mut ReaderState) -> Result<Option<()>, ErrInfo> {
    if let Some(info) = &s.header_error {
        return Err(info.clone());
    }
    if s.header_done {
        return Ok(Some(()));
    }
    if !s.opts.has_header {
        s.header = s
            .opts
            .headers_override
            .clone()
            .map(|names| Arc::new(CsvHeader::new(names)));
        if let Some(h) = &s.header {
            s.expected_width = Some(h.names.len());
        }
        s.header_done = true;
        return Ok(Some(()));
    }
    loop {
        let trim_headers = s.opts.trim_headers;
        match scan_record(&s.buf, s.pos, s.eof, &s.opts, trim_headers) {
            Scan::NeedData => return Ok(None),
            Scan::Eof => {
                // Empty input: no header row exists. The `headers` option
                // still names columns for typed decode.
                s.header = s
                    .opts
                    .headers_override
                    .clone()
                    .map(|names| Arc::new(CsvHeader::new(names)));
                s.header_done = true;
                return Ok(Some(()));
            }
            Scan::Skip { consumed, lines } => {
                s.consume(consumed, lines);
            }
            Scan::Malformed {
                kind,
                message,
                consumed,
                lines,
                exhausted: _,
            } => {
                let line = s.line;
                s.consume(consumed, lines);
                // Header errors exhaust the reader and are always thrown.
                let mut info = ErrInfo::new(kind, format!("in header record: {message}"));
                info.line = Some(line);
                s.finished = true;
                s.header_error = Some(info.clone());
                return Err(info);
            }
            Scan::Record {
                cells,
                consumed,
                lines,
            } => {
                let line = s.line;
                s.consume(consumed, lines);
                let cells = match cells_to_text(cells, s.opts.lossy) {
                    Ok(c) => c,
                    Err((field, msg)) => {
                        let mut info =
                            ErrInfo::new(Kind::Encoding, format!("in header record: {msg}"));
                        info.line = Some(line);
                        info.field = Some(field as i64);
                        s.finished = true;
                        s.header_error = Some(info.clone());
                        return Err(info);
                    }
                };
                s.expected_width = Some(cells.len());
                let names = match &s.opts.headers_override {
                    Some(over) => over.clone(),
                    None => cells.into_iter().map(|c| c.text).collect(),
                };
                s.header = Some(Arc::new(CsvHeader::new(names)));
                s.header_done = true;
                return Ok(Some(()));
            }
        }
    }
}

fn poll_record(s: &mut ReaderState) -> Result<Polled, ErrInfo> {
    if s.closed {
        return Err(ErrInfo::new(Kind::Closed, "reader is closed"));
    }
    if s.finished {
        return Ok(Polled::Done);
    }
    if !ensure_preamble(s) {
        return Ok(Polled::NeedData);
    }
    if ensure_header(s)?.is_none() {
        return Ok(Polled::NeedData);
    }
    if let Some(limit) = s.opts.limit {
        if s.yielded >= limit {
            s.finished = true;
            return Ok(Polled::Done);
        }
    }
    loop {
        let trim_fields = s.opts.trim_fields;
        match scan_record(&s.buf, s.pos, s.eof, &s.opts, trim_fields) {
            Scan::NeedData => return Ok(Polled::NeedData),
            Scan::Eof => {
                s.finished = true;
                return Ok(Polled::Done);
            }
            Scan::Skip { consumed, lines } => {
                s.consume(consumed, lines);
            }
            Scan::Malformed {
                kind,
                message,
                consumed,
                lines,
                exhausted,
            } => {
                let info = ErrInfo::new(kind, message).at(s.line, s.record);
                s.consume(consumed, lines);
                s.record += 1;
                if exhausted {
                    s.finished = true;
                }
                if s.opts.skip_on_error {
                    s.register_skip(&info);
                    return Ok(Polled::Skipped(info));
                }
                return Err(info);
            }
            Scan::Record {
                cells,
                consumed,
                lines,
            } => {
                let start_byte = s.byte;
                let start_line = s.line;
                let record_idx = s.record;
                s.consume(consumed, lines);
                s.record += 1;

                let mut cells = match cells_to_text(cells, s.opts.lossy) {
                    Ok(c) => c,
                    Err((field, msg)) => {
                        let mut info = ErrInfo::new(Kind::Encoding, msg).at(start_line, record_idx);
                        info.field = Some(field as i64);
                        if s.opts.skip_on_error {
                            s.register_skip(&info);
                            return Ok(Polled::Skipped(info));
                        }
                        return Err(info);
                    }
                };

                // Ragged policy against the expected width.
                let expected = *s.expected_width.get_or_insert(cells.len());
                if cells.len() != expected {
                    let fail = match s.opts.ragged {
                        Ragged::Strict => true,
                        Ragged::Pad => {
                            if cells.len() < expected {
                                while cells.len() < expected {
                                    cells.push(CsvCell {
                                        text: String::new(),
                                        quoted: false,
                                    });
                                }
                                false
                            } else {
                                true
                            }
                        }
                        Ragged::Truncate => {
                            if cells.len() > expected {
                                cells.truncate(expected);
                                false
                            } else {
                                true
                            }
                        }
                    };
                    if fail {
                        let mut info = ErrInfo::new(
                            Kind::FieldCount,
                            format!("record has {} fields, expected {expected}", cells.len()),
                        )
                        .at(start_line, record_idx);
                        info.expected = Some(expected as i64);
                        info.found = Some(cells.len() as i64);
                        if s.opts.skip_on_error {
                            s.register_skip(&info);
                            return Ok(Polled::Skipped(info));
                        }
                        return Err(info);
                    }
                }

                s.yielded += 1;
                return Ok(Polled::Rec(CsvRecord {
                    cells,
                    header: s.header.clone(),
                    null_values: Arc::clone(&s.opts.null_values),
                    byte: start_byte,
                    line: start_line,
                    record: record_idx,
                }));
            }
        }
    }
}

fn poll_headers(s: &mut ReaderState) -> Result<HeadersPolled, ErrInfo> {
    if s.closed {
        return Err(ErrInfo::new(Kind::Closed, "reader is closed"));
    }
    if let Some(info) = &s.header_error {
        return Err(info.clone());
    }
    if s.finished {
        return Ok(HeadersPolled::Ready(
            s.header.as_ref().map(|h| h.names.clone()),
        ));
    }
    if !ensure_preamble(s) {
        return Ok(HeadersPolled::NeedData);
    }
    match ensure_header(s)? {
        None => Ok(HeadersPolled::NeedData),
        Some(()) => Ok(HeadersPolled::Ready(
            s.header.as_ref().map(|h| h.names.clone()),
        )),
    }
}

// =============================================================================
// Time Formatting & Parsing Helpers (matching `baml.time`)
// =============================================================================

const UNIX_EPOCH_DATE: Date = date!(1970 - 01 - 01);

const DATE_FORMAT: &[time::format_description::BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]");

const DATETIME_FORMAT: &[time::format_description::BorrowedFormatItem<'_>] =
    format_description!("[year]-[month]-[day]T[hour]:[minute]:[second][optional [.[subsecond]]]");

fn days_since_epoch(date: Date) -> i64 {
    (date - UNIX_EPOCH_DATE).whole_days()
}

fn date_for_days(days: i64) -> Option<Date> {
    UNIX_EPOCH_DATE.checked_add(time::Duration::days(days))
}

fn civil_datetime(ns: &BigInt) -> Option<OffsetDateTime> {
    i128::try_from(ns)
        .ok()
        .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n).ok())
}

/// Formats `2026-03-18` into `out`. Negative years carry a sign.
fn format_date_into(out: &mut String, date: Date) {
    let year = date.year();
    if year < 0 {
        let _ = write!(out, "-{:04}", -i64::from(year));
    } else {
        let _ = write!(out, "{year:04}");
    }
    let _ = write!(out, "-{:02}-{:02}", u8::from(date.month()), date.day());
}

/// Formats `07:32:00` / `07:32:00.5` into `out`, truncating trailing
/// subsecond zeros.
fn format_clock_into(out: &mut String, hour: u8, minute: u8, second: u8, subsec_nanos: u32) {
    let _ = write!(out, "{hour:02}:{minute:02}:{second:02}");
    if subsec_nanos != 0 {
        let digits = format!("{subsec_nanos:09}");
        let _ = write!(out, ".{}", digits.trim_end_matches('0'));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimeClass {
    Instant,
    PlainDate,
    PlainDateTime,
}

fn time_class_for(cls: ThinPtr<ClassObject>) -> Option<TimeClass> {
    if lookup_class("baml", "time.Instant") == Some(cls) {
        return Some(TimeClass::Instant);
    }
    if lookup_class("baml", "time.PlainDate") == Some(cls) {
        return Some(TimeClass::PlainDate);
    }
    if lookup_class("baml", "time.PlainDateTime") == Some(cls) {
        return Some(TimeClass::PlainDateTime);
    }
    None
}

// =============================================================================
// Type Inspection & Typed Cell Decoding
// =============================================================================

#[derive(Clone, Copy)]
enum Target {
    Str,
    Int,
    Bigint,
    Float,
    Bool,
    Enum(ThinPtr<EnumObject>),
    Time(TimeClass),
}

struct CellTy {
    target: Target,
    nullable: bool,
}

#[derive(Clone, Copy)]
enum CsvTy<'a> {
    Realized(&'a RealizedTy<TypeHead>),
    Template(&'a TyTemplate),
}

fn strip_user_prefix(name: &str) -> String {
    name.strip_prefix("user.").unwrap_or(name).to_string()
}

unsafe fn class_display_name(cls: ThinPtr<ClassObject>) -> String {
    strip_user_prefix(unsafe { cls.as_ref() }.name())
}

unsafe fn enum_display_name(en: ThinPtr<EnumObject>) -> String {
    strip_user_prefix(unsafe { en.as_ref() }.name())
}

#[inline]
unsafe fn decl_layout(head: &TypeHead) -> ObjectLayout {
    unsafe { (*head.declaration.addr().as_ptr().cast::<ObjectHeader>()).layout }
}

unsafe fn type_head_display_name(head: &TypeHead) -> String {
    match unsafe { decl_layout(head) } {
        ObjectLayout::Class => {
            let cls = unsafe { head.declaration.cast::<ClassObject>() };
            unsafe { class_display_name(cls) }
        }
        ObjectLayout::Enum => {
            let en = unsafe { head.declaration.cast::<EnumObject>() };
            unsafe { enum_display_name(en) }
        }
        ObjectLayout::Interface => {
            let iface = unsafe { head.declaration.cast::<InterfaceObject>() };
            strip_user_prefix(unsafe { iface.as_ref() }.name())
        }
        _ => "<unknown>".to_string(),
    }
}

fn format_literal(lit: &Literal) -> String {
    match lit {
        Literal::Int(i) => i.to_string(),
        Literal::Bigint(b) => b.to_string(),
        Literal::Float(s) => s.clone(),
        Literal::String(s) => format!("{s:?}"),
        Literal::Bool(b) => if *b { "true" } else { "false" }.to_string(),
    }
}

unsafe fn display_realized_ty(ty: &RealizedTy<TypeHead>) -> String {
    match ty {
        RealizedTy::Null => "null".to_string(),
        RealizedTy::Bool => "bool".to_string(),
        RealizedTy::Int => "int".to_string(),
        RealizedTy::Float => "float".to_string(),
        RealizedTy::String => "string".to_string(),
        RealizedTy::Uint8Array => "uint8array".to_string(),
        RealizedTy::Bigint => "bigint".to_string(),
        RealizedTy::Class(head, _)
        | RealizedTy::Enum(head)
        | RealizedTy::Interface(head, _, _)
        | RealizedTy::TypeAlias(head) => unsafe { type_head_display_name(head) },
        RealizedTy::EnumVariant(head, variant) => {
            format!("{}.{variant}", unsafe { type_head_display_name(head) })
        }
        RealizedTy::List(inner) => format!("{}[]", unsafe { display_realized_ty(inner) }),
        RealizedTy::Map { key, value } => {
            format!("map<{}, {}>", unsafe { display_realized_ty(key) }, unsafe {
                display_realized_ty(value)
            })
        }
        RealizedTy::Tuple(elems) => {
            let parts: Vec<String> = elems
                .iter()
                .map(|e| unsafe { display_realized_ty(e) })
                .collect();
            format!("({})", parts.join(", "))
        }
        RealizedTy::Union(members) => {
            let parts: Vec<String> = members
                .iter()
                .map(|m| unsafe { display_realized_ty(m) })
                .collect();
            parts.join(" | ")
        }
        RealizedTy::Literal(lit, _) => format_literal(lit),
        RealizedTy::Function { .. } => "function".to_string(),
        RealizedTy::Future(..) => "future".to_string(),
        RealizedTy::Never => "never".to_string(),
        RealizedTy::Type => "type".to_string(),
        RealizedTy::Resource => "ai.Resource".to_string(),
        RealizedTy::PromptAst => "ai.Prompt".to_string(),
        RealizedTy::Unknown => "unknown".to_string(),
    }
}

unsafe fn display_template_ty(ty: &TyTemplate, type_args: &[RealizedTy<TypeHead>]) -> String {
    match ty {
        TyTemplate::Null => "null".to_string(),
        TyTemplate::Bool => "bool".to_string(),
        TyTemplate::Int => "int".to_string(),
        TyTemplate::Float => "float".to_string(),
        TyTemplate::String => "string".to_string(),
        TyTemplate::Uint8Array => "uint8array".to_string(),
        TyTemplate::Bigint => "bigint".to_string(),
        TyTemplate::Class(qtn, _)
        | TyTemplate::Enum(qtn)
        | TyTemplate::Interface(qtn, _, _)
        | TyTemplate::TypeAlias(qtn) => strip_user_prefix(&qtn.display_name()),
        TyTemplate::EnumVariant(qtn, variant) => {
            format!("{}.{variant}", strip_user_prefix(&qtn.display_name()))
        }
        TyTemplate::TypeArgRef(idx) => type_args.get(*idx as usize).map_or_else(
            || "unknown".to_string(),
            |t| unsafe { display_realized_ty(t) },
        ),
        TyTemplate::List(inner) => {
            format!("{}[]", unsafe { display_template_ty(inner, type_args) })
        }
        TyTemplate::Map { key, value } => format!(
            "map<{}, {}>",
            unsafe { display_template_ty(key, type_args) },
            unsafe { display_template_ty(value, type_args) }
        ),
        TyTemplate::Tuple(elems) => {
            let parts: Vec<String> = elems
                .iter()
                .map(|e| unsafe { display_template_ty(e, type_args) })
                .collect();
            format!("({})", parts.join(", "))
        }
        TyTemplate::Union(members) => {
            let parts: Vec<String> = members
                .iter()
                .map(|m| unsafe { display_template_ty(m, type_args) })
                .collect();
            parts.join(" | ")
        }
        TyTemplate::Literal(lit, _) => format_literal(lit),
        TyTemplate::Function { .. } => "function".to_string(),
        TyTemplate::Future(..) => "future".to_string(),
        TyTemplate::Never => "never".to_string(),
        TyTemplate::Type => "type".to_string(),
        TyTemplate::Resource => "ai.Resource".to_string(),
        TyTemplate::PromptAst => "ai.Prompt".to_string(),
        TyTemplate::Unknown | TyTemplate::AssociatedTypeProjection { .. } => "unknown".to_string(),
    }
}

unsafe fn display_type(ty: *const TypeObject) -> String {
    if ty.is_null() {
        return "unknown".to_string();
    }
    unsafe { display_realized_ty(&(*ty).ty) }
}

unsafe fn display_csv_ty(ty: CsvTy<'_>, type_args: &[RealizedTy<TypeHead>]) -> String {
    match ty {
        CsvTy::Realized(r) => unsafe { display_realized_ty(r) },
        CsvTy::Template(t) => unsafe { display_template_ty(t, type_args) },
    }
}

fn unwrap_nullable_csv_ty<'a>(
    mut ty: CsvTy<'a>,
    type_args: &'a [RealizedTy<TypeHead>],
) -> (bool, CsvTy<'a>) {
    let mut nullable = false;
    loop {
        match ty {
            CsvTy::Realized(r) => match r {
                RealizedTy::Union(members) => {
                    let mut has_null = false;
                    let mut non_null = Vec::with_capacity(members.len());
                    for m in members {
                        if matches!(m, RealizedTy::Null) {
                            has_null = true;
                        } else {
                            non_null.push(m);
                        }
                    }
                    if has_null && non_null.len() == 1 {
                        nullable = true;
                        ty = CsvTy::Realized(non_null[0]);
                    } else {
                        return (nullable, ty);
                    }
                }
                _ => return (nullable, ty),
            },
            CsvTy::Template(t) => match t {
                TyTemplate::TypeArgRef(idx) => {
                    if let Some(resolved) = type_args.get(*idx as usize) {
                        ty = CsvTy::Realized(resolved);
                    } else {
                        return (nullable, ty);
                    }
                }
                TyTemplate::Union(members) => {
                    let mut has_null = false;
                    let mut non_null = Vec::with_capacity(members.len());
                    for m in members {
                        if matches!(m, TyTemplate::Null) {
                            has_null = true;
                        } else {
                            non_null.push(m);
                        }
                    }
                    if has_null && non_null.len() == 1 {
                        nullable = true;
                        ty = CsvTy::Template(non_null[0]);
                    } else {
                        return (nullable, ty);
                    }
                }
                _ => return (nullable, ty),
            },
        }
    }
}

unsafe fn classify_csv_ty(
    ty: CsvTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
) -> Result<CellTy, String> {
    let (nullable, base) = unwrap_nullable_csv_ty(ty, type_args);
    let target = match base {
        CsvTy::Realized(r) => match r {
            RealizedTy::String => Target::Str,
            RealizedTy::Int => Target::Int,
            RealizedTy::Bigint => Target::Bigint,
            RealizedTy::Float => Target::Float,
            RealizedTy::Bool => Target::Bool,
            RealizedTy::Enum(head) => {
                if unsafe { decl_layout(head) } != ObjectLayout::Enum {
                    return Err(format!("type `{}` is not cell-decodable", unsafe {
                        display_csv_ty(base, type_args)
                    }));
                }
                let en = unsafe { head.declaration.cast::<EnumObject>() };
                Target::Enum(en)
            }
            RealizedTy::Class(head, _) => {
                if unsafe { decl_layout(head) } != ObjectLayout::Class {
                    return Err(format!("type `{}` is not cell-decodable", unsafe {
                        display_csv_ty(base, type_args)
                    }));
                }
                let cls = unsafe { head.declaration.cast::<ClassObject>() };
                match time_class_for(cls) {
                    Some(tc) => Target::Time(tc),
                    None => {
                        return Err(format!("type `{}` is not cell-decodable", unsafe {
                            display_csv_ty(base, type_args)
                        }));
                    }
                }
            }
            _ => {
                return Err(format!("type `{}` is not cell-decodable", unsafe {
                    display_csv_ty(base, type_args)
                }));
            }
        },
        CsvTy::Template(t) => match t {
            TyTemplate::String => Target::Str,
            TyTemplate::Int => Target::Int,
            TyTemplate::Bigint => Target::Bigint,
            TyTemplate::Float => Target::Float,
            TyTemplate::Bool => Target::Bool,
            TyTemplate::Enum(qtn) => match lookup_enum_by_qtn(qtn) {
                Some(en) => Target::Enum(en),
                None => {
                    return Err(format!("type `{}` is not cell-decodable", unsafe {
                        display_csv_ty(base, type_args)
                    }));
                }
            },
            TyTemplate::Class(qtn, _) => match lookup_class_by_qtn(qtn).and_then(time_class_for) {
                Some(tc) => Target::Time(tc),
                None => {
                    return Err(format!("type `{}` is not cell-decodable", unsafe {
                        display_csv_ty(base, type_args)
                    }));
                }
            },
            _ => {
                return Err(format!("type `{}` is not cell-decodable", unsafe {
                    display_csv_ty(base, type_args)
                }));
            }
        },
    };
    Ok(CellTy { target, nullable })
}

unsafe fn classify_cell_ty(ty: *const TypeObject) -> Result<CellTy, String> {
    if ty.is_null() {
        return Err("type `unknown` is not cell-decodable".to_string());
    }
    unsafe { classify_csv_ty(CsvTy::Realized(&(*ty).ty), &[]) }
}

enum Conv {
    Ok(Value),
    Bad(String),
}

fn is_plain_int_text(t: &str) -> bool {
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit())
}

unsafe fn enum_variant_by_name(en: ThinPtr<EnumObject>, text: &str) -> Option<Value> {
    let en_ref = unsafe { en.as_ref() };
    for &ev in en_ref.variants() {
        let ev_ref = unsafe { ev.as_ref() };
        if &*ev_ref.name == text {
            return Some(Value::ptr(tag::ENUM_VARIANT, ev.addr().as_ptr()));
        }
    }
    None
}

fn convert_cell(w: &mut OSWorker, text: &str, target: Target) -> Conv {
    match target {
        Target::Str => Conv::Ok(w.alloc_string(text)),
        Target::Int => {
            if !is_plain_int_text(text) {
                return Conv::Bad(format!("cannot convert {text:?} to int"));
            }
            match text.parse::<i64>() {
                Ok(v) => Conv::Ok(Value::int(v)),
                Err(_) => Conv::Bad(format!("integer {text:?} is outside the BAML int range")),
            }
        }
        Target::Bigint => {
            if !is_plain_int_text(text) {
                return Conv::Bad(format!("cannot convert {text:?} to bigint"));
            }
            match BigInt::parse_bytes(text.as_bytes(), 10) {
                Some(b) => Conv::Ok(alloc_bigint(w, &b)),
                None => Conv::Bad(format!("cannot convert {text:?} to bigint")),
            }
        }
        Target::Float => {
            let body = text.strip_prefix(['+', '-']).unwrap_or(text);
            if body.is_empty()
                || body.eq_ignore_ascii_case("nan")
                || body.eq_ignore_ascii_case("inf")
                || body.eq_ignore_ascii_case("infinity")
            {
                return Conv::Bad(format!("cannot convert {text:?} to float"));
            }
            match text.parse::<f64>() {
                Ok(f) if f.is_finite() => Conv::Ok(Value::float(f)),
                _ => Conv::Bad(format!("cannot convert {text:?} to float")),
            }
        }
        Target::Bool => {
            if text.eq_ignore_ascii_case("true") {
                Conv::Ok(Value::bool(true))
            } else if text.eq_ignore_ascii_case("false") {
                Conv::Ok(Value::bool(false))
            } else {
                Conv::Bad(format!("cannot convert {text:?} to bool"))
            }
        }
        Target::Enum(en) => match unsafe { enum_variant_by_name(en, text) } {
            Some(v) => Conv::Ok(v),
            None => Conv::Bad(format!("{text:?} is not a variant of `{}`", unsafe {
                enum_display_name(en)
            })),
        },
        Target::Time(TimeClass::Instant) => {
            let parsed = OffsetDateTime::parse(text, &Rfc3339)
                .or_else(|_| OffsetDateTime::parse(text, &Iso8601::DEFAULT))
                .or_else(|_| OffsetDateTime::parse(text, &Rfc2822));
            match parsed {
                Ok(dt) => {
                    let ns = alloc_bigint(w, &BigInt::from(dt.unix_timestamp_nanos()));
                    Conv::Ok(alloc_baml_instance(w, "time.Instant", &[ns]))
                }
                Err(_) => Conv::Bad(format!("cannot convert {text:?} to baml.time.Instant")),
            }
        }
        Target::Time(TimeClass::PlainDate) => match Date::parse(text, DATE_FORMAT) {
            Ok(date) => Conv::Ok(alloc_baml_instance(
                w,
                "time.PlainDate",
                &[Value::int(days_since_epoch(date))],
            )),
            Err(_) => Conv::Bad(format!("cannot convert {text:?} to baml.time.PlainDate")),
        },
        Target::Time(TimeClass::PlainDateTime) => {
            match PrimitiveDateTime::parse(text, DATETIME_FORMAT) {
                Ok(dt) => {
                    let civil = dt.assume_utc().unix_timestamp_nanos();
                    let ns = alloc_bigint(w, &BigInt::from(civil));
                    Conv::Ok(alloc_baml_instance(w, "time.PlainDateTime", &[ns]))
                }
                Err(_) => Conv::Bad(format!(
                    "cannot convert {text:?} to baml.time.PlainDateTime"
                )),
            }
        }
    }
}

enum NullState {
    Data,
    Empty,
    NullValue,
}

/// Null-cell classification per BEP-060: an empty unquoted cell, or an
/// unquoted cell matching `null_values`.
fn null_cell_state(cell: &CsvCell, null_values: &[String]) -> NullState {
    if cell.quoted {
        return NullState::Data;
    }
    if cell.text.is_empty() {
        return NullState::Empty;
    }
    if null_values.iter().any(|n| n == &cell.text) {
        return NullState::NullValue;
    }
    NullState::Data
}

fn runtime_owned_target(key: &str) -> String {
    format!("`{key}` is built only by the runtime; CSV decodes into flat classes")
}

/// Decode a whole record into an instance of class `ty`.
unsafe fn decode_record_to_instance(
    w: &mut OSWorker,
    rd: &CsvRecord,
    ty: *const TypeObject,
) -> Result<Value, ErrInfo> {
    if ty.is_null() {
        return Err(ErrInfo::new(
            Kind::Options,
            "decode target `unknown` is not a class; CSV decodes into flat classes",
        ));
    }
    let RealizedTy::Class(head, type_args) = (unsafe { &(*ty).ty }) else {
        return Err(ErrInfo::new(
            Kind::Options,
            format!(
                "decode target `{}` is not a class; CSV decodes into flat classes",
                unsafe { display_type(ty) }
            ),
        ));
    };
    if unsafe { decl_layout(head) } != ObjectLayout::Class {
        return Err(ErrInfo::new(
            Kind::Options,
            format!("class `{}` not found", unsafe { display_type(ty) }),
        ));
    }
    let class = unsafe { head.declaration.cast::<ClassObject>() };
    let cls_ref = unsafe { class.as_ref() };
    let key = unsafe { class_display_name(class) };
    if cls_ref.kind().contains(ClassKind::RUST) {
        return Err(ErrInfo::new(Kind::Options, runtime_owned_target(&key)));
    }
    let fields = cls_ref.fields();
    let generic_count = usize::from(*cls_ref.type_args());

    let mark = w.root_mark();
    let mut field_roots = Vec::with_capacity(fields.len());

    for (fi, fd) in fields.iter().enumerate() {
        let fname: &str = &fd.name;
        let cell_ty = match unsafe { classify_csv_ty(CsvTy::Template(&fd.ty), type_args) } {
            Ok(ct) => ct,
            Err(msg) => {
                w.pop_roots_to(mark);
                return Err(ErrInfo::new(
                    Kind::Options,
                    format!("field `{fname}` of `{key}`: {msg}"),
                ));
            }
        };

        // Locate the cell: by header name, or positionally without headers.
        let col = match &rd.header {
            Some(h) => {
                if h.dup.contains(fname) {
                    w.pop_roots_to(mark);
                    let mut info = ErrInfo::new(
                        Kind::Header,
                        format!("column `{fname}` is duplicated in the header"),
                    )
                    .at(rd.line, rd.record);
                    info.column = Some(fname.to_string());
                    return Err(info);
                }
                match h.index.get(fname) {
                    Some(&c) => Some(c),
                    None => {
                        if cell_ty.nullable {
                            field_roots.push(w.push_root(Value::NULL));
                            continue;
                        }
                        w.pop_roots_to(mark);
                        let mut info = ErrInfo::new(
                            Kind::Header,
                            format!("no column matching non-optional field `{fname}` of `{key}`"),
                        )
                        .at(rd.line, rd.record);
                        info.column = Some(fname.to_string());
                        return Err(info);
                    }
                }
            }
            None => Some(fi),
        };

        let cell = col.and_then(|c| rd.cells.get(c));
        let column_name = rd
            .header
            .as_ref()
            .and_then(|h| col.and_then(|c| h.names.get(c)))
            .cloned();

        let make_fail = |msg: String| {
            let mut info = ErrInfo::new(Kind::Decode, msg).at(rd.line, rd.record);
            info.field = col.map(|c| c as i64);
            info.column.clone_from(&column_name);
            info
        };

        let Some(cell) = cell else {
            if cell_ty.nullable {
                field_roots.push(w.push_root(Value::NULL));
                continue;
            }
            w.pop_roots_to(mark);
            return Err(make_fail(format!(
                "missing cell for non-optional field `{fname}`"
            )));
        };

        match null_cell_state(cell, &rd.null_values) {
            NullState::Empty => {
                if cell_ty.nullable {
                    field_roots.push(w.push_root(Value::NULL));
                    continue;
                }
                if matches!(cell_ty.target, Target::Str) {
                    let s = w.alloc_string("");
                    field_roots.push(w.push_root(s));
                    continue;
                }
                w.pop_roots_to(mark);
                return Err(make_fail(format!(
                    "empty cell for non-optional field `{fname}`"
                )));
            }
            NullState::NullValue => {
                if cell_ty.nullable {
                    field_roots.push(w.push_root(Value::NULL));
                    continue;
                }
                w.pop_roots_to(mark);
                return Err(make_fail(format!(
                    "null cell ({:?}) for non-optional field `{fname}`",
                    cell.text
                )));
            }
            NullState::Data => {}
        }

        match convert_cell(w, &cell.text, cell_ty.target) {
            Conv::Ok(v) => field_roots.push(w.push_root(v)),
            Conv::Bad(msg) => {
                w.pop_roots_to(mark);
                return Err(make_fail(msg));
            }
        }
    }

    let inst_val = unsafe { w.alloc_instance(class) };
    let slots = unsafe { InstanceObject::slots_ptr_raw(inst_val.as_ptr_unchecked()) };

    for (i, &r_idx) in field_roots.iter().enumerate() {
        let v = w.get_root(r_idx);
        unsafe { (*slots.add(generic_count + i)).store_pub(v) };
    }
    w.pop_roots_to(mark);
    Ok(inst_val)
}

/// Convert one cell to `T?` per the `get<T>` / `get_at<T>` rules.
unsafe fn cell_to_optional(
    w: &mut OSWorker,
    rd: &CsvRecord,
    col: Option<usize>,
    ty: *const TypeObject,
) -> Result<Option<Value>, ErrInfo> {
    let cell_ty = match unsafe { classify_cell_ty(ty) } {
        Ok(c) => c,
        Err(msg) => return Err(ErrInfo::new(Kind::Options, msg)),
    };
    let Some(cell) = col.and_then(|c| rd.cells.get(c)) else {
        return Ok(None);
    };
    match null_cell_state(cell, &rd.null_values) {
        NullState::Empty => {
            if !cell_ty.nullable && matches!(cell_ty.target, Target::Str) {
                return Ok(Some(w.alloc_string("")));
            }
            return Ok(None);
        }
        NullState::NullValue => return Ok(None),
        NullState::Data => {}
    }
    match convert_cell(w, &cell.text, cell_ty.target) {
        Conv::Ok(v) => Ok(Some(v)),
        Conv::Bad(msg) => {
            let mut info = ErrInfo::new(Kind::Decode, msg).at(rd.line, rd.record);
            info.field = col.map(|c| c as i64);
            info.column = rd
                .header
                .as_ref()
                .and_then(|h| col.and_then(|c| h.names.get(c)))
                .cloned();
            Err(info)
        }
    }
}

// =============================================================================
// Writer Encoding
// =============================================================================

const FORMULA_TRIGGERS: [char; 11] = ['=', '+', '-', '@', '\t', '\r', '\n', '＝', '＋', '－', '＠'];

fn encode_cell_into(out: &mut String, cell: &str, o: &WriterOpts) -> Result<(), ErrInfo> {
    let mut content = Cow::Borrowed(cell);
    if o.sanitize
        && content
            .chars()
            .next()
            .is_some_and(|c| FORMULA_TRIGGERS.contains(&c))
    {
        content = Cow::Owned(format!("'{content}"));
    }
    let needs_quoting = content
        .bytes()
        .any(|b| b == o.delimiter || b == o.quote || b == b'\r' || b == b'\n');
    let quote_it = match o.style {
        QuoteStyle::All => true,
        QuoteStyle::Minimal => needs_quoting,
        QuoteStyle::Never => {
            if needs_quoting {
                return Err(ErrInfo::new(
                    Kind::Encode,
                    format!(
                        "field {content:?} requires quoting, which `quote_style: \"never\"` forbids"
                    ),
                ));
            }
            false
        }
    };
    if !quote_it {
        out.push_str(&content);
        return Ok(());
    }
    let qc = o.quote as char;
    out.push(qc);
    match o.escape {
        None => {
            for ch in content.chars() {
                if ch == qc {
                    out.push(qc);
                }
                out.push(ch);
            }
        }
        Some(e) => {
            let ec = e as char;
            for ch in content.chars() {
                if ch == qc || ch == ec {
                    out.push(ec);
                }
                out.push(ch);
            }
        }
    }
    out.push(qc);
    Ok(())
}

/// Encode one record line. Pure with respect to writer state.
fn encode_line(o: &WriterOpts, cells: &[String]) -> Result<String, ErrInfo> {
    let mut out = String::new();
    for (i, cell) in cells.iter().enumerate() {
        if i > 0 {
            out.push(o.delimiter as char);
        }
        encode_cell_into(&mut out, cell, o)?;
    }
    out.push_str(if o.crlf { "\r\n" } else { "\n" });
    Ok(out)
}

fn begin_batch(s: &WriterState) -> (String, bool) {
    if s.bom_pending {
        ('\u{FEFF}'.to_string(), true)
    } else {
        (String::new(), false)
    }
}

fn commit_batch(
    s: &mut WriterState,
    out: String,
    records: i64,
    wrote_header: bool,
    bom_consumed: bool,
) -> String {
    s.bytes_written += out.len() as i64;
    if bom_consumed {
        s.bom_pending = false;
    }
    if wrote_header {
        s.header_written = true;
    }
    s.records_written += records;
    dispatch_output(s, out)
}

fn dispatch_output(s: &mut WriterState, out: String) -> String {
    match &mut s.buffer {
        Some(buf) => {
            buf.push_str(&out);
            String::new()
        }
        None => out,
    }
}

enum CellTextErr {
    NonFinite,
    Unsupported(String),
}

fn float_cell_text(f: f64) -> Result<String, CellTextErr> {
    if !f.is_finite() {
        return Err(CellTextErr::NonFinite);
    }
    Ok(format_float(f))
}

/// Shortest round-trip float text, with a `.0` suffix for integral values so
/// the cell round-trips as a float.
fn format_float(f: f64) -> String {
    let s = format!("{f}");
    if s.contains(['.', 'e', 'E']) {
        s
    } else {
        format!("{s}.0")
    }
}

unsafe fn plaindate_cell_text(inst: Value) -> Result<String, CellTextErr> {
    let days = read_int(unsafe { read_instance_field(inst, 0) });
    let date = date_for_days(days)
        .ok_or_else(|| CellTextErr::Unsupported("PlainDate out of range".to_string()))?;
    let mut out = String::new();
    format_date_into(&mut out, date);
    Ok(out)
}

unsafe fn plaindatetime_cell_text(inst: Value) -> Result<String, CellTextErr> {
    let nanos = unsafe { read_bigint(read_instance_field(inst, 0)) };
    let dt = civil_datetime(&nanos)
        .ok_or_else(|| CellTextErr::Unsupported("PlainDateTime out of range".to_string()))?;
    let mut out = String::new();
    format_date_into(&mut out, dt.date());
    out.push('T');
    format_clock_into(
        &mut out,
        dt.hour(),
        dt.minute(),
        dt.second(),
        dt.nanosecond(),
    );
    Ok(out)
}

unsafe fn instant_cell_text(inst: Value) -> Result<String, CellTextErr> {
    let nanos = unsafe { read_bigint(read_instance_field(inst, 0)) };
    let nanos = i128::try_from(&nanos)
        .map_err(|_| CellTextErr::Unsupported("Instant out of range".to_string()))?;
    let dt = OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .map_err(|_| CellTextErr::Unsupported("Instant out of range".to_string()))?;
    dt.format(&Rfc3339)
        .map_err(|_| CellTextErr::Unsupported("Instant out of RFC 3339 range".to_string()))
}

/// Canonical cell text for a BAML value (`Value` or a typed-row field).
/// Pure read — never allocates on the GC heap.
unsafe fn value_cell_text(v: Value, null_value: &str) -> Result<String, CellTextErr> {
    match v.type_id() {
        tag::NULL => Ok(null_value.to_string()),
        tag::BOOL => Ok(if read_bool(v) { "true" } else { "false" }.to_string()),
        tag::INT => Ok(read_int(v).to_string()),
        tag::FLOAT => float_cell_text(read_float(v)),
        tag::OMITTED => Err(CellTextErr::Unsupported("omitted argument".to_string())),
        tag::SMOL_STRING | tag::STRING | tag::STRING_SLICE => {
            Ok(unsafe { read_str(v) }.unwrap_or("").to_string())
        }
        tag::BIGINT => Ok(unsafe { read_bigint(v) }.to_string()),
        tag::ENUM_VARIANT => {
            if v.as_ptr_unchecked().is_null() {
                return Err(CellTextErr::Unsupported(
                    "unresolvable enum variant".to_string(),
                ));
            }
            let ev = v.as_ptr_unchecked().cast::<EnumVariantObject>();
            Ok(unsafe { &*(*ev).name }.to_string())
        }
        tag::INSTANCE => {
            let Some(cls) = (unsafe { instance_class_ptr(v) }) else {
                return Err(CellTextErr::Unsupported(
                    "value is not representable as a CSV cell".to_string(),
                ));
            };
            match time_class_for(cls) {
                Some(TimeClass::Instant) => unsafe { instant_cell_text(v) },
                Some(TimeClass::PlainDate) => unsafe { plaindate_cell_text(v) },
                Some(TimeClass::PlainDateTime) => unsafe { plaindatetime_cell_text(v) },
                None => Err(CellTextErr::Unsupported(
                    "nested class values are not CSV cells; serialize explicitly (e.g. baml.json.stringify)"
                        .to_string(),
                )),
            }
        }
        _ => Err(CellTextErr::Unsupported(
            "value is not representable as a CSV cell".to_string(),
        )),
    }
}

fn cell_text_err_info(e: CellTextErr, context: &str) -> ErrInfo {
    match e {
        CellTextErr::NonFinite => ErrInfo::new(
            Kind::Encode,
            format!("{context}: non-finite floats (NaN, inf) cannot be written to CSV"),
        ),
        CellTextErr::Unsupported(msg) => ErrInfo::new(Kind::Options, format!("{context}: {msg}")),
    }
}

/// Field names and per-row field values for a typed row instance.
unsafe fn row_fields(row: Value) -> Result<(Vec<String>, Vec<Value>), ErrInfo> {
    let Some(cls) = (unsafe { instance_class_ptr(row) }) else {
        return Err(ErrInfo::new(
            Kind::Options,
            "write_row target is not a class instance; CSV writes flat classes",
        ));
    };
    let cls_ref = unsafe { cls.as_ref() };
    if cls_ref.kind().contains(ClassKind::RUST) {
        let cname = unsafe { class_display_name(cls) };
        return Err(ErrInfo::new(
            Kind::Options,
            format!("write_row target `{cname}` has no fields; CSV writes flat classes"),
        ));
    }
    let fields = cls_ref.fields();
    let generic_count = usize::from(*cls_ref.type_args());
    let slots = unsafe { InstanceObject::slots_ptr_raw(row.as_ptr_unchecked()) };
    let mut names = Vec::with_capacity(fields.len());
    let mut values = Vec::with_capacity(fields.len());
    for (i, fd) in fields.iter().enumerate() {
        names.push(fd.name.to_string());
        values.push(unsafe { (*slots.add(generic_count + i)).get_relaxed() });
    }
    Ok((names, values))
}

/// Encode one typed row (plus the auto-header when `header_pending`), into
/// the batch-local `out`. Pure with respect to writer state.
unsafe fn encode_typed_row(
    o: &WriterOpts,
    header_pending: &mut bool,
    out: &mut String,
    row: Value,
) -> Result<(), ErrInfo> {
    let (names, values) = unsafe { row_fields(row) }?;
    if *header_pending {
        let header_names = o.headers_override.as_deref().unwrap_or(&names);
        out.push_str(&encode_line(o, header_names)?);
        *header_pending = false;
    }
    let mut cells = Vec::with_capacity(values.len());
    for (name, val) in names.iter().zip(values) {
        let text = unsafe { value_cell_text(val, &o.null_value) }
            .map_err(|e| cell_text_err_info(e, &format!("field `{name}`")))?;
        cells.push(text);
    }
    out.push_str(&encode_line(o, &cells)?);
    Ok(())
}

// =============================================================================
// Markdown Rendering
// =============================================================================

fn md_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '|' => out.push_str("\\|"),
            '\n' | '\r' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn format_float_md(f: f64) -> String {
    if f.is_nan() {
        "NaN".to_string()
    } else if f.is_infinite() {
        if f > 0.0 { "inf" } else { "-inf" }.to_string()
    } else {
        format_float(f)
    }
}

unsafe fn md_value_text(w: &mut OSWorker, v: Value, json_fallback: bool) -> String {
    if v.type_id() == tag::FLOAT {
        return format_float_md(read_float(v));
    }
    match unsafe { value_cell_text(v, "") } {
        Ok(t) => t,
        Err(_) => {
            if json_fallback {
                if let Ok(json) = unsafe { stringify_json_value_structural(w, v, ptr::null()) } {
                    return json;
                }
            }
            "<unrepresentable>".to_string()
        }
    }
}

fn render_markdown(headers: &[String], rows: &[Vec<String>], total_rows: usize) -> String {
    let mut out = String::new();
    out.push('|');
    for h in headers {
        out.push(' ');
        out.push_str(&md_escape(h));
        out.push_str(" |");
    }
    out.push('\n');
    out.push('|');
    for _ in headers {
        out.push_str(" --- |");
    }
    for row in rows {
        out.push('\n');
        out.push('|');
        for cell in row {
            out.push(' ');
            out.push_str(&md_escape(cell));
            out.push_str(" |");
        }
    }
    if total_rows > rows.len() {
        let _ = write!(out, "\n… ({} more rows)", total_rows - rows.len());
    }
    out
}

// =============================================================================
// Exported C-ABI Methods: `baml.csv.Record` (4)
// =============================================================================

/// `baml.csv.Record.fields(self) -> string[] throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Record_6_fields")]
pub unsafe extern "C" fn csv_record_fields(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let res = match unsafe { record_arc(rec) } {
        Some(rd) => {
            let texts: Vec<&str> = rd.cells.iter().map(|c| c.text.as_str()).collect();
            alloc_string_array(w, &texts)
        }
        None => alloc_string_array::<&str>(w, &[]),
    };
    unsafe { write_out(out, res) };
}

/// `baml.csv.Record.length(self) -> int throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Record_6_length")]
pub unsafe extern "C" fn csv_record_length(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let rec = unsafe { arg(argv, 0) };
    let len = unsafe { record_arc(rec) }.map_or(0, |rd| rd.cells.len() as i64);
    unsafe { write_out(out, Value::int(len)) };
}

/// `baml.csv.Record.position(self) -> Position throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Record_8_position")]
pub unsafe extern "C" fn csv_record_position(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let (byte, line, record) =
        unsafe { record_arc(rec) }.map_or((0, 1, 0), |rd| (rd.byte, rd.line, rd.record));
    let pos = alloc_baml_instance(
        w,
        "csv.Position",
        &[Value::int(byte), Value::int(line), Value::int(record)],
    );
    unsafe { write_out(out, pos) };
}

/// `baml.csv.Record.to_map(self) -> map<string, string> throws Error`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Record_7_to_umap")]
pub unsafe extern "C" fn csv_record_to_map(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let Some(rd) = (unsafe { record_arc(rec) }) else {
        let info = ErrInfo::new(
            Kind::Header,
            "to_map requires headers (has_header = true or the headers option)",
        );
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let Some(header) = &rd.header else {
        let info = ErrInfo::new(
            Kind::Header,
            "to_map requires headers (has_header = true or the headers option)",
        )
        .at(rd.line, rd.record);
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    if !header.dup.is_empty() {
        let dup = header
            .names
            .iter()
            .find(|n| header.dup.contains(*n))
            .cloned()
            .unwrap_or_default();
        let mut info = ErrInfo::new(
            Kind::Header,
            format!("to_map requires unique headers; `{dup}` is duplicated"),
        )
        .at(rd.line, rd.record);
        info.column = Some(dup);
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    }

    let mark = w.root_mark();
    let mut rooted = Vec::with_capacity(header.names.len());
    for (i, name) in header.names.iter().enumerate() {
        let text = rd.cells.get(i).map_or("", |c| c.text.as_str());
        let sv = w.alloc_string(text);
        rooted.push((name.clone(), w.push_root(sv)));
    }
    let pairs: Vec<(String, Value)> = rooted
        .into_iter()
        .map(|(k, r)| (k, w.get_root(r)))
        .collect();
    let map_val = alloc_string_keyed_map(w, pairs);
    w.pop_roots_to(mark);
    unsafe { write_out(out, map_val) };
}

// =============================================================================
// Exported C-ABI Methods: `baml.csv.Reader` (9)
// =============================================================================

/// `baml.csv.Reader.skipped(self) -> Error[] throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_7_skipped")]
pub unsafe extern "C" fn csv_reader_skipped(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let reader = unsafe { arg(argv, 0) };
    let Some(st) = (unsafe { reader_state_of(reader) }) else {
        let arr = alloc_value_array(w, &[]);
        unsafe { write_out(out, arr) };
        return;
    };
    let infos: Vec<ErrInfo> = st.lock().skipped.clone();
    let mark = w.root_mark();
    let mut roots = Vec::with_capacity(infos.len());
    for info in &infos {
        let ev = error_value(w, info);
        roots.push(w.push_root(ev));
    }
    let vals: Vec<Value> = roots.into_iter().map(|r| w.get_root(r)).collect();
    let arr = alloc_value_array(w, &vals);
    w.pop_roots_to(mark);
    unsafe { write_out(out, arr) };
}

/// `baml.csv.Reader.skipped_count(self) -> int throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_14_skipped_ucount")]
pub unsafe extern "C" fn csv_reader_skipped_count(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let reader = unsafe { arg(argv, 0) };
    let count = unsafe { reader_state_of(reader) }.map_or(0, |st| st.lock().skipped_count);
    unsafe { write_out(out, Value::int(count)) };
}

/// `baml.csv.Reader.position(self) -> Position throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_8_position")]
pub unsafe extern "C" fn csv_reader_position(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let reader = unsafe { arg(argv, 0) };
    let (byte, line, record) = unsafe { reader_state_of(reader) }.map_or((0, 1, 0), |st| {
        let s = st.lock();
        (s.byte, s.line, s.record)
    });
    let pos = alloc_baml_instance(
        w,
        "csv.Position",
        &[Value::int(byte), Value::int(line), Value::int(record)],
    );
    unsafe { write_out(out, pos) };
}

/// `baml.csv.Reader._poll(self) -> Record | _Skip | _NeedData | root.iter.Done throws Error`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_6__upoll")]
pub unsafe extern "C" fn csv_reader_poll(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let reader = unsafe { arg(argv, 0) };
    let Some(st) = (unsafe { reader_state_of(reader) }) else {
        throw_err(w, &ErrInfo::new(Kind::Closed, "reader is closed"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let polled = {
        let mut s = st.lock();
        poll_record(&mut s)
    };
    let res = match polled {
        Ok(Polled::NeedData) => need_data_value(w),
        Ok(Polled::Done) => done_value(w),
        Ok(Polled::Skipped(info)) => skip_value(w, &info),
        Ok(Polled::Rec(rd)) => alloc_baml_rust_class(w, "csv.Record", rd),
        Err(info) => {
            throw_err(w, &info);
            Value::NULL
        }
    };
    unsafe { write_out(out, res) };
}

/// `baml.csv.Reader._poll_headers(self) -> _Headers | _NeedData throws Error`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_15__upoll_uheaders")]
pub unsafe extern "C" fn csv_reader_poll_headers(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let reader = unsafe { arg(argv, 0) };
    let Some(st) = (unsafe { reader_state_of(reader) }) else {
        throw_err(w, &ErrInfo::new(Kind::Closed, "reader is closed"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let polled = {
        let mut s = st.lock();
        poll_headers(&mut s)
    };
    let res = match polled {
        Ok(HeadersPolled::NeedData) => need_data_value(w),
        Ok(HeadersPolled::Ready(names)) => {
            let names_val = match names {
                None => Value::NULL,
                Some(ns) => alloc_string_array(w, &ns),
            };
            alloc_baml_instance(w, "csv._Headers", &[names_val])
        }
        Err(info) => {
            throw_err(w, &info);
            Value::NULL
        }
    };
    unsafe { write_out(out, res) };
}

/// `baml.csv.Reader._feed(self, chunk: uint8array) -> null throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_6__ufeed")]
pub unsafe extern "C" fn csv_reader_feed(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let reader = unsafe { arg(argv, 0) };
    let chunk = unsafe { arg(argv, 1) };
    if let Some(st) = unsafe { reader_state_of(reader) } {
        if let Some(bytes) = unsafe { read_bytes_slice(chunk) } {
            st.lock().buf.extend_from_slice(bytes);
        }
    }
    unsafe { write_out(out, Value::NULL) };
}

/// `baml.csv.Reader._feed_eof(self) -> null throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_11__ufeed_ueof")]
pub unsafe extern "C" fn csv_reader_feed_eof(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let reader = unsafe { arg(argv, 0) };
    if let Some(st) = unsafe { reader_state_of(reader) } {
        st.lock().eof = true;
    }
    unsafe { write_out(out, Value::NULL) };
}

/// `baml.csv.Reader._mark_closed(self) -> null throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_14__umark_uclosed")]
pub unsafe extern "C" fn csv_reader_mark_closed(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let reader = unsafe { arg(argv, 0) };
    if let Some(st) = unsafe { reader_state_of(reader) } {
        st.lock().closed = true;
    }
    unsafe { write_out(out, Value::NULL) };
}

/// `baml.csv.Reader._mark_exhausted(self) -> null throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Reader_17__umark_uexhausted")]
pub unsafe extern "C" fn csv_reader_mark_exhausted(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let reader = unsafe { arg(argv, 0) };
    if let Some(st) = unsafe { reader_state_of(reader) } {
        st.lock().finished = true;
    }
    unsafe { write_out(out, Value::NULL) };
}

// =============================================================================
// Exported C-ABI Methods: `baml.csv.Writer` (6)
// =============================================================================

/// `baml.csv.Writer.records_written(self) -> int throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Writer_16_records_uwritten")]
pub unsafe extern "C" fn csv_writer_records_written(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let writer = unsafe { arg(argv, 0) };
    let count = unsafe { writer_state_of(writer) }.map_or(0, |st| st.lock().records_written);
    unsafe { write_out(out, Value::int(count)) };
}

/// `baml.csv.Writer.text(self) -> string throws Error`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Writer_4_text")]
pub unsafe extern "C" fn csv_writer_text(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let writer = unsafe { arg(argv, 0) };
    let text = unsafe { writer_state_of(writer) }.and_then(|st| st.lock().buffer.clone());
    match text {
        Some(t) => {
            let sv = w.alloc_string(&t);
            unsafe { write_out(out, sv) };
        }
        None => {
            let info = ErrInfo::new(
                Kind::Options,
                "text() is only available on buffer writers (baml.csv.buffer)",
            );
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv.Writer._encode_record(self, record: Value[]) -> string throws Error`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Writer_16__uencode_urecord")]
pub unsafe extern "C" fn csv_writer_encode_record(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let writer = unsafe { arg(argv, 0) };
    let record_val = unsafe { arg(argv, 1) };
    let Some(st) = (unsafe { writer_state_of(writer) }) else {
        throw_err(w, &ErrInfo::new(Kind::Closed, "writer is closed"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let record = unsafe { read_value_array(record_val) };
    let encoded = {
        let mut s = st.lock();
        if s.closed {
            Err(ErrInfo::new(Kind::Closed, "writer is closed"))
        } else {
            let mut cells = Vec::with_capacity(record.len());
            let mut cell_err = None;
            for (i, &v) in record.iter().enumerate() {
                match unsafe { value_cell_text(v, &s.opts.null_value) } {
                    Ok(t) => cells.push(t),
                    Err(e) => {
                        cell_err = Some(cell_text_err_info(e, &format!("record field {i}")));
                        break;
                    }
                }
            }
            if let Some(info) = cell_err {
                Err(info)
            } else {
                let (mut batch, bom_consumed) = begin_batch(&s);
                match encode_line(&s.opts, &cells) {
                    Ok(line) => {
                        batch.push_str(&line);
                        Ok(commit_batch(&mut s, batch, 1, false, bom_consumed))
                    }
                    Err(info) => Err(info),
                }
            }
        }
    };
    match encoded {
        Ok(text) => {
            let sv = w.alloc_string(&text);
            unsafe { write_out(out, sv) };
        }
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv.Writer._encode_header(self, names: string[]) -> string throws Error`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Writer_16__uencode_uheader")]
pub unsafe extern "C" fn csv_writer_encode_header(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let writer = unsafe { arg(argv, 0) };
    let names_val = unsafe { arg(argv, 1) };
    let Some(st) = (unsafe { writer_state_of(writer) }) else {
        throw_err(w, &ErrInfo::new(Kind::Closed, "writer is closed"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let name_texts = unsafe { read_string_array(names_val) };
    let encoded = {
        let mut s = st.lock();
        if s.closed {
            Err(ErrInfo::new(Kind::Closed, "writer is closed"))
        } else if s.records_written > 0 {
            Err(ErrInfo::new(
                Kind::Header,
                "cannot write a header after data records",
            ))
        } else {
            let (mut batch, bom_consumed) = begin_batch(&s);
            match encode_line(&s.opts, &name_texts) {
                Ok(line) => {
                    batch.push_str(&line);
                    Ok(commit_batch(&mut s, batch, 0, true, bom_consumed))
                }
                Err(info) => Err(info),
            }
        }
    };
    match encoded {
        Ok(text) => {
            let sv = w.alloc_string(&text);
            unsafe { write_out(out, sv) };
        }
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv.Writer._bytes_written(self) -> int throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Writer_16__ubytes_uwritten")]
pub unsafe extern "C" fn csv_writer_bytes_written(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let writer = unsafe { arg(argv, 0) };
    let bytes = unsafe { writer_state_of(writer) }.map_or(0, |st| st.lock().bytes_written);
    unsafe { write_out(out, Value::int(bytes)) };
}

/// `baml.csv.Writer._mark_closed(self) -> null throws never`
#[unsafe(export_name = "__baml_rust_M_4_baml_1_3_csv_6_Writer_14__umark_uclosed")]
pub unsafe extern "C" fn csv_writer_mark_closed(
    _worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let writer = unsafe { arg(argv, 0) };
    if let Some(st) = unsafe { writer_state_of(writer) } {
        st.lock().closed = true;
    }
    unsafe { write_out(out, Value::NULL) };
}

// =============================================================================
// Exported C-ABI Namespace Functions: `baml.csv.*` (11)
// =============================================================================

/// `baml.csv._reader(source: string | uint8array | root.fs.File, options: ReaderOptions?, owns_file: bool) -> Reader throws Error`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_8__ureader")]
pub unsafe extern "C" fn csv_reader_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let source = unsafe { arg(argv, 0) };
    let options = unsafe { arg(argv, 1) };
    let owns_file = read_bool(unsafe { arg(argv, 2) });

    let opts = match unsafe { parse_reader_options(options) } {
        Ok(o) => o,
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };
    let on_skip_raw = if is_absent(options) {
        Value::NULL
    } else {
        unsafe { opt_field(options, "on_skip") }
    };
    let on_skip = if is_absent(on_skip_raw) {
        Value::NULL
    } else {
        on_skip_raw
    };

    let (initial, eof, file) = if matches!(
        source.type_id(),
        tag::SMOL_STRING | tag::STRING | tag::STRING_SLICE
    ) {
        let bytes = unsafe { read_string_bytes(source) }.unwrap_or(&[]).to_vec();
        (bytes, true, Value::NULL)
    } else if source.type_id() == tag::BYTES {
        (unsafe { read_bytes_vec(source) }, true, Value::NULL)
    } else if unsafe { is_fs_file(source) } {
        (Vec::new(), false, source)
    } else {
        let info = ErrInfo::new(
            Kind::Options,
            "reader source must be a string, uint8array, or baml.fs.File",
        );
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    };

    let state = ReaderState::new(opts, initial, eof);
    let mark = w.root_mark();
    let r_file = w.push_root(file);
    let r_on_skip = w.push_root(on_skip);
    let state_val = alloc_baml_rust_class(w, "csv._ReaderState", Mutex::new(state));
    let cur_file = w.get_root(r_file);
    let cur_on_skip = w.get_root(r_on_skip);
    let reader_val = alloc_baml_instance(
        w,
        "csv.Reader",
        &[
            state_val,
            cur_file,
            cur_on_skip,
            Value::bool(owns_file && !cur_file.is_null()),
        ],
    );
    w.pop_roots_to(mark);
    unsafe { write_out(out, reader_val) };
}

/// `baml.csv._writer(file: root.fs.File, options: WriterOptions?, owns_file: bool) -> Writer throws Error`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_8__uwriter")]
pub unsafe extern "C" fn csv_writer_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let file = unsafe { arg(argv, 0) };
    let options = unsafe { arg(argv, 1) };
    let owns_file = read_bool(unsafe { arg(argv, 2) });

    let opts = match unsafe { parse_writer_options(options) } {
        Ok(o) => o,
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };

    let mark = w.root_mark();
    let r_file = w.push_root(file);
    let state_val = alloc_baml_rust_class(
        w,
        "csv._WriterState",
        Mutex::new(WriterState::new(opts, false)),
    );
    let cur_file = w.get_root(r_file);
    let writer_val = alloc_baml_instance(
        w,
        "csv.Writer",
        &[state_val, cur_file, Value::bool(owns_file)],
    );
    w.pop_roots_to(mark);
    unsafe { write_out(out, writer_val) };
}

/// `baml.csv._buffer(options: WriterOptions?) -> Writer throws Error`
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_8__ubuffer")]
pub unsafe extern "C" fn csv_buffer_new(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let options = unsafe { arg(argv, 0) };

    let opts = match unsafe { parse_writer_options(options) } {
        Ok(o) => o,
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
            return;
        }
    };

    let state_val = alloc_baml_rust_class(
        w,
        "csv._WriterState",
        Mutex::new(WriterState::new(opts, true)),
    );
    let writer_val = alloc_baml_instance(
        w,
        "csv.Writer",
        &[state_val, Value::NULL, Value::bool(false)],
    );
    unsafe { write_out(out, writer_val) };
}

/// `baml.csv._validate_columns<T>(r: Reader) -> void throws Error`
///
/// `argv = [r, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_19__uvalidate_ucolumns")]
pub unsafe extern "C" fn csv_validate_columns(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let reader = unsafe { arg(argv, 0) };
    let ty = read_type_arg(unsafe { arg(argv, 1) });

    if ty.is_null() {
        let info = ErrInfo::new(
            Kind::Options,
            "rows target `unknown` is not a class; CSV decodes into flat classes",
        );
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    }

    let RealizedTy::Class(head, type_args) = (unsafe { &(*ty).ty }) else {
        let info = ErrInfo::new(
            Kind::Options,
            format!(
                "rows target `{}` is not a class; CSV decodes into flat classes",
                unsafe { display_type(ty) }
            ),
        );
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    };

    if unsafe { decl_layout(head) } != ObjectLayout::Class {
        let info = ErrInfo::new(
            Kind::Options,
            format!("`{}` is not a class", unsafe { display_type(ty) }),
        );
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    }

    let cls = unsafe { head.declaration.cast::<ClassObject>() };
    let cls_ref = unsafe { cls.as_ref() };
    let key = unsafe { class_display_name(cls) };
    if cls_ref.kind().contains(ClassKind::RUST) {
        let info = ErrInfo::new(Kind::Options, runtime_owned_target(&key));
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    }

    let header = unsafe { reader_state_of(reader) }.and_then(|st| st.lock().header.clone());

    for fd in cls_ref.fields() {
        let fname: &str = &fd.name;
        let cell_ty = match unsafe { classify_csv_ty(CsvTy::Template(&fd.ty), type_args) } {
            Ok(c) => c,
            Err(msg) => {
                let info =
                    ErrInfo::new(Kind::Options, format!("field `{fname}` of `{key}`: {msg}"));
                throw_err(w, &info);
                unsafe { write_out(out, Value::NULL) };
                return;
            }
        };
        if let Some(h) = &header {
            if h.dup.contains(fname) {
                let mut info = ErrInfo::new(
                    Kind::Header,
                    format!("column `{fname}` is duplicated in the header"),
                );
                info.column = Some(fname.to_string());
                throw_err(w, &info);
                unsafe { write_out(out, Value::NULL) };
                return;
            }
            if !cell_ty.nullable && !h.index.contains_key(fname) {
                let mut info = ErrInfo::new(
                    Kind::Header,
                    format!("no column matching non-optional field `{fname}` of `{key}`"),
                );
                info.column = Some(fname.to_string());
                throw_err(w, &info);
                unsafe { write_out(out, Value::NULL) };
                return;
            }
        }
    }

    unsafe { write_out(out, Value::NULL) };
}

/// `baml.csv._try_decode<T>(rec: Record, r: Reader) -> T | _Skip throws Error`
///
/// `argv = [rec, r, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_13__utry_udecode")]
pub unsafe extern "C" fn csv_try_decode(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let reader = unsafe { arg(argv, 1) };
    let ty = read_type_arg(unsafe { arg(argv, 2) });

    let Some(rd) = (unsafe { record_arc(rec) }) else {
        throw_err(w, &ErrInfo::new(Kind::Decode, "invalid CSV record handle"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let reader_st = unsafe { reader_state_of(reader) };

    match unsafe { decode_record_to_instance(w, &rd, ty) } {
        Ok(v) => unsafe { write_out(out, v) },
        Err(info) => {
            let skip = info.kind == Kind::Decode
                && reader_st.as_ref().is_some_and(|st| {
                    let mut s = st.lock();
                    if s.opts.skip_on_error {
                        s.register_skip(&info);
                        true
                    } else {
                        false
                    }
                });
            if skip {
                let sv = skip_value(w, &info);
                unsafe { write_out(out, sv) };
            } else {
                throw_err(w, &info);
                unsafe { write_out(out, Value::NULL) };
            }
        }
    }
}

/// `baml.csv._decode_record<T>(rec: Record) -> T throws Error`
///
/// `argv = [rec, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_16__udecode_urecord")]
pub unsafe extern "C" fn csv_decode_record(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let ty = read_type_arg(unsafe { arg(argv, 1) });

    let Some(rd) = (unsafe { record_arc(rec) }) else {
        throw_err(w, &ErrInfo::new(Kind::Decode, "invalid CSV record handle"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };

    match unsafe { decode_record_to_instance(w, &rd, ty) } {
        Ok(v) => unsafe { write_out(out, v) },
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv._cell_by_name<T>(rec: Record, column: string) -> T? throws Error`
///
/// `argv = [rec, column, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_16__ucell_uby_uname")]
pub unsafe extern "C" fn csv_cell_by_name(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let column_val = unsafe { arg(argv, 1) };
    let ty = read_type_arg(unsafe { arg(argv, 2) });

    let Some(rd) = (unsafe { record_arc(rec) }) else {
        throw_err(w, &ErrInfo::new(Kind::Decode, "invalid CSV record handle"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let Some(header) = &rd.header else {
        let info = ErrInfo::new(
            Kind::Header,
            "get(column) requires headers (has_header = true or the headers option); use get_at for positional access",
        )
        .at(rd.line, rd.record);
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let name = unsafe { read_str_owned(column_val) };
    if header.dup.contains(&name) {
        let mut info = ErrInfo::new(
            Kind::Header,
            format!("column `{name}` is duplicated in the header"),
        )
        .at(rd.line, rd.record);
        info.column = Some(name);
        throw_err(w, &info);
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    let col = header.index.get(&name).copied();
    if col.is_none() {
        unsafe { write_out(out, Value::NULL) };
        return;
    }
    match unsafe { cell_to_optional(w, &rd, col, ty) } {
        Ok(Some(v)) => unsafe { write_out(out, v) },
        Ok(None) => unsafe { write_out(out, Value::NULL) },
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv._cell_by_index<T>(rec: Record, index: int) -> T? throws Error`
///
/// `argv = [rec, index, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_17__ucell_uby_uindex")]
pub unsafe extern "C" fn csv_cell_by_index(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rec = unsafe { arg(argv, 0) };
    let index = read_int(unsafe { arg(argv, 1) });
    let ty = read_type_arg(unsafe { arg(argv, 2) });

    let Some(rd) = (unsafe { record_arc(rec) }) else {
        throw_err(w, &ErrInfo::new(Kind::Decode, "invalid CSV record handle"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };
    let col = usize::try_from(index).ok();
    match unsafe { cell_to_optional(w, &rd, col, ty) } {
        Ok(Some(v)) => unsafe { write_out(out, v) },
        Ok(None) => unsafe { write_out(out, Value::NULL) },
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv._encode_row<T>(w: Writer, row: T) -> string throws Error`
///
/// `argv = [w, row, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_13__uencode_urow")]
pub unsafe extern "C" fn csv_encode_row(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let writer = unsafe { arg(argv, 0) };
    let row = unsafe { arg(argv, 1) };

    let Some(st) = (unsafe { writer_state_of(writer) }) else {
        throw_err(w, &ErrInfo::new(Kind::Closed, "writer is closed"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };

    let encoded = {
        let mut s = st.lock();
        if s.closed {
            Err(ErrInfo::new(Kind::Closed, "writer is closed"))
        } else {
            let (mut batch, bom_consumed) = begin_batch(&s);
            let mut header_pending = s.opts.auto_header && !s.header_written;
            let header_was_pending = header_pending;
            match unsafe { encode_typed_row(&s.opts, &mut header_pending, &mut batch, row) } {
                Ok(()) => {
                    let wrote_header = header_was_pending && !header_pending;
                    Ok(commit_batch(&mut s, batch, 1, wrote_header, bom_consumed))
                }
                Err(info) => Err(info),
            }
        }
    };

    match encoded {
        Ok(text) => {
            let sv = w.alloc_string(&text);
            unsafe { write_out(out, sv) };
        }
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv._encode_rows<T>(w: Writer, rows: T[]) -> string throws Error`
///
/// `argv = [w, rows, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_14__uencode_urows")]
pub unsafe extern "C" fn csv_encode_rows(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let writer = unsafe { arg(argv, 0) };
    let rows_val = unsafe { arg(argv, 1) };

    let Some(st) = (unsafe { writer_state_of(writer) }) else {
        throw_err(w, &ErrInfo::new(Kind::Closed, "writer is closed"));
        unsafe { write_out(out, Value::NULL) };
        return;
    };

    let rows = unsafe { read_value_array(rows_val) };
    let encoded = {
        let mut s = st.lock();
        if s.closed {
            Err(ErrInfo::new(Kind::Closed, "writer is closed"))
        } else {
            let (mut batch, bom_consumed) = begin_batch(&s);
            let mut header_pending = s.opts.auto_header && !s.header_written;
            let header_was_pending = header_pending;
            let mut records: i64 = 0;
            let mut err = None;
            for &row in &rows {
                match unsafe { encode_typed_row(&s.opts, &mut header_pending, &mut batch, row) } {
                    Ok(()) => records += 1,
                    Err(info) => {
                        err = Some(info);
                        break;
                    }
                }
            }
            if let Some(info) = err {
                Err(info)
            } else {
                let wrote_header = header_was_pending && !header_pending;
                Ok(commit_batch(
                    &mut s,
                    batch,
                    records,
                    wrote_header,
                    bom_consumed,
                ))
            }
        }
    };

    match encoded {
        Ok(text) => {
            let sv = w.alloc_string(&text);
            unsafe { write_out(out, sv) };
        }
        Err(info) => {
            throw_err(w, &info);
            unsafe { write_out(out, Value::NULL) };
        }
    }
}

/// `baml.csv._to_markdown<T>(rows: T[], max_rows: int) -> string throws never`
///
/// `argv = [rows, max_rows, TypeObject(T)]`.
#[unsafe(export_name = "__baml_rust_F_4_baml_1_3_csv_14__uto_umarkdown")]
pub unsafe extern "C" fn csv_to_markdown(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let rows_val = unsafe { arg(argv, 0) };
    let max_rows = read_int(unsafe { arg(argv, 1) });
    let ty = read_type_arg(unsafe { arg(argv, 2) });

    let rows = unsafe { read_value_array(rows_val) };
    let total_rows = rows.len();
    let max = usize::try_from(max_rows).unwrap_or(0);
    let take_count = total_rows.min(max);

    let class_headers: Option<Vec<String>> = if !ty.is_null() {
        match unsafe { &(*ty).ty } {
            RealizedTy::Class(head, _) if unsafe { decl_layout(head) } == ObjectLayout::Class => {
                let cls = unsafe { head.declaration.cast::<ClassObject>() };
                let cls_ref = unsafe { cls.as_ref() };
                if cls_ref.kind().contains(ClassKind::RUST) {
                    Some(Vec::new())
                } else {
                    Some(
                        cls_ref
                            .fields()
                            .iter()
                            .map(|f| f.name.to_string())
                            .collect(),
                    )
                }
            }
            _ => None,
        }
    } else {
        None
    };

    // Root all rows we will inspect so JSON fallback allocations cannot
    // invalidate row pointers.
    let mark = w.root_mark();
    let mut row_roots = Vec::with_capacity(take_count);
    for &row in rows.iter().take(take_count) {
        row_roots.push(w.push_root(row));
    }

    let (headers, row_cells): (Vec<String>, Vec<Vec<String>>) = match class_headers {
        Some(headers) => {
            let mut cells = Vec::with_capacity(take_count);
            for &r_row in &row_roots {
                let cur_row = w.get_root(r_row);
                if cur_row.type_id() == tag::INSTANCE && !cur_row.as_ptr_unchecked().is_null() {
                    let mut row_texts = Vec::with_capacity(headers.len());
                    for i in 0..headers.len() {
                        let live_row = w.get_root(r_row);
                        let fv = unsafe { read_instance_field(live_row, i) };
                        row_texts.push(unsafe { md_value_text(w, fv, true) });
                    }
                    cells.push(row_texts);
                } else {
                    cells.push(vec!["<unrepresentable>".to_string(); headers.len()]);
                }
            }
            (headers, cells)
        }
        None => {
            let mut cells = Vec::with_capacity(take_count);
            for &r_row in &row_roots {
                let cur_row = w.get_root(r_row);
                cells.push(vec![unsafe { md_value_text(w, cur_row, false) }]);
            }
            (vec!["value".to_string()], cells)
        }
    };

    w.pop_roots_to(mark);
    let rendered = render_markdown(&headers, &row_cells, total_rows);
    let sv = w.alloc_string(&rendered);
    unsafe { write_out(out, sv) };
}
