#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::struct_excessive_bools,
    clippy::cast_possible_wrap,
    clippy::result_large_err,
    clippy::used_underscore_items
)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::csv::Record {
        type Marker = crate::bindings::csv::Record::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::csv::_ReaderState {
        type Marker = crate::bindings::csv::_ReaderState::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::csv::_WriterState {
        type Marker = crate::bindings::csv::_WriterState::Instance;
    }
}

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt::Write as _,
    ptr::NonNull,
    sync::Arc,
};

use baml_native_rt::{
    __glue::{self, RawVal},
    Array, Bytes, Map,
    baml_type::{Literal, Name, QualifiedTypeName, RealizedTy, TyTemplate},
};
use bex2_heap_types::{
    ClassKind, ClassObject, EnumObject, EnumVariantObject, InstanceObject, InterfaceObject,
    LangPackage, ObjectHeader, ObjectLayout, PackageKind, PackageObject, RustInstanceObject,
    ThinPtr, TypeHead, TypeObject,
};
use num_bigint::BigInt;
use parking_lot::Mutex;
use time::{
    Date, OffsetDateTime, PrimitiveDateTime,
    format_description::well_known::{Iso8601, Rfc2822, Rfc3339},
    macros::{date, format_description},
};

use crate::bindings::{
    Any, Gc, GcThrow, Panic, Root, Str, Type,
    csv::{
        _Headers, _NeedData, _ReaderState as ReaderStateMod, _Skip, _WriterState as WriterStateMod,
        Error, ErrorKind, Position, Reader, ReaderOptions, Record as RecordMod, Writer,
        WriterOptions,
    },
    fs::File,
    iter::Done,
    time::{
        Instant as TimeInstant, PlainDate as TimePlainDate, PlainDateTime as TimePlainDateTime,
    },
};

pub struct Natives;

pub mod csv {
    use parking_lot::Mutex;

    use super::{CsvRecord, ReaderState, WriterState};

    pub struct Record(pub(crate) CsvRecord);
    pub struct _ReaderState(pub(crate) Mutex<ReaderState>);
    pub struct _WriterState(pub(crate) Mutex<WriterState>);
}

// =============================================================================
// Plain-Rust CSV State Types
// =============================================================================

/// Plain-Rust mirror of `baml.csv.Error`, safe to retain in a reader's state
/// without holding GC heap pointers.
#[derive(Clone, Debug)]
struct ErrInfo {
    kind: ErrorKind,
    message: String,
    line: Option<i64>,
    record: Option<i64>,
    field: Option<i64>,
    column: Option<String>,
    expected: Option<i64>,
    found: Option<i64>,
}

impl ErrInfo {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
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

    const fn at(mut self, line: i64, record: i64) -> Self {
        self.line = Some(line);
        self.record = Some(record);
        self
    }

    fn to_owned_error(&self) -> Error::Owned {
        Error::Owned {
            kind: self.kind,
            message: self.message.clone(),
            line: self.line,
            record: self.record,
            field: self.field,
            column: self.column.clone(),
            expected: self.expected,
            found: self.found,
        }
    }
}

/// A CSV header row, shared by every record a reader produces after it.
#[derive(Debug)]
struct CsvHeader {
    names: Vec<String>,
    /// First index per name.
    #[allow(dead_code)]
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
pub(crate) struct CsvRecord {
    cells: Vec<CsvCell>,
    header: Option<Arc<CsvHeader>>,
    #[allow(dead_code)]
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
pub(crate) struct ReaderState {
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

pub(crate) struct WriterState {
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
// Class Allocation & Heap Inspection Helpers
// =============================================================================

fn throw_info<'s>(gc: &mut Gc<'s>, info: &ErrInfo) -> GcThrow<'s, Root<'s, Error::Instance>> {
    GcThrow::Error(gc.alloc_owned(info.to_owned_error()))
}

#[inline]
fn is_absent(v: RawVal) -> bool {
    v.is_null() || v.is_omitted()
}

#[allow(unsafe_code)]
fn instance_class(val: RawVal) -> Option<ThinPtr<ClassObject>> {
    match __glue::value_layout(val)? {
        ObjectLayout::Instance => {
            let ptr = val.as_ptr()?;
            let nn = NonNull::new(ptr.addr().as_ptr().cast::<()>())?;
            // SAFETY: layout was checked to be `ObjectLayout::Instance`.
            let inst = unsafe { ThinPtr::<InstanceObject>::from_addr(nn) };
            Some(unsafe { *inst.as_ref().class() })
        }
        ObjectLayout::RustInstance => {
            let ptr = val.as_ptr()?;
            let nn = NonNull::new(ptr.addr().as_ptr().cast::<()>())?;
            // SAFETY: layout was checked to be `ObjectLayout::RustInstance`.
            let inst = unsafe { ThinPtr::<RustInstanceObject>::from_addr(nn) };
            Some(unsafe { *inst.as_ref().class() })
        }
        _ => None,
    }
}

#[allow(unsafe_code)]
fn is_baml_class(cls: ThinPtr<ClassObject>, ns: &str, name: &str) -> bool {
    // SAFETY: `cls` points to a live static `ClassObject`.
    let cls_ref = unsafe { cls.as_ref() };
    let Some(pkg_ptr) = *cls_ref.package() else {
        return false;
    };
    let pkg = unsafe { pkg_ptr.as_ref() };
    let is_baml = matches!(pkg.kind, PackageKind::Language(LangPackage::Baml))
        || &*pkg.claimed_name == "baml";
    is_baml && cls_ref.namespace_path().as_deref() == Some(ns) && &**cls_ref.name() == name
}

#[allow(unsafe_code)]
fn is_fs_file(val: RawVal) -> bool {
    instance_class(val).is_some_and(|cls| is_baml_class(cls, "fs", "File"))
}

#[allow(unsafe_code)]
fn read_instance_field_by_name(inst: RawVal, field_name: &str) -> Option<RawVal> {
    if __glue::value_layout(inst) != Some(ObjectLayout::Instance) {
        return None;
    }
    let cls = instance_class(inst)?;
    // SAFETY: `cls` points to a live `ClassObject`.
    let fields = unsafe { cls.as_ref().fields() };
    let idx = fields.iter().position(|f| &*f.name == field_name)?;
    Some(unsafe { __glue::instance_get_field(inst, idx) })
}

#[allow(unsafe_code)]
fn reader_state_of<'s>(
    gc: &Gc<'s>,
    reader: &Root<'s, Reader::Instance>,
) -> Option<Arc<crate::csv::_ReaderState>> {
    let inst_raw = unsafe { __glue::raw_from_root(gc, reader) };
    let raw = unsafe { __glue::instance_get_field(inst_raw, 0) };
    if __glue::value_layout(raw) != Some(ObjectLayout::RustInstance) {
        return None;
    }
    Some(unsafe { __glue::share_rust_class::<crate::csv::_ReaderState>(raw) })
}

#[allow(unsafe_code)]
fn writer_state_of<'s>(
    gc: &Gc<'s>,
    writer: &Root<'s, Writer::Instance>,
) -> Option<Arc<crate::csv::_WriterState>> {
    let inst_raw = unsafe { __glue::raw_from_root(gc, writer) };
    let raw = unsafe { __glue::instance_get_field(inst_raw, 0) };
    if __glue::value_layout(raw) != Some(ObjectLayout::RustInstance) {
        return None;
    }
    Some(unsafe { __glue::share_rust_class::<crate::csv::_WriterState>(raw) })
}

// =============================================================================
// Options Parsing
// =============================================================================

fn opt_field(inst: RawVal, name: &str) -> RawVal {
    read_instance_field_by_name(inst, name).unwrap_or(RawVal::NULL)
}

#[allow(unsafe_code)]
fn opt_string(v: RawVal) -> Option<String> {
    if is_absent(v) {
        None
    } else {
        Some(unsafe { __glue::borrow_str(v) }.to_owned())
    }
}

#[allow(unsafe_code)]
fn opt_string_list(v: RawVal) -> Option<Vec<String>> {
    if is_absent(v) {
        None
    } else {
        let len = unsafe { __glue::array_len(v) };
        let mut out = Vec::with_capacity(len);
        for i in 0..len {
            if let Some(elem) = unsafe { __glue::array_get(v, i) } {
                out.push(unsafe { __glue::borrow_str(elem) }.to_owned());
            }
        }
        Some(out)
    }
}

fn single_ascii_byte(name: &str, s: &str) -> Result<u8, ErrInfo> {
    let bytes = s.as_bytes();
    if bytes.len() != 1 || !bytes[0].is_ascii() {
        return Err(ErrInfo::new(
            ErrorKind::Options,
            format!("`{name}` must be exactly one ASCII byte, got {s:?}"),
        ));
    }
    let b = bytes[0];
    if b == b'\r' || b == b'\n' {
        return Err(ErrInfo::new(
            ErrorKind::Options,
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
                    ErrorKind::Options,
                    format!("`{name_a}` and `{name_b}` must be distinct bytes"),
                ));
            }
        }
    }
    Ok(())
}

fn parse_reader_options(opts_val: RawVal) -> Result<ReaderOpts, ErrInfo> {
    let mut o = ReaderOpts::default();
    if is_absent(opts_val) {
        return Ok(o);
    }

    if let Some(s) = opt_string(opt_field(opts_val, "delimiter")) {
        o.delimiter = single_ascii_byte("delimiter", &s)?;
    }
    if let Some(s) = opt_string(opt_field(opts_val, "quote")) {
        o.quote = single_ascii_byte("quote", &s)?;
    }
    if let Some(b) = opt_field(opts_val, "quoting").as_boolean() {
        o.quoting = b;
    }
    if let Some(s) = opt_string(opt_field(opts_val, "escape")) {
        o.escape = Some(single_ascii_byte("escape", &s)?);
    }
    if let Some(b) = opt_field(opts_val, "has_header").as_boolean() {
        o.has_header = b;
    }
    o.headers_override = opt_string_list(opt_field(opts_val, "headers"));
    if let Some(s) = opt_string(opt_field(opts_val, "comment")) {
        o.comment = Some(single_ascii_byte("comment", &s)?);
    }
    if let Some(s) = opt_string(opt_field(opts_val, "trim")) {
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
                    ErrorKind::Options,
                    format!("invalid `trim` value {other:?}"),
                ));
            }
        }
    }
    if let Some(n) = opt_field(opts_val, "skip_lines").as_int() {
        if n < 0 {
            return Err(ErrInfo::new(
                ErrorKind::Options,
                "`skip_lines` must be non-negative",
            ));
        }
        o.skip_lines = n;
    }
    if let Some(b) = opt_field(opts_val, "skip_blank_records").as_boolean() {
        o.skip_blank = b;
    }
    if let Some(s) = opt_string(opt_field(opts_val, "ragged")) {
        o.ragged = match s.as_str() {
            "strict" => Ragged::Strict,
            "pad" => Ragged::Pad,
            "truncate" => Ragged::Truncate,
            other => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("invalid `ragged` value {other:?}"),
                ));
            }
        };
    }
    if let Some(list) = opt_string_list(opt_field(opts_val, "null_values")) {
        o.null_values = Arc::from(list);
    }
    if let Some(s) = opt_string(opt_field(opts_val, "encoding")) {
        o.lossy = match s.as_str() {
            "utf8" => false,
            "utf8-lossy" => true,
            other => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("invalid `encoding` value {other:?}"),
                ));
            }
        };
    }
    if let Some(s) = opt_string(opt_field(opts_val, "bom")) {
        o.strip_bom = match s.as_str() {
            "strip" => true,
            "keep" => false,
            other => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("invalid `bom` value {other:?}"),
                ));
            }
        };
    }
    if let Some(s) = opt_string(opt_field(opts_val, "on_error")) {
        o.skip_on_error = match s.as_str() {
            "throw" => false,
            "skip" => true,
            other => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("invalid `on_error` value {other:?}"),
                ));
            }
        };
    }
    if let Some(n) = opt_field(opts_val, "max_skipped").as_int() {
        if n < 0 {
            return Err(ErrInfo::new(
                ErrorKind::Options,
                "`max_skipped` must be non-negative",
            ));
        }
        o.max_skipped = usize::try_from(n).unwrap_or(usize::MAX);
    }
    if let Some(n) = opt_field(opts_val, "limit").as_int() {
        if n < 0 {
            return Err(ErrInfo::new(
                ErrorKind::Options,
                "`limit` must be non-negative",
            ));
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

fn parse_writer_options(opts_val: RawVal) -> Result<WriterOpts, ErrInfo> {
    let mut o = WriterOpts::default();
    if is_absent(opts_val) {
        return Ok(o);
    }

    if let Some(s) = opt_string(opt_field(opts_val, "delimiter")) {
        o.delimiter = single_ascii_byte("delimiter", &s)?;
    }
    if let Some(s) = opt_string(opt_field(opts_val, "quote")) {
        o.quote = single_ascii_byte("quote", &s)?;
    }
    if let Some(s) = opt_string(opt_field(opts_val, "quote_style")) {
        o.style = match s.as_str() {
            "minimal" => QuoteStyle::Minimal,
            "all" => QuoteStyle::All,
            "never" => QuoteStyle::Never,
            other => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("invalid `quote_style` value {other:?}"),
                ));
            }
        };
    }
    if let Some(s) = opt_string(opt_field(opts_val, "escape")) {
        o.escape = Some(single_ascii_byte("escape", &s)?);
    }
    if let Some(s) = opt_string(opt_field(opts_val, "terminator")) {
        o.crlf = match s.as_str() {
            "lf" => false,
            "crlf" => true,
            other => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("invalid `terminator` value {other:?}"),
                ));
            }
        };
    }
    if let Some(b) = opt_field(opts_val, "write_header").as_boolean() {
        o.auto_header = b;
    }
    o.headers_override = opt_string_list(opt_field(opts_val, "headers"));
    if let Some(s) = opt_string(opt_field(opts_val, "null_value")) {
        o.null_value = s;
    }
    if let Some(b) = opt_field(opts_val, "bom").as_boolean() {
        o.bom = b;
    }
    if let Some(b) = opt_field(opts_val, "sanitize_formulas").as_boolean() {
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
        kind: ErrorKind,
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
                return None;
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
    let mut err: Option<(ErrorKind, String)> = None;
    let mut i = start;
    let span_end;

    loop {
        if i >= buf.len() {
            if !eof {
                return Scan::NeedData;
            }
            if in_quotes {
                let (kind, message) = err.unwrap_or((
                    ErrorKind::Quote,
                    "unterminated quote at end of input".to_owned(),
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
                            ErrorKind::Quote,
                            "dangling escape at end of input".to_owned(),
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
                        return Scan::NeedData;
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
                return Scan::NeedData;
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
                ErrorKind::Quote,
                "unexpected data after closing quote".to_owned(),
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
            err.get_or_insert((ErrorKind::Quote, "stray quote in unquoted field".to_owned()));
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
                s.consume(consumed, if nl > 0 { nl } else { 1 });
                s.lines_to_skip -= 1;
                if consumed == 0 {
                    s.lines_to_skip = 0;
                }
            }
        }
    }
    true
}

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
                            ErrInfo::new(ErrorKind::Encoding, format!("in header record: {msg}"));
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
        return Err(ErrInfo::new(ErrorKind::Closed, "reader is closed"));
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
                        let mut info =
                            ErrInfo::new(ErrorKind::Encoding, msg).at(start_line, record_idx);
                        info.field = Some(field as i64);
                        if s.opts.skip_on_error {
                            s.register_skip(&info);
                            return Ok(Polled::Skipped(info));
                        }
                        return Err(info);
                    }
                };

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
                            ErrorKind::FieldCount,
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
        return Err(ErrInfo::new(ErrorKind::Closed, "reader is closed"));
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
// Time Formatting Helpers (matching `baml.time`)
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
    UNIX_EPOCH_DATE.checked_add(::time::Duration::days(days))
}

fn civil_datetime(ns: &BigInt) -> Option<OffsetDateTime> {
    i128::try_from(ns)
        .ok()
        .and_then(|n| OffsetDateTime::from_unix_timestamp_nanos(n).ok())
}

fn format_date_into(out: &mut String, date: Date) {
    let year = date.year();
    if year < 0 {
        let _ = write!(out, "-{:04}", -i64::from(year));
    } else {
        let _ = write!(out, "{year:04}");
    }
    let _ = write!(out, "-{:02}-{:02}", u8::from(date.month()), date.day());
}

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
    if is_baml_class(cls, "time", "Instant") {
        return Some(TimeClass::Instant);
    }
    if is_baml_class(cls, "time", "PlainDate") {
        return Some(TimeClass::PlainDate);
    }
    if is_baml_class(cls, "time", "PlainDateTime") {
        return Some(TimeClass::PlainDateTime);
    }
    None
}

fn strip_user_prefix(name: &str) -> String {
    name.strip_prefix("user.").unwrap_or(name).to_owned()
}

#[allow(unsafe_code)]
fn class_display_name(cls: ThinPtr<ClassObject>) -> String {
    // SAFETY: `cls` points to a live `ClassObject`.
    strip_user_prefix(unsafe { cls.as_ref() }.name())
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

#[allow(unsafe_code)]
fn enum_display_name(en: ThinPtr<EnumObject>) -> String {
    // SAFETY: `en` points to a live static `EnumObject`.
    strip_user_prefix(unsafe { en.as_ref() }.name())
}

#[inline]
#[allow(unsafe_code)]
fn decl_layout(head: &TypeHead) -> ObjectLayout {
    // SAFETY: `head.declaration` points to a live static object whose header starts with `ObjectHeader`.
    unsafe { (*head.declaration.addr().as_ptr().cast::<ObjectHeader>()).layout }
}

#[allow(unsafe_code)]
fn type_head_display_name(head: &TypeHead) -> String {
    match decl_layout(head) {
        ObjectLayout::Class => {
            // SAFETY: layout checked as `Class`.
            let cls = unsafe { head.declaration.cast::<ClassObject>() };
            class_display_name(cls)
        }
        ObjectLayout::Enum => {
            // SAFETY: layout checked as `Enum`.
            let en = unsafe { head.declaration.cast::<EnumObject>() };
            enum_display_name(en)
        }
        ObjectLayout::Interface => {
            // SAFETY: layout checked as `Interface`.
            let iface = unsafe { head.declaration.cast::<InterfaceObject>() };
            strip_user_prefix(unsafe { iface.as_ref() }.name())
        }
        _ => "<unknown>".to_owned(),
    }
}

fn format_literal(lit: &Literal) -> String {
    match lit {
        Literal::Int(i) => i.to_string(),
        Literal::Bigint(b) => b.to_string(),
        Literal::Float(s) => s.clone(),
        Literal::String(s) => format!("{s:?}"),
        Literal::Bool(b) => if *b { "true" } else { "false" }.to_owned(),
    }
}

fn display_realized_ty(ty: &RealizedTy<TypeHead>) -> String {
    match ty {
        RealizedTy::Null => "null".to_owned(),
        RealizedTy::Bool => "bool".to_owned(),
        RealizedTy::Int => "int".to_owned(),
        RealizedTy::Float => "float".to_owned(),
        RealizedTy::String => "string".to_owned(),
        RealizedTy::Uint8Array => "uint8array".to_owned(),
        RealizedTy::Bigint => "bigint".to_owned(),
        RealizedTy::Class(head, _)
        | RealizedTy::Enum(head)
        | RealizedTy::Interface(head, _, _)
        | RealizedTy::TypeAlias(head) => type_head_display_name(head),
        RealizedTy::EnumVariant(head, variant) => {
            format!("{}.{variant}", type_head_display_name(head))
        }
        RealizedTy::List(inner) => format!("{}[]", display_realized_ty(inner)),
        RealizedTy::Map { key, value } => {
            format!(
                "map<{}, {}>",
                display_realized_ty(key),
                display_realized_ty(value)
            )
        }
        RealizedTy::Tuple(elems) => {
            let parts: Vec<String> = elems.iter().map(display_realized_ty).collect();
            format!("({})", parts.join(", "))
        }
        RealizedTy::Union(members) => {
            let parts: Vec<String> = members.iter().map(display_realized_ty).collect();
            parts.join(" | ")
        }
        RealizedTy::Literal(lit, _) => format_literal(lit),
        RealizedTy::Function { .. } => "function".to_owned(),
        RealizedTy::Future(..) => "future".to_owned(),
        RealizedTy::Never => "never".to_owned(),
        RealizedTy::Type => "type".to_owned(),
        RealizedTy::Resource => "ai.Resource".to_owned(),
        RealizedTy::PromptAst => "ai.Prompt".to_owned(),
        RealizedTy::Unknown => "unknown".to_owned(),
    }
}

fn display_template_ty(ty: &TyTemplate, type_args: &[RealizedTy<TypeHead>]) -> String {
    match ty {
        TyTemplate::Null => "null".to_owned(),
        TyTemplate::Bool => "bool".to_owned(),
        TyTemplate::Int => "int".to_owned(),
        TyTemplate::Float => "float".to_owned(),
        TyTemplate::String => "string".to_owned(),
        TyTemplate::Uint8Array => "uint8array".to_owned(),
        TyTemplate::Bigint => "bigint".to_owned(),
        TyTemplate::Class(qtn, _)
        | TyTemplate::Enum(qtn)
        | TyTemplate::Interface(qtn, _, _)
        | TyTemplate::TypeAlias(qtn) => strip_user_prefix(&qtn.display_name()),
        TyTemplate::EnumVariant(qtn, variant) => {
            format!("{}.{variant}", strip_user_prefix(&qtn.display_name()))
        }
        TyTemplate::TypeArgRef(idx) => type_args
            .get(*idx as usize)
            .map_or_else(|| "unknown".to_owned(), display_realized_ty),
        TyTemplate::List(inner) => format!("{}[]", display_template_ty(inner, type_args)),
        TyTemplate::Map { key, value } => format!(
            "map<{}, {}>",
            display_template_ty(key, type_args),
            display_template_ty(value, type_args)
        ),
        TyTemplate::Tuple(elems) => {
            let parts: Vec<String> = elems
                .iter()
                .map(|e| display_template_ty(e, type_args))
                .collect();
            format!("({})", parts.join(", "))
        }
        TyTemplate::Union(members) => {
            let parts: Vec<String> = members
                .iter()
                .map(|m| display_template_ty(m, type_args))
                .collect();
            parts.join(" | ")
        }
        TyTemplate::Literal(lit, _) => format_literal(lit),
        TyTemplate::Function { .. } => "function".to_owned(),
        TyTemplate::Future(..) => "future".to_owned(),
        TyTemplate::Never => "never".to_owned(),
        TyTemplate::Type => "type".to_owned(),
        TyTemplate::Resource => "ai.Resource".to_owned(),
        TyTemplate::PromptAst => "ai.Prompt".to_owned(),
        TyTemplate::Unknown | TyTemplate::AssociatedTypeProjection { .. } => "unknown".to_owned(),
    }
}

fn display_type_obj(ty: Option<&TypeObject>) -> String {
    ty.map_or_else(|| "unknown".to_owned(), |t| display_realized_ty(&t.ty))
}

fn display_csv_ty(ty: CsvTy<'_>, type_args: &[RealizedTy<TypeHead>]) -> String {
    match ty {
        CsvTy::Realized(r) => display_realized_ty(r),
        CsvTy::Template(t) => display_template_ty(t, type_args),
    }
}

fn time_class_for_qtn(qtn: &QualifiedTypeName) -> Option<TimeClass> {
    if qtn.key().as_name().as_str() != "baml" {
        return None;
    }
    if qtn.namespace().len() == 1 && qtn.namespace()[0].as_str() == "time" {
        return match qtn.name().as_str() {
            "Instant" => Some(TimeClass::Instant),
            "PlainDate" => Some(TimeClass::PlainDate),
            "PlainDateTime" => Some(TimeClass::PlainDateTime),
            _ => None,
        };
    }
    None
}

#[allow(unsafe_code)]
fn resolve_enum_in_packages(
    owner_pkg: Option<ThinPtr<PackageObject>>,
    qtn: &QualifiedTypeName,
) -> Option<ThinPtr<EnumObject>> {
    let owner_pkg = owner_pkg?;
    let target_pkg = qtn.key().as_name().as_str();
    let target_ns = qtn
        .namespace()
        .iter()
        .map(Name::as_str)
        .collect::<Vec<_>>()
        .join(".");
    let target_name = qtn.name().as_str();

    let search_pkg = |pkg: &PackageObject| -> Option<ThinPtr<EnumObject>> {
        if &*pkg.claimed_name != target_pkg {
            return None;
        }
        // SAFETY: `pkg.enums` is stored in the live static `PackageArena`.
        let entries = unsafe { pkg.enums.as_slice_unchecked() };
        for (local, en) in entries {
            if &*local.name == target_name && *local.namespace == target_ns {
                return Some(*en);
            }
        }
        None
    };

    // SAFETY: `owner_pkg` points to a live static `PackageObject`.
    let root_pkg = unsafe { owner_pkg.as_ref() };
    if let Some(en) = search_pkg(&root_pkg) {
        return Some(en);
    }
    // SAFETY: `root_pkg.dependencies` is stored in the live static `PackageArena`.
    let deps = unsafe { root_pkg.dependencies.as_slice_unchecked() };
    for edge in deps {
        // SAFETY: `edge.target` points to a live static object in the program arena.
        let layout = unsafe { (*edge.target.addr().as_ptr().cast::<ObjectHeader>()).layout };
        if layout == ObjectLayout::Package {
            // SAFETY: layout checked as `Package`.
            let dep_pkg = unsafe { edge.target.cast::<PackageObject>().as_ref() };
            if let Some(en) = search_pkg(&dep_pkg) {
                return Some(en);
            }
        }
    }
    None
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

#[allow(unsafe_code)]
fn classify_csv_ty(
    ty: CsvTy<'_>,
    type_args: &[RealizedTy<TypeHead>],
    owner_pkg: Option<ThinPtr<PackageObject>>,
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
                if decl_layout(head) != ObjectLayout::Enum {
                    return Err(format!(
                        "type `{}` is not cell-decodable",
                        display_csv_ty(base, type_args)
                    ));
                }
                // SAFETY: layout checked as `Enum`.
                let en = unsafe { head.declaration.cast::<EnumObject>() };
                Target::Enum(en)
            }
            RealizedTy::Class(head, _) => {
                if decl_layout(head) != ObjectLayout::Class {
                    return Err(format!(
                        "type `{}` is not cell-decodable",
                        display_csv_ty(base, type_args)
                    ));
                }
                // SAFETY: layout checked as `Class`.
                let cls = unsafe { head.declaration.cast::<ClassObject>() };
                match time_class_for(cls) {
                    Some(tc) => Target::Time(tc),
                    None => {
                        return Err(format!(
                            "type `{}` is not cell-decodable",
                            display_csv_ty(base, type_args)
                        ));
                    }
                }
            }
            _ => {
                return Err(format!(
                    "type `{}` is not cell-decodable",
                    display_csv_ty(base, type_args)
                ));
            }
        },
        CsvTy::Template(t) => match t {
            TyTemplate::String => Target::Str,
            TyTemplate::Int => Target::Int,
            TyTemplate::Bigint => Target::Bigint,
            TyTemplate::Float => Target::Float,
            TyTemplate::Bool => Target::Bool,
            TyTemplate::Enum(qtn) => match resolve_enum_in_packages(owner_pkg, qtn) {
                Some(en) => Target::Enum(en),
                None => {
                    return Err(format!(
                        "type `{}` is not cell-decodable",
                        display_csv_ty(base, type_args)
                    ));
                }
            },
            TyTemplate::Class(qtn, _) => match time_class_for_qtn(qtn) {
                Some(tc) => Target::Time(tc),
                None => {
                    return Err(format!(
                        "type `{}` is not cell-decodable",
                        display_csv_ty(base, type_args)
                    ));
                }
            },
            _ => {
                return Err(format!(
                    "type `{}` is not cell-decodable",
                    display_csv_ty(base, type_args)
                ));
            }
        },
    };
    Ok(CellTy { target, nullable })
}

fn classify_cell_ty(ty: Option<&TypeObject>) -> Result<CellTy, String> {
    let Some(ty) = ty else {
        return Err("type `unknown` is not cell-decodable".to_owned());
    };
    classify_csv_ty(CsvTy::Realized(&ty.ty), &[], None)
}

enum Conv<'s> {
    Ok(Root<'s, Any>),
    Bad(String),
}

fn is_plain_int_text(t: &str) -> bool {
    let body = t.strip_prefix(['+', '-']).unwrap_or(t);
    !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit())
}

#[allow(unsafe_code)]
fn enum_variant_by_name(en: ThinPtr<EnumObject>, text: &str) -> Option<RawVal> {
    // SAFETY: `en` points to a live static `EnumObject`.
    let en_ref = unsafe { en.as_ref() };
    for (idx, &ev) in en_ref.variants().iter().enumerate() {
        // SAFETY: `ev` points to a live static `EnumVariantObject`.
        let ev_ref = unsafe { ev.as_ref() };
        if &*ev_ref.name == text {
            return Some(unsafe {
                __glue::alloc_enum_by_ptr(en.addr().as_ptr().cast::<u8>(), idx as i64)
            });
        }
    }
    None
}

#[allow(unsafe_code)]
fn convert_cell<'s>(gc: &mut Gc<'s>, text: &str, target: Target) -> Conv<'s> {
    match target {
        Target::Str => Conv::Ok(gc.alloc_str(text).into_any()),
        Target::Int => {
            if !is_plain_int_text(text) {
                return Conv::Bad(format!("cannot convert {text:?} to int"));
            }
            match text.parse::<i64>() {
                Ok(v) => Conv::Ok(gc.alloc_int(v)),
                Err(_) => Conv::Bad(format!("integer {text:?} is outside the BAML int range")),
            }
        }
        Target::Bigint => {
            if !is_plain_int_text(text) {
                return Conv::Bad(format!("cannot convert {text:?} to bigint"));
            }
            match BigInt::parse_bytes(text.as_bytes(), 10) {
                Some(b) => Conv::Ok(gc.alloc_bigint(&b.to_signed_bytes_le()).into_any()),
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
                Ok(f) if f.is_finite() => Conv::Ok(gc.alloc_float(f)),
                _ => Conv::Bad(format!("cannot convert {text:?} to float")),
            }
        }
        Target::Bool => {
            if text.eq_ignore_ascii_case("true") {
                Conv::Ok(gc.alloc_bool(true))
            } else if text.eq_ignore_ascii_case("false") {
                Conv::Ok(gc.alloc_bool(false))
            } else {
                Conv::Bad(format!("cannot convert {text:?} to bool"))
            }
        }
        Target::Enum(en) => match enum_variant_by_name(en, text) {
            Some(v) => Conv::Ok(unsafe { __glue::push_any_root(gc, v) }),
            None => Conv::Bad(format!(
                "{text:?} is not a variant of `{}`",
                enum_display_name(en)
            )),
        },
        Target::Time(TimeClass::Instant) => {
            let parsed = OffsetDateTime::parse(text, &Rfc3339)
                .or_else(|_| OffsetDateTime::parse(text, &Iso8601::DEFAULT))
                .or_else(|_| OffsetDateTime::parse(text, &Rfc2822));
            match parsed {
                Ok(dt) => {
                    let owned = TimeInstant::Owned {
                        _nanoseconds: baml_native_rt::BigInt(
                            BigInt::from(dt.unix_timestamp_nanos()).to_signed_bytes_le(),
                        ),
                    };
                    Conv::Ok(gc.alloc_owned(owned).into_any())
                }
                Err(_) => Conv::Bad(format!("cannot convert {text:?} to baml.time.Instant")),
            }
        }
        Target::Time(TimeClass::PlainDate) => match Date::parse(text, DATE_FORMAT) {
            Ok(date) => {
                let owned = TimePlainDate::Owned {
                    _days: days_since_epoch(date),
                };
                Conv::Ok(gc.alloc_owned(owned).into_any())
            }
            Err(_) => Conv::Bad(format!("cannot convert {text:?} to baml.time.PlainDate")),
        },
        Target::Time(TimeClass::PlainDateTime) => {
            match PrimitiveDateTime::parse(text, DATETIME_FORMAT) {
                Ok(dt) => {
                    let civil = dt.assume_utc().unix_timestamp_nanos();
                    let owned = TimePlainDateTime::Owned {
                        _nanoseconds: baml_native_rt::BigInt(
                            BigInt::from(civil).to_signed_bytes_le(),
                        ),
                    };
                    Conv::Ok(gc.alloc_owned(owned).into_any())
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

#[allow(unsafe_code)]
fn decode_record_to_instance<'s>(
    gc: &mut Gc<'s>,
    rd: &CsvRecord,
    ty: Option<&TypeObject>,
) -> Result<Root<'s, Any>, ErrInfo> {
    let Some(ty_obj) = ty else {
        return Err(ErrInfo::new(
            ErrorKind::Options,
            "decode target `unknown` is not a class; CSV decodes into flat classes",
        ));
    };
    let RealizedTy::Class(head, type_args) = &ty_obj.ty else {
        return Err(ErrInfo::new(
            ErrorKind::Options,
            format!(
                "decode target `{}` is not a class; CSV decodes into flat classes",
                display_type_obj(Some(ty_obj))
            ),
        ));
    };
    if decl_layout(head) != ObjectLayout::Class {
        return Err(ErrInfo::new(
            ErrorKind::Options,
            format!("class `{}` not found", display_type_obj(Some(ty_obj))),
        ));
    }
    // SAFETY: layout checked as `Class`.
    let class = unsafe { head.declaration.cast::<ClassObject>() };
    // SAFETY: `class` points to a live static `ClassObject`.
    let cls_ref = unsafe { class.as_ref() };
    let key = class_display_name(class);
    if cls_ref.kind().contains(ClassKind::RUST) {
        return Err(ErrInfo::new(ErrorKind::Options, runtime_owned_target(&key)));
    }
    let owner_pkg = *cls_ref.package();
    let fields = cls_ref.fields();

    let mut field_roots: Vec<Root<'s, Any>> = Vec::with_capacity(fields.len());

    for (fi, fd) in fields.iter().enumerate() {
        let fname: &str = &fd.name;
        let cell_ty = match classify_csv_ty(CsvTy::Template(&fd.ty), type_args, owner_pkg) {
            Ok(ct) => ct,
            Err(msg) => {
                return Err(ErrInfo::new(
                    ErrorKind::Options,
                    format!("field `{fname}` of `{key}`: {msg}"),
                ));
            }
        };

        let col = match &rd.header {
            Some(h) => {
                if h.dup.contains(fname) {
                    let mut info = ErrInfo::new(
                        ErrorKind::Header,
                        format!("column `{fname}` is duplicated in the header"),
                    )
                    .at(rd.line, rd.record);
                    info.column = Some(fname.to_owned());
                    return Err(info);
                }
                match h.index.get(fname) {
                    Some(&c) => Some(c),
                    None => {
                        if cell_ty.nullable {
                            field_roots.push(gc.alloc_null());
                            continue;
                        }
                        let mut info = ErrInfo::new(
                            ErrorKind::Header,
                            format!("no column matching non-optional field `{fname}` of `{key}`"),
                        )
                        .at(rd.line, rd.record);
                        info.column = Some(fname.to_owned());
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
            let mut info = ErrInfo::new(ErrorKind::Decode, msg).at(rd.line, rd.record);
            info.field = col.map(|c| c as i64);
            info.column.clone_from(&column_name);
            info
        };

        let Some(cell) = cell else {
            if cell_ty.nullable {
                field_roots.push(gc.alloc_null());
                continue;
            }
            return Err(make_fail(format!(
                "missing cell for non-optional field `{fname}`"
            )));
        };

        match null_cell_state(cell, &rd.null_values) {
            NullState::Empty => {
                if cell_ty.nullable {
                    field_roots.push(gc.alloc_null());
                    continue;
                }
                if matches!(cell_ty.target, Target::Str) {
                    field_roots.push(gc.alloc_str("").into_any());
                    continue;
                }
                return Err(make_fail(format!(
                    "empty cell for non-optional field `{fname}`"
                )));
            }
            NullState::NullValue => {
                if cell_ty.nullable {
                    field_roots.push(gc.alloc_null());
                    continue;
                }
                return Err(make_fail(format!(
                    "null cell ({:?}) for non-optional field `{fname}`",
                    cell.text
                )));
            }
            NullState::Data => {}
        }

        match convert_cell(gc, &cell.text, cell_ty.target) {
            Conv::Ok(v) => field_roots.push(v),
            Conv::Bad(msg) => return Err(make_fail(msg)),
        }
    }

    let raw_fields: Vec<RawVal> = field_roots
        .iter()
        .map(|r| unsafe { __glue::raw_from_root(gc, r) })
        .collect();
    Ok(unsafe { __glue::alloc_instance_with_class(gc, class, &raw_fields) })
}

fn cell_to_optional<'s>(
    gc: &mut Gc<'s>,
    rd: &CsvRecord,
    col: Option<usize>,
    ty: Option<&TypeObject>,
) -> Result<Option<Root<'s, Any>>, ErrInfo> {
    let cell_ty = match classify_cell_ty(ty) {
        Ok(c) => c,
        Err(msg) => return Err(ErrInfo::new(ErrorKind::Options, msg)),
    };
    let Some(cell) = col.and_then(|c| rd.cells.get(c)) else {
        return Ok(None);
    };
    match null_cell_state(cell, &rd.null_values) {
        NullState::Empty => {
            if !cell_ty.nullable && matches!(cell_ty.target, Target::Str) {
                return Ok(Some(gc.alloc_str("").into_any()));
            }
            return Ok(None);
        }
        NullState::NullValue => return Ok(None),
        NullState::Data => {}
    }
    match convert_cell(gc, &cell.text, cell_ty.target) {
        Conv::Ok(v) => Ok(Some(v)),
        Conv::Bad(msg) => {
            let mut info = ErrInfo::new(ErrorKind::Decode, msg).at(rd.line, rd.record);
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
                    ErrorKind::Encode,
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

#[allow(unsafe_code)]
fn plaindate_cell_text(inst: RawVal) -> Result<String, CellTextErr> {
    let days = unsafe { __glue::instance_get_field(inst, 0) }
        .as_int()
        .unwrap_or(0);
    let date = date_for_days(days)
        .ok_or_else(|| CellTextErr::Unsupported("PlainDate out of range".to_owned()))?;
    let mut out = String::new();
    format_date_into(&mut out, date);
    Ok(out)
}

#[allow(unsafe_code)]
fn plaindatetime_cell_text(inst: RawVal) -> Result<String, CellTextErr> {
    let field = unsafe { __glue::instance_get_field(inst, 0) };
    let nanos = BigInt::from_signed_bytes_le(&unsafe { __glue::read_bigint_le_bytes(field) });
    let dt = civil_datetime(&nanos)
        .ok_or_else(|| CellTextErr::Unsupported("PlainDateTime out of range".to_owned()))?;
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

#[allow(unsafe_code)]
fn instant_cell_text(inst: RawVal) -> Result<String, CellTextErr> {
    let field = unsafe { __glue::instance_get_field(inst, 0) };
    let nanos = BigInt::from_signed_bytes_le(&unsafe { __glue::read_bigint_le_bytes(field) });
    let nanos = i128::try_from(&nanos)
        .map_err(|_| CellTextErr::Unsupported("Instant out of range".to_owned()))?;
    let dt = OffsetDateTime::from_unix_timestamp_nanos(nanos)
        .map_err(|_| CellTextErr::Unsupported("Instant out of range".to_owned()))?;
    dt.format(&Rfc3339)
        .map_err(|_| CellTextErr::Unsupported("Instant out of RFC 3339 range".to_owned()))
}

#[allow(unsafe_code)]
fn enum_variant_name(val: RawVal) -> Option<String> {
    let ptr = val.as_ptr()?;
    // SAFETY: caller verified `ObjectLayout::EnumVariant`.
    let ev = unsafe { &*ptr.addr().as_ptr().cast::<EnumVariantObject>() };
    Some((*ev.name).to_owned())
}

/// Canonical cell text for a BAML value (`Value` or a typed-row field).
/// Pure read — never allocates on the GC heap.
#[allow(unsafe_code)]
fn value_cell_text(v: RawVal, null_value: &str) -> Result<String, CellTextErr> {
    if v.is_null() {
        return Ok(null_value.to_owned());
    }
    if let Some(b) = v.as_boolean() {
        return Ok(if b { "true" } else { "false" }.to_owned());
    }
    if let Some(i) = v.as_int() {
        return Ok(i.to_string());
    }
    if let Some(f) = v.as_float() {
        return float_cell_text(f);
    }
    if v.is_omitted() {
        return Err(CellTextErr::Unsupported("omitted argument".to_owned()));
    }
    match __glue::value_layout(v) {
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => {
            Ok(unsafe { __glue::borrow_str(v) }.to_owned())
        }
        Some(ObjectLayout::BigInt) => {
            Ok(
                BigInt::from_signed_bytes_le(&unsafe { __glue::read_bigint_le_bytes(v) })
                    .to_string(),
            )
        }
        Some(ObjectLayout::EnumVariant) => enum_variant_name(v)
            .ok_or_else(|| CellTextErr::Unsupported("invalid enum variant".to_owned())),
        Some(ObjectLayout::Instance) => {
            let Some(cls) = instance_class(v) else {
                return Err(CellTextErr::Unsupported(
                    "value is not representable as a CSV cell".to_owned(),
                ));
            };
            match time_class_for(cls) {
                Some(TimeClass::Instant) => instant_cell_text(v),
                Some(TimeClass::PlainDate) => plaindate_cell_text(v),
                Some(TimeClass::PlainDateTime) => plaindatetime_cell_text(v),
                None => Err(CellTextErr::Unsupported(
                    "nested class values are not CSV cells; serialize explicitly (e.g. baml.json.stringify)"
                        .to_owned(),
                )),
            }
        }
        _ => Err(CellTextErr::Unsupported(
            "value is not representable as a CSV cell".to_owned(),
        )),
    }
}

fn cell_text_err_info(e: CellTextErr, context: &str) -> ErrInfo {
    match e {
        CellTextErr::NonFinite => ErrInfo::new(
            ErrorKind::Encode,
            format!("{context}: non-finite floats (NaN, inf) cannot be written to CSV"),
        ),
        CellTextErr::Unsupported(msg) => {
            ErrInfo::new(ErrorKind::Options, format!("{context}: {msg}"))
        }
    }
}

/// Field names and per-row field values for a typed row instance.
#[allow(unsafe_code)]
fn row_fields(row: RawVal) -> Result<(Vec<String>, Vec<RawVal>), ErrInfo> {
    if __glue::value_layout(row) != Some(ObjectLayout::Instance) {
        return Err(ErrInfo::new(
            ErrorKind::Options,
            "write_row target is not a class instance; CSV writes flat classes",
        ));
    }
    let Some(cls) = instance_class(row) else {
        return Err(ErrInfo::new(
            ErrorKind::Options,
            "write_row target is not a class instance; CSV writes flat classes",
        ));
    };
    // SAFETY: `cls` points to a live `ClassObject`.
    let cls_ref = unsafe { cls.as_ref() };
    if cls_ref.kind().contains(ClassKind::RUST) {
        let cname = class_display_name(cls);
        return Err(ErrInfo::new(
            ErrorKind::Options,
            format!("write_row target `{cname}` has no fields; CSV writes flat classes"),
        ));
    }
    let fields = cls_ref.fields();
    let mut names = Vec::with_capacity(fields.len());
    let mut values = Vec::with_capacity(fields.len());
    for (i, fd) in fields.iter().enumerate() {
        names.push(fd.name.to_string());
        values.push(unsafe { __glue::instance_get_field(row, i) });
    }
    Ok((names, values))
}

fn encode_typed_row(
    o: &WriterOpts,
    header_pending: &mut bool,
    out: &mut String,
    row: RawVal,
) -> Result<(), ErrInfo> {
    let (names, values) = row_fields(row)?;
    if *header_pending {
        let header_names = o.headers_override.as_deref().unwrap_or(&names);
        out.push_str(&encode_line(o, header_names)?);
        *header_pending = false;
    }
    let mut cells = Vec::with_capacity(values.len());
    for (name, val) in names.iter().zip(values) {
        let text = value_cell_text(val, &o.null_value)
            .map_err(|e| cell_text_err_info(e, &format!("field `{name}`")))?;
        cells.push(text);
    }
    out.push_str(&encode_line(o, &cells)?);
    Ok(())
}

// =============================================================================
// Markdown Rendering & Structural JSON Fallback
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
        "NaN".to_owned()
    } else if f.is_infinite() {
        if f > 0.0 { "inf" } else { "-inf" }.to_owned()
    } else {
        format_float(f)
    }
}

#[allow(unsafe_code)]
fn to_json_value(v: RawVal, depth: usize) -> Result<serde_json::Value, ()> {
    if depth >= 64 {
        return Err(());
    }
    if v.is_null() {
        return Ok(serde_json::Value::Null);
    }
    if let Some(b) = v.as_boolean() {
        return Ok(serde_json::Value::Bool(b));
    }
    if let Some(i) = v.as_int() {
        return Ok(serde_json::Value::Number(i.into()));
    }
    if let Some(f) = v.as_float() {
        return serde_json::Number::from_f64(f)
            .map(serde_json::Value::Number)
            .ok_or(());
    }
    match __glue::value_layout(v) {
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => Ok(
            serde_json::Value::String(unsafe { __glue::borrow_str(v) }.to_owned()),
        ),
        Some(ObjectLayout::EnumVariant) => enum_variant_name(v)
            .map(serde_json::Value::String)
            .ok_or(()),
        Some(ObjectLayout::Array) => {
            let len = unsafe { __glue::array_len(v) };
            let mut arr = Vec::with_capacity(len);
            for i in 0..len {
                if let Some(elem) = unsafe { __glue::array_get(v, i) } {
                    arr.push(to_json_value(elem, depth + 1)?);
                }
            }
            Ok(serde_json::Value::Array(arr))
        }
        Some(ObjectLayout::Map) => {
            let len = unsafe { __glue::map_len(v) };
            let mut map = serde_json::Map::with_capacity(len);
            for i in 0..len {
                if let Some((k, val)) = unsafe { __glue::map_entry(v, i) } {
                    let key = match __glue::value_layout(k) {
                        Some(
                            ObjectLayout::SmallString
                            | ObjectLayout::String
                            | ObjectLayout::StringSlice,
                        ) => unsafe { __glue::borrow_str(k) }.to_owned(),
                        _ => return Err(()),
                    };
                    map.insert(key, to_json_value(val, depth + 1)?);
                }
            }
            Ok(serde_json::Value::Object(map))
        }
        Some(ObjectLayout::Instance) => {
            let cls = instance_class(v).ok_or(())?;
            // SAFETY: `cls` points to a live `ClassObject`.
            let cls_ref = unsafe { cls.as_ref() };
            if cls_ref.kind().contains(ClassKind::RUST) {
                return Err(());
            }
            let fields = cls_ref.fields();
            let mut map = serde_json::Map::with_capacity(fields.len());
            for (i, fd) in fields.iter().enumerate() {
                let fv = unsafe { __glue::instance_get_field(v, i) };
                map.insert(fd.name.to_string(), to_json_value(fv, depth + 1)?);
            }
            Ok(serde_json::Value::Object(map))
        }
        _ => Err(()),
    }
}

fn md_value_text(v: RawVal, json_fallback: bool) -> String {
    if let Some(f) = v.as_float() {
        return format_float_md(f);
    }
    match value_cell_text(v, "") {
        Ok(t) => t,
        Err(_) => {
            if json_fallback {
                if let Ok(jv) = to_json_value(v, 0) {
                    if let Ok(json) = serde_json::to_string(&jv) {
                        return json;
                    }
                }
            }
            "<unrepresentable>".to_owned()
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
// Trait Implementations
// =============================================================================

impl crate::bindings::csv::Rust for Natives {
    #[allow(unsafe_code)]
    fn _reader<'s>(
        gc: &mut Gc<'s>,
        source: Root<'s, Any>,
        options: Option<Root<'s, ReaderOptions::Instance>>,
        owns_file: bool,
    ) -> Result<Root<'s, Reader::Instance>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let opts_raw = options
            .as_ref()
            .map_or(RawVal::NULL, |o| unsafe { __glue::raw_from_root(gc, o) });
        let opts = match parse_reader_options(opts_raw) {
            Ok(o) => o,
            Err(info) => return Err(throw_info(gc, &info)),
        };

        let on_skip_raw = if is_absent(opts_raw) {
            RawVal::NULL
        } else {
            let v = opt_field(opts_raw, "on_skip");
            if is_absent(v) { RawVal::NULL } else { v }
        };
        let r_on_skip = unsafe { __glue::push_any_root(gc, on_skip_raw) };

        let src_raw = unsafe { __glue::raw_from_root(gc, &source) };
        let (initial, eof, has_file) = match __glue::value_layout(src_raw) {
            Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => (
                unsafe { __glue::borrow_str(src_raw) }.as_bytes().to_vec(),
                true,
                false,
            ),
            Some(ObjectLayout::Bytes) => (
                unsafe { __glue::borrow_bytes(src_raw) }.to_vec(),
                true,
                false,
            ),
            _ if is_fs_file(src_raw) => (Vec::new(), false, true),
            _ => {
                let info = ErrInfo::new(
                    ErrorKind::Options,
                    "reader source must be a string, uint8array, or baml.fs.File",
                );
                return Err(throw_info(gc, &info));
            }
        };

        let state = ReaderState::new(opts, initial, eof);
        let state_root = ReaderStateMod::instance(gc, crate::csv::_ReaderState(Mutex::new(state)));
        let file_root = has_file.then(|| {
            let raw = unsafe { __glue::raw_from_root(gc, &source) };
            unsafe { __glue::push_typed_root_unchecked::<File::Instance>(gc, raw) }
        });
        let on_skip_live = unsafe { __glue::raw_from_root(gc, &r_on_skip) };
        let on_skip_root = (!on_skip_live.is_null())
            .then(|| unsafe { __glue::push_typed_root_unchecked(gc, on_skip_live) });
        Ok(Reader::alloc(
            gc,
            state_root,
            file_root,
            on_skip_root,
            owns_file && has_file,
        ))
    }

    #[allow(unsafe_code)]
    fn _writer<'s>(
        gc: &mut Gc<'s>,
        file: Root<'s, File::Instance>,
        options: Option<Root<'s, WriterOptions::Instance>>,
        owns_file: bool,
    ) -> Result<Root<'s, Writer::Instance>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let opts_raw = options
            .as_ref()
            .map_or(RawVal::NULL, |o| unsafe { __glue::raw_from_root(gc, o) });
        let opts = match parse_writer_options(opts_raw) {
            Ok(o) => o,
            Err(info) => return Err(throw_info(gc, &info)),
        };

        let state_root = WriterStateMod::instance(
            gc,
            crate::csv::_WriterState(Mutex::new(WriterState::new(opts, false))),
        );
        Ok(Writer::alloc(gc, state_root, Some(file), owns_file))
    }

    #[allow(unsafe_code)]
    fn _buffer<'s>(
        gc: &mut Gc<'s>,
        options: Option<Root<'s, WriterOptions::Instance>>,
    ) -> Result<Root<'s, Writer::Instance>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let opts_raw = options
            .as_ref()
            .map_or(RawVal::NULL, |o| unsafe { __glue::raw_from_root(gc, o) });
        let opts = match parse_writer_options(opts_raw) {
            Ok(o) => o,
            Err(info) => return Err(throw_info(gc, &info)),
        };

        let state_root = WriterStateMod::instance(
            gc,
            crate::csv::_WriterState(Mutex::new(WriterState::new(opts, true))),
        );
        Ok(Writer::alloc(gc, state_root, None, false))
    }

    #[allow(unsafe_code)]
    fn _validate_columns<'s>(
        gc: &mut Gc<'s>,
        type_param_0_t: Type<'s>,
        r: Root<'s, Reader::Instance>,
    ) -> Result<(), GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(ty_obj) = (unsafe { __glue::type_object(type_param_0_t) }) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(
                    ErrorKind::Options,
                    "rows target `unknown` is not a class; CSV decodes into flat classes",
                ),
            ));
        };

        let RealizedTy::Class(head, type_args) = &ty_obj.ty else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(
                    ErrorKind::Options,
                    format!(
                        "rows target `{}` is not a class; CSV decodes into flat classes",
                        display_type_obj(Some(ty_obj))
                    ),
                ),
            ));
        };

        if decl_layout(head) != ObjectLayout::Class {
            return Err(throw_info(
                gc,
                &ErrInfo::new(
                    ErrorKind::Options,
                    format!("`{}` is not a class", display_type_obj(Some(ty_obj))),
                ),
            ));
        }

        // SAFETY: layout checked as `Class`.
        let cls = unsafe { head.declaration.cast::<ClassObject>() };
        // SAFETY: `cls` points to a live static `ClassObject`.
        let cls_ref = unsafe { cls.as_ref() };
        let key = class_display_name(cls);
        if cls_ref.kind().contains(ClassKind::RUST) {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Options, runtime_owned_target(&key)),
            ));
        }

        let owner_pkg = *cls_ref.package();
        let header = reader_state_of(gc, &r).and_then(|st| st.0.lock().header.clone());

        for fd in cls_ref.fields() {
            let fname: &str = &fd.name;
            let cell_ty = match classify_csv_ty(CsvTy::Template(&fd.ty), type_args, owner_pkg) {
                Ok(c) => c,
                Err(msg) => {
                    return Err(throw_info(
                        gc,
                        &ErrInfo::new(
                            ErrorKind::Options,
                            format!("field `{fname}` of `{key}`: {msg}"),
                        ),
                    ));
                }
            };
            if let Some(h) = &header {
                if h.dup.contains(fname) {
                    let mut info = ErrInfo::new(
                        ErrorKind::Header,
                        format!("column `{fname}` is duplicated in the header"),
                    );
                    info.column = Some(fname.to_owned());
                    return Err(throw_info(gc, &info));
                }
                if !cell_ty.nullable && !h.index.contains_key(fname) {
                    let mut info = ErrInfo::new(
                        ErrorKind::Header,
                        format!("no column matching non-optional field `{fname}` of `{key}`"),
                    );
                    info.column = Some(fname.to_owned());
                    return Err(throw_info(gc, &info));
                }
            }
        }

        Ok(())
    }

    #[allow(unsafe_code)]
    fn _try_decode<'s>(
        gc: &mut Gc<'s>,
        type_param_0_t: Type<'s>,
        rec: Root<'s, RecordMod::Instance>,
        r: Root<'s, Reader::Instance>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let rd = gc.rust_arc::<crate::csv::Record>(&rec);
        let reader_st = reader_state_of(gc, &r);
        let ty_obj = unsafe { __glue::type_object(type_param_0_t) };

        match decode_record_to_instance(gc, &rd.0, ty_obj) {
            Ok(v) => Ok(v),
            Err(info) => {
                let skip = info.kind == ErrorKind::Decode
                    && reader_st.as_ref().is_some_and(|st| {
                        let mut s = st.0.lock();
                        if s.opts.skip_on_error {
                            s.register_skip(&info);
                            true
                        } else {
                            false
                        }
                    });
                if skip {
                    Ok(gc
                        .alloc_owned(_Skip::Owned {
                            error: info.to_owned_error(),
                        })
                        .into_any())
                } else {
                    Err(throw_info(gc, &info))
                }
            }
        }
    }

    #[allow(unsafe_code)]
    fn _decode_record<'s>(
        gc: &mut Gc<'s>,
        type_param_0_t: Type<'s>,
        rec: Root<'s, RecordMod::Instance>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let rd = gc.rust_arc::<crate::csv::Record>(&rec);
        let ty_obj = unsafe { __glue::type_object(type_param_0_t) };
        decode_record_to_instance(gc, &rd.0, ty_obj).map_err(|info| throw_info(gc, &info))
    }

    #[allow(unsafe_code)]
    fn _cell_by_name<'s>(
        gc: &mut Gc<'s>,
        type_param_0_t: Type<'s>,
        rec: Root<'s, RecordMod::Instance>,
        column: Root<'s, Str>,
    ) -> Result<Option<Root<'s, Any>>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let rd = gc.rust_arc::<crate::csv::Record>(&rec);
        let Some(header) = &rd.0.header else {
            let info = ErrInfo::new(
                ErrorKind::Header,
                "get(column) requires headers (has_header = true or the headers option); use get_at for positional access",
            )
            .at(rd.0.line, rd.0.record);
            return Err(throw_info(gc, &info));
        };
        let name = gc.str(&column).to_owned();
        if header.dup.contains(&name) {
            let mut info = ErrInfo::new(
                ErrorKind::Header,
                format!("column `{name}` is duplicated in the header"),
            )
            .at(rd.0.line, rd.0.record);
            info.column = Some(name);
            return Err(throw_info(gc, &info));
        }
        let col = header.index.get(&name).copied();
        if col.is_none() {
            return Ok(None);
        }
        let ty_obj = unsafe { __glue::type_object(type_param_0_t) };
        cell_to_optional(gc, &rd.0, col, ty_obj).map_err(|info| throw_info(gc, &info))
    }

    #[allow(unsafe_code)]
    fn _cell_by_index<'s>(
        gc: &mut Gc<'s>,
        type_param_0_t: Type<'s>,
        rec: Root<'s, RecordMod::Instance>,
        index: i64,
    ) -> Result<Option<Root<'s, Any>>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let rd = gc.rust_arc::<crate::csv::Record>(&rec);
        let col = usize::try_from(index).ok();
        let ty_obj = unsafe { __glue::type_object(type_param_0_t) };
        cell_to_optional(gc, &rd.0, col, ty_obj).map_err(|info| throw_info(gc, &info))
    }

    #[allow(unsafe_code)]
    fn _encode_row<'s>(
        gc: &mut Gc<'s>,
        _type_param_0_t: Type<'s>,
        w: Root<'s, Writer::Instance>,
        row: Root<'s, Any>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(st) = writer_state_of(gc, &w) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Closed, "writer is closed"),
            ));
        };
        let row_raw = unsafe { __glue::raw_from_root(gc, &row) };
        let encoded = {
            let mut s = st.0.lock();
            if s.closed {
                Err(ErrInfo::new(ErrorKind::Closed, "writer is closed"))
            } else {
                let (mut batch, bom_consumed) = begin_batch(&s);
                let mut header_pending = s.opts.auto_header && !s.header_written;
                let header_was_pending = header_pending;
                match encode_typed_row(&s.opts, &mut header_pending, &mut batch, row_raw) {
                    Ok(()) => {
                        let wrote_header = header_was_pending && !header_pending;
                        Ok(commit_batch(&mut s, batch, 1, wrote_header, bom_consumed))
                    }
                    Err(info) => Err(info),
                }
            }
        };
        match encoded {
            Ok(text) => Ok(gc.alloc_str(&text)),
            Err(info) => Err(throw_info(gc, &info)),
        }
    }

    #[allow(unsafe_code)]
    fn _encode_rows<'s>(
        gc: &mut Gc<'s>,
        _type_param_0_t: Type<'s>,
        w: Root<'s, Writer::Instance>,
        rows: Root<'s, Array<Any>>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(st) = writer_state_of(gc, &w) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Closed, "writer is closed"),
            ));
        };
        let rows_raw = unsafe { __glue::raw_from_root(gc, &rows) };
        let count = unsafe { __glue::array_len(rows_raw) };
        let encoded = {
            let mut s = st.0.lock();
            if s.closed {
                Err(ErrInfo::new(ErrorKind::Closed, "writer is closed"))
            } else {
                let (mut batch, bom_consumed) = begin_batch(&s);
                let mut header_pending = s.opts.auto_header && !s.header_written;
                let header_was_pending = header_pending;
                let mut records: i64 = 0;
                let mut err = None;
                for i in 0..count {
                    if let Some(row) = unsafe { __glue::array_get(rows_raw, i) } {
                        match encode_typed_row(&s.opts, &mut header_pending, &mut batch, row) {
                            Ok(()) => records += 1,
                            Err(info) => {
                                err = Some(info);
                                break;
                            }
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
            Ok(text) => Ok(gc.alloc_str(&text)),
            Err(info) => Err(throw_info(gc, &info)),
        }
    }

    #[allow(unsafe_code)]
    fn _to_markdown<'s>(
        gc: &mut Gc<'s>,
        type_param_0_t: Type<'s>,
        rows: Root<'s, Array<Any>>,
        max_rows: i64,
    ) -> Result<Root<'s, Str>, Panic<'s>> {
        let rows_raw = unsafe { __glue::raw_from_root(gc, &rows) };
        let total_rows = unsafe { __glue::array_len(rows_raw) };
        let max = usize::try_from(max_rows).unwrap_or(0);
        let take_count = total_rows.min(max);

        let class_headers: Option<Vec<String>> = unsafe { __glue::type_object(type_param_0_t) }
            .and_then(|ty_obj| match &ty_obj.ty {
                RealizedTy::Class(head, _) if decl_layout(head) == ObjectLayout::Class => {
                    // SAFETY: layout checked as `Class`.
                    let cls = unsafe { head.declaration.cast::<ClassObject>() };
                    // SAFETY: `cls` points to a live static `ClassObject`.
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
            })
            .or_else(|| {
                unsafe { __glue::array_get(rows_raw, 0) }.and_then(|first| {
                    if __glue::value_layout(first) != Some(ObjectLayout::Instance) {
                        return None;
                    }
                    let cls = instance_class(first)?;
                    // SAFETY: `cls` points to a live `ClassObject`.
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
                })
            });

        let (headers, row_cells): (Vec<String>, Vec<Vec<String>>) = match class_headers {
            Some(headers) => {
                let mut cells = Vec::with_capacity(take_count);
                for i in 0..take_count {
                    let Some(cur_row) = (unsafe { __glue::array_get(rows_raw, i) }) else {
                        continue;
                    };
                    if __glue::value_layout(cur_row) == Some(ObjectLayout::Instance) {
                        let mut row_texts = Vec::with_capacity(headers.len());
                        for fi in 0..headers.len() {
                            let fv = unsafe { __glue::instance_get_field(cur_row, fi) };
                            row_texts.push(md_value_text(fv, true));
                        }
                        cells.push(row_texts);
                    } else {
                        cells.push(vec!["<unrepresentable>".to_owned(); headers.len()]);
                    }
                }
                (headers, cells)
            }
            None => {
                let mut cells = Vec::with_capacity(take_count);
                for i in 0..take_count {
                    if let Some(cur_row) = unsafe { __glue::array_get(rows_raw, i) } {
                        cells.push(vec![md_value_text(cur_row, false)]);
                    }
                }
                (vec!["value".to_owned()], cells)
            }
        };

        let rendered = render_markdown(&headers, &row_cells, total_rows);
        Ok(gc.alloc_str(&rendered))
    }
}

impl crate::bindings::csv::Reader::Rust for Natives {
    fn skipped<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<Root<'s, Array<Error::Instance>>, Panic<'s>> {
        let Some(st) = reader_state_of(gc, &this) else {
            return Ok(gc.array_builder::<Error::Instance>(0).finish());
        };
        let owned: Vec<Error::Owned> =
            st.0.lock()
                .skipped
                .iter()
                .map(ErrInfo::to_owned_error)
                .collect();
        Ok(gc.alloc_owned(owned))
    }

    fn skipped_count<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<i64, Panic<'s>> {
        Ok(reader_state_of(gc, &this).map_or(0, |st| st.0.lock().skipped_count))
    }

    fn position<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<Root<'s, Position::Instance>, Panic<'s>> {
        let (byte, line, record) = reader_state_of(gc, &this).map_or((0, 1, 0), |st| {
            let s = st.0.lock();
            (s.byte, s.line, s.record)
        });
        Ok(gc.alloc_owned(Position::Owned { byte, line, record }))
    }

    fn _poll<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(st) = reader_state_of(gc, &this) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Closed, "reader is closed"),
            ));
        };
        let polled = {
            let mut s = st.0.lock();
            poll_record(&mut s)
        };
        match polled {
            Ok(Polled::NeedData) => Ok(gc.alloc_owned(_NeedData::Owned {}).into_any()),
            Ok(Polled::Done) => Ok(gc.alloc_owned(Done::Owned {}).into_any()),
            Ok(Polled::Skipped(info)) => Ok(gc
                .alloc_owned(_Skip::Owned {
                    error: info.to_owned_error(),
                })
                .into_any()),
            Ok(Polled::Rec(rd)) => Ok(RecordMod::instance(gc, crate::csv::Record(rd)).into_any()),
            Err(info) => Err(throw_info(gc, &info)),
        }
    }

    fn _poll_headers<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<Root<'s, Any>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(st) = reader_state_of(gc, &this) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Closed, "reader is closed"),
            ));
        };
        let polled = {
            let mut s = st.0.lock();
            poll_headers(&mut s)
        };
        match polled {
            Ok(HeadersPolled::NeedData) => Ok(gc.alloc_owned(_NeedData::Owned {}).into_any()),
            Ok(HeadersPolled::Ready(names)) => {
                Ok(gc.alloc_owned(_Headers::Owned { names }).into_any())
            }
            Err(info) => Err(throw_info(gc, &info)),
        }
    }

    fn _feed<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
        chunk: Root<'s, Bytes>,
    ) -> Result<(), Panic<'s>> {
        if let Some(st) = reader_state_of(gc, &this) {
            st.0.lock().buf.extend_from_slice(&gc.bytes(&chunk));
        }
        Ok(())
    }

    fn _feed_eof<'s>(gc: &mut Gc<'s>, this: Root<'s, Reader::Instance>) -> Result<(), Panic<'s>> {
        if let Some(st) = reader_state_of(gc, &this) {
            st.0.lock().eof = true;
        }
        Ok(())
    }

    fn _mark_closed<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<(), Panic<'s>> {
        if let Some(st) = reader_state_of(gc, &this) {
            st.0.lock().closed = true;
        }
        Ok(())
    }

    fn _mark_exhausted<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Reader::Instance>,
    ) -> Result<(), Panic<'s>> {
        if let Some(st) = reader_state_of(gc, &this) {
            st.0.lock().finished = true;
        }
        Ok(())
    }
}

impl crate::bindings::csv::Record::Rust for crate::csv::Record {
    fn fields<'s>(&self, gc: &mut Gc<'s>) -> Result<Root<'s, Array<Str>>, Panic<'s>> {
        let texts: Vec<String> = self.0.cells.iter().map(|c| c.text.clone()).collect();
        Ok(gc.alloc_owned(texts))
    }

    fn length<'s>(&self, _gc: &mut Gc<'s>) -> Result<i64, Panic<'s>> {
        Ok(self.0.cells.len() as i64)
    }

    fn position<'s>(&self, gc: &mut Gc<'s>) -> Result<Root<'s, Position::Instance>, Panic<'s>> {
        Ok(gc.alloc_owned(Position::Owned {
            byte: self.0.byte,
            line: self.0.line,
            record: self.0.record,
        }))
    }

    fn to_map<'s>(
        &self,
        gc: &mut Gc<'s>,
    ) -> Result<Root<'s, Map<Str, Str>>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(header) = &self.0.header else {
            let info = ErrInfo::new(
                ErrorKind::Header,
                "to_map requires headers (has_header = true or the headers option)",
            )
            .at(self.0.line, self.0.record);
            return Err(throw_info(gc, &info));
        };
        if !header.dup.is_empty() {
            let dup = header
                .names
                .iter()
                .find(|n| header.dup.contains(*n))
                .cloned()
                .unwrap_or_default();
            let mut info = ErrInfo::new(
                ErrorKind::Header,
                format!("to_map requires unique headers; `{dup}` is duplicated"),
            )
            .at(self.0.line, self.0.record);
            info.column = Some(dup);
            return Err(throw_info(gc, &info));
        }

        let mut builder = gc.map_builder::<Str, Str>(header.names.len());
        for (i, name) in header.names.iter().enumerate() {
            let text = self.0.cells.get(i).map_or("", |c| c.text.as_str());
            let _ = gc.try_scoped_unit::<std::convert::Infallible>(|sub| {
                let k_root = sub.alloc_str(name);
                let v_root = sub.alloc_str(text);
                builder.insert(sub, k_root, v_root);
                Ok(())
            });
        }
        Ok(builder.finish())
    }
}

impl crate::bindings::csv::Writer::Rust for Natives {
    fn records_written<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Writer::Instance>,
    ) -> Result<i64, Panic<'s>> {
        Ok(writer_state_of(gc, &this).map_or(0, |st| st.0.lock().records_written))
    }

    fn text<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Writer::Instance>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let text = writer_state_of(gc, &this).and_then(|st| st.0.lock().buffer.clone());
        match text {
            Some(t) => Ok(gc.alloc_str(&t)),
            None => Err(throw_info(
                gc,
                &ErrInfo::new(
                    ErrorKind::Options,
                    "text() is only available on buffer writers (baml.csv.buffer)",
                ),
            )),
        }
    }

    #[allow(unsafe_code)]
    fn _encode_record<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Writer::Instance>,
        record: Root<'s, Array<Option<Any>>>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(st) = writer_state_of(gc, &this) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Closed, "writer is closed"),
            ));
        };
        let record_raw = unsafe { __glue::raw_from_root(gc, &record) };
        let len = unsafe { __glue::array_len(record_raw) };
        let encoded = {
            let mut s = st.0.lock();
            if s.closed {
                Err(ErrInfo::new(ErrorKind::Closed, "writer is closed"))
            } else {
                let mut cells = Vec::with_capacity(len);
                let mut cell_err = None;
                for i in 0..len {
                    let v = unsafe { __glue::array_get(record_raw, i) }.unwrap_or(RawVal::NULL);
                    match value_cell_text(v, &s.opts.null_value) {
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
            Ok(text) => Ok(gc.alloc_str(&text)),
            Err(info) => Err(throw_info(gc, &info)),
        }
    }

    fn _encode_header<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Writer::Instance>,
        names: Root<'s, Array<Str>>,
    ) -> Result<Root<'s, Str>, GcThrow<'s, Root<'s, Error::Instance>>> {
        let Some(st) = writer_state_of(gc, &this) else {
            return Err(throw_info(
                gc,
                &ErrInfo::new(ErrorKind::Closed, "writer is closed"),
            ));
        };
        let len = gc.array_len(&names);
        let mut name_texts = Vec::with_capacity(len);
        for i in 0..len {
            if let Some(v) = gc.array_get(&names, i) {
                name_texts.push(v.as_str().to_owned());
            }
        }
        let encoded = {
            let mut s = st.0.lock();
            if s.closed {
                Err(ErrInfo::new(ErrorKind::Closed, "writer is closed"))
            } else if s.records_written > 0 {
                Err(ErrInfo::new(
                    ErrorKind::Header,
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
            Ok(text) => Ok(gc.alloc_str(&text)),
            Err(info) => Err(throw_info(gc, &info)),
        }
    }

    fn _bytes_written<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Writer::Instance>,
    ) -> Result<i64, Panic<'s>> {
        Ok(writer_state_of(gc, &this).map_or(0, |st| st.0.lock().bytes_written))
    }

    fn _mark_closed<'s>(
        gc: &mut Gc<'s>,
        this: Root<'s, Writer::Instance>,
    ) -> Result<(), Panic<'s>> {
        if let Some(st) = writer_state_of(gc, &this) {
            st.0.lock().closed = true;
        }
        Ok(())
    }
}
