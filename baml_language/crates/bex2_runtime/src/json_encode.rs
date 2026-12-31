//! Turning BAML values into JSON.
//!
//! One `Encoder` walks a value and reports what it finds to a `JsonSink`:
//! `JsonText` writes text (`baml.json.stringify`, and every value a program
//! returns to its host, on native and wasm alike), and `JsonTree` builds the
//! [`JsonNode`] behind `baml.json.from`.
//!
//! The walk stops at a class with a custom `ToJson` hook (`Encoded::Hook`).
//! `resumable::JsonEncodeDriver` runs the hook and continues the walk. Wasm
//! programs without such hooks do not link that driver.

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
};

use baml_type::{Literal, RealizedTy};
use bex2_abi::{OSWorker, RtError, bigint_limbs_ptr, value_as_raw_ptr, value_layout};
use bex2_heap_types::{
    BigIntObject, ClassKind, ClassObject, EnumVariantObject, MapObject, ObjectLayout, Ref, ThinPtr,
    TypeAliasObject, TypeHead, TypeObject, Value,
};

use crate::{
    json::{JsonNode, enum_variant_json_key, field_json_key},
    ops::{HookKind, bigint_limbs, instance_class_ref, read_str, unwrap_cells},
    value_walk::{
        ActiveContainers, HookLookup, Roots, WorkerRoots, array_element, instance_field,
        tuple_element,
    },
};

const MAX_INDENT: usize = 10;

/// The most JSON one call may produce, on every target.
///
/// A small value can stand for a huge document: 40 lists that each hold the
/// previous one twice are a terabyte of JSON. Without a limit such a call uses
/// up the machine's memory. The limit is on output, not on nesting or on the
/// number of values, because only output costs memory. It is just under the
/// longest string V8 can hold, so a JavaScript host can take any result.
/// Running out of memory earlier, as a small wasm memory can, is the same
/// error.
const MAX_OUTPUT_BYTES: usize = 512 * 1024 * 1024 - 1024;

/// After this many values, a walk checks once whether it can ever finish within
/// [`MAX_OUTPUT_BYTES`]. Writing 512 MiB only to refuse it takes over a minute
/// on wasm.
const LONG_WALK: usize = 1 << 20;

// ============================================================================
// Errors and options
// ============================================================================

/// Structured JSON serialization error matching `baml.json.SerializationError`.
#[derive(Debug)]
pub(crate) struct SerializeErr {
    pub(crate) message: String,
    pub(crate) path: String,
    pub(crate) reason: &'static str,
}

impl SerializeErr {
    pub(crate) fn new(reason: &'static str, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
            reason,
        }
    }
}

pub(crate) fn throw_json_serialization_error(w: &mut OSWorker, err: &SerializeErr) {
    w.throw_error(RtError::JsonSerializationError {
        message: &err.message,
        path: &err.path,
        reason: err.reason,
    });
}

/// How `json.stringify` and `json.from` name and select fields.
#[derive(Clone, Copy, Default)]
pub(crate) struct JsonWriteOpts {
    pub(crate) aliased: bool,
    pub(crate) omit_nulls: bool,
}

/// Validates `baml.json.stringify`'s `indent: int | string` argument.
pub(crate) unsafe fn validate_indent(indent: Value) -> Result<String, SerializeErr> {
    if let Some(count) = indent.as_int() {
        return match usize::try_from(count) {
            Ok(n) if n <= MAX_INDENT => Ok(" ".repeat(n)),
            Ok(_) => Err(SerializeErr::new(
                "indent",
                format!("indent must be at most {MAX_INDENT} spaces, got {count}"),
            )),
            Err(_) => Err(SerializeErr::new(
                "indent",
                format!("indent must not be negative, got {count}"),
            )),
        };
    }
    if let Some(text) = unsafe { read_str(indent) } {
        let width = text.chars().count();
        if width > MAX_INDENT {
            return Err(SerializeErr::new(
                "indent",
                format!("indent must be at most {MAX_INDENT} characters, got {width}"),
            ));
        }
        if text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')) {
            return Ok(text.to_owned());
        }
        return Err(SerializeErr::new(
            "indent",
            format!("indent must hold only spaces, tabs, and line breaks, got {text:?}"),
        ));
    }
    Err(SerializeErr::new(
        "indent",
        "indent must be an int or string",
    ))
}

// ============================================================================
// Text
// ============================================================================

/// Passes `text` as a JSON string, quotes included, to `put` piece by piece.
fn escape_json(text: &str, mut put: impl FnMut(&str)) {
    const HEX: &str = "0123456789abcdef";
    put("\"");
    let mut start = 0;
    for (i, byte) in text.bytes().enumerate() {
        if byte >= 0x20 && byte != b'"' && byte != b'\\' {
            continue;
        }
        put(&text[start..i]);
        start = i + 1;
        let short = match byte {
            b'"' => "\\\"",
            b'\\' => "\\\\",
            0x08 => "\\b",
            0x0c => "\\f",
            b'\n' => "\\n",
            b'\r' => "\\r",
            b'\t' => "\\t",
            _ => {
                put(if byte < 0x10 { "\\u000" } else { "\\u001" });
                let low = usize::from(byte & 0x0f);
                &HEX[low..=low]
            }
        };
        put(short);
    }
    put(&text[start..]);
    put("\"");
}

/// Appends a JSON-escaped string (including surrounding quotes) to `out`.
pub fn write_escaped_str(out: &mut String, s: &str) {
    escape_json(s, |piece| out.push_str(piece));
}

/// A short piece of ASCII built on the stack.
struct Ascii {
    buf: [u8; 32],
    len: usize,
}

impl Ascii {
    const fn new() -> Self {
        Self {
            buf: [0; 32],
            len: 0,
        }
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or_default()
    }
}

impl std::fmt::Write for Ascii {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let end = self.len + s.len();
        let slot = self.buf.get_mut(self.len..end).ok_or(std::fmt::Error)?;
        slot.copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

fn write_int(i: i64, put: impl FnOnce(&str)) {
    let mut buf = [0u8; 20];
    let mut at = buf.len();
    let mut rest = i.unsigned_abs();
    loop {
        at -= 1;
        #[allow(clippy::cast_possible_truncation)]
        {
            buf[at] = b'0' + (rest % 10) as u8;
        }
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if i < 0 {
        at -= 1;
        buf[at] = b'-';
    }
    put(std::str::from_utf8(&buf[at..]).unwrap_or_default());
}

/// Passes the shortest decimal that reads back as the finite float `f` to
/// `put`: `1.0`, `0.0001`, `1e-7`, `1e+300`. Always has a `.` or an exponent,
/// so that a whole float does not read back as an integer.
fn write_float(f: f64, mut put: impl FnMut(&str)) {
    const ZEROS: &str = "0000000000000000";
    let mut text = Ascii::new();
    // At most 25 bytes: sign, 17 digits, point, and an exponent.
    let _ = write!(text, "{f:e}");
    // Two decimals can be equally short and equally close, such as
    // 1658206780088562.2 and .3 for a float ending in .25. Rust writes the upper
    // one. JavaScript and `serde_json` write the even one, which is also what
    // rounding the exact value to that many digits gives. Floats are closer
    // together just below a power of two, so there the result may be another
    // float.
    let (digits, exponent) = text.as_str().split_once('e').unwrap_or_default();
    let (count, last) = digits
        .bytes()
        .filter(u8::is_ascii_digit)
        .fold((0_u32, 0), |(n, _), b| (n + 1, b));
    // A float with this many bits after the point has as many decimals. If two
    // decimals are equally close, they have one less.
    let bits = f.to_bits();
    let mantissa = bits << 12 >> 12 | 1 << 52;
    let decimals = 1075 - (bits << 1 >> 53).cast_signed() - i64::from(mantissa.trailing_zeros());
    let tie_decimals = exponent
        .parse()
        .map_or(0, |exp: i64| i64::from(count) - exp);
    if count >= 16 && last % 2 == 1 && (decimals <= 0 || decimals == tie_decimals) {
        let mut even = Ascii::new();
        let _ = write!(even, "{f:.*e}", count as usize - 1);
        if f.to_bits() << 12 != 0 || even.as_str().parse() == Ok(f) {
            text = even;
        }
    }
    let mut text = text.as_str();
    if let Some(magnitude) = text.strip_prefix('-') {
        put("-");
        text = magnitude;
    }
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let exp: i32 = exponent.parse().unwrap_or_default();
    let (first, rest) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    match exp {
        0..=15 => {
            let whole = usize::try_from(exp).unwrap_or_default();
            put(first);
            if rest.len() <= whole {
                put(rest);
                put(&ZEROS[..whole - rest.len()]);
                put(".0");
            } else {
                put(&rest[..whole]);
                put(".");
                put(&rest[whole..]);
            }
        }
        -5..=-1 => {
            put("0.");
            put(&ZEROS[..usize::try_from(-exp - 1).unwrap_or_default()]);
            put(first);
            put(rest);
        }
        _ => {
            put(first);
            if !rest.is_empty() {
                put(".");
                put(rest);
            }
            put(if exp < 0 { "e" } else { "e+" });
            put(exponent);
        }
    }
}

/// Appends the base-10 text of canonical little-endian two's-complement limbs.
pub(crate) fn write_twos_comp_decimal(limbs: &[u64], out: &mut String) {
    /// The most digits a limb holds.
    const BASE: u64 = 10_u64.pow(19);
    /// `floor((2^128 - 1) / BASE) - 2^64`, for dividing by multiplying.
    #[allow(clippy::cast_possible_truncation)]
    const INVERSE: u64 = (u128::MAX / BASE as u128) as u64;
    /// Divides `high * 2^64 + low` by `BASE`, `high` being less than `BASE`:
    /// Möller and Granlund, "Improved division by invariant integers",
    /// algorithm 4. It needs the top bit of `BASE`, which is set.
    #[inline]
    fn divide(high: u64, low: u64) -> (u64, u64) {
        let guess =
            u128::from(INVERSE) * u128::from(high) + ((u128::from(high) << 64) | u128::from(low));
        #[allow(clippy::cast_possible_truncation)]
        let (mut quot, bound) = (((guess >> 64) as u64).wrapping_add(1), guess as u64);
        let mut rem = low.wrapping_sub(quot.wrapping_mul(BASE));
        if rem > bound {
            quot = quot.wrapping_sub(1);
            rem = rem.wrapping_add(BASE);
        }
        if rem >= BASE {
            quot = quot.wrapping_add(1);
            rem -= BASE;
        }
        (quot, rem)
    }
    if let [limb] = limbs {
        let _ = write!(out, "{}", limb.cast_signed());
        return;
    }
    let negative = limbs.last().is_some_and(|&l| l >> 63 == 1);
    let mut carry = negative;
    let mut rest = limbs.to_vec();
    if negative {
        for limb in &mut rest {
            (*limb, carry) = (!*limb).overflowing_add(u64::from(carry));
        }
    }
    // Least significant first.
    let mut chunks: Vec<u64> = Vec::with_capacity(rest.len() + rest.len() / 64 + 1);
    loop {
        while rest.last() == Some(&0) {
            rest.pop();
        }
        if rest.is_empty() {
            break;
        }
        // One pass divides several times over, which lets the processor work on
        // the divisions in parallel.
        let mut rems = [0; 4];
        let rems = &mut rems[..if rest.len() < 8 { 1 } else { 4 }];
        for limb in rest.iter_mut().rev() {
            for rem in &mut *rems {
                (*limb, *rem) = divide(*rem, *limb);
            }
        }
        chunks.extend_from_slice(rems);
    }
    while chunks.last() == Some(&0) {
        chunks.pop();
    }
    if negative {
        out.push('-');
    }
    let _ = write!(out, "{}", chunks.pop().unwrap_or(0));
    for chunk in chunks.iter().rev() {
        let _ = write!(out, "{chunk:019}");
    }
}

/// Appends the base-10 text of a `bigint` value.
///
/// # Safety
/// `val` must be a live `BigInt`.
pub(crate) unsafe fn write_bigint(val: Value, out: &mut String) {
    let raw = value_as_raw_ptr(val);
    #[allow(clippy::cast_possible_truncation)]
    let limbs = unsafe {
        let obj = ThinPtr::<BigIntObject>::from_addr(std::ptr::NonNull::new_unchecked(raw.cast()));
        std::slice::from_raw_parts(bigint_limbs_ptr(raw), *obj.as_ref().limb_count() as usize)
    };
    write_twos_comp_decimal(limbs, out);
}

// ============================================================================
// Sinks
// ============================================================================

/// Receives a JSON document from an [`Encoder`], one piece at a time.
pub(crate) trait JsonSink {
    fn null(&mut self);
    fn bool(&mut self, b: bool);
    fn int(&mut self, i: i64);
    /// Returns `false` if the sink has no form for `f`.
    fn float(&mut self, f: f64) -> bool;
    /// # Safety
    /// `val` must be a live `BigInt`.
    unsafe fn bigint(&mut self, val: Value);
    fn string(&mut self, s: &str);
    fn begin_array(&mut self);
    /// Announces the next array element.
    fn element(&mut self);
    fn end_array(&mut self);
    fn begin_object(&mut self);
    /// Announces the next object member.
    fn key(&mut self, key: &str);
    fn end_object(&mut self);
    /// Why the sink stopped taking output, if it did.
    fn failure(&self) -> Option<&'static str>;
    /// Takes the finished document as a BAML value: a `string` for text, a
    /// `json` value for a tree.
    fn finish(&mut self, w: &mut OSWorker) -> Value;
}

const TOO_LARGE: &str = "the JSON is larger than 512 MiB";
const OUT_OF_MEMORY: &str = "not enough memory for the JSON";

/// Writes JSON text.
pub(crate) struct JsonText {
    out: String,
    /// Written once per nesting level at the start of each line; empty for
    /// compact text.
    indent: String,
    level: usize,
    /// The container has a member already, so the next one needs a comma.
    comma: bool,
    failure: Option<&'static str>,
}

impl JsonText {
    pub(crate) fn new(indent: String) -> Self {
        Self {
            out: String::new(),
            indent,
            level: 0,
            comma: false,
            failure: None,
        }
    }

    #[inline]
    fn put(&mut self, s: &str) {
        if self.out.capacity() - self.out.len() >= s.len() || self.grow(s.len()) {
            self.out.push_str(s);
        }
    }

    #[cold]
    fn grow(&mut self, more: usize) -> bool {
        if self.failure.is_none() {
            if self.out.len() + more > MAX_OUTPUT_BYTES {
                self.failure = Some(TOO_LARGE);
            } else if self.out.try_reserve(more).is_err() {
                self.failure = Some(OUT_OF_MEMORY);
            }
        }
        self.failure.is_none()
    }

    fn new_line(&mut self) {
        if !self.indent.is_empty() {
            self.put("\n");
            let indent = std::mem::take(&mut self.indent);
            for _ in 0..self.level {
                self.put(&indent);
            }
            self.indent = indent;
        }
    }

    fn begin(&mut self, open: &str) {
        self.put(open);
        self.level += 1;
        self.comma = false;
    }

    fn end(&mut self, close: &str) {
        self.level -= 1;
        if self.comma {
            self.new_line();
        }
        self.put(close);
        self.comma = true;
    }
}

impl JsonSink for JsonText {
    fn null(&mut self) {
        self.put("null");
    }

    fn bool(&mut self, b: bool) {
        self.put(if b { "true" } else { "false" });
    }

    fn int(&mut self, i: i64) {
        write_int(i, |s| self.put(s));
    }

    fn float(&mut self, f: f64) -> bool {
        if f.is_finite() {
            write_float(f, |s| self.put(s));
        }
        f.is_finite()
    }

    unsafe fn bigint(&mut self, val: Value) {
        let mut digits = String::new();
        unsafe { write_bigint(val, &mut digits) };
        self.put(&digits);
    }

    fn string(&mut self, s: &str) {
        escape_json(s, |piece| self.put(piece));
    }

    fn begin_array(&mut self) {
        self.begin("[");
    }

    #[inline]
    fn element(&mut self) {
        if self.comma {
            self.put(",");
        }
        self.comma = true;
        self.new_line();
    }

    fn end_array(&mut self) {
        self.end("]");
    }

    fn begin_object(&mut self) {
        self.begin("{");
    }

    fn key(&mut self, key: &str) {
        self.element();
        self.string(key);
        self.put(if self.indent.is_empty() { ":" } else { ": " });
    }

    fn end_object(&mut self) {
        self.end("}");
    }

    fn failure(&self) -> Option<&'static str> {
        // Growing usually leaves more room than was asked for.
        let too_large = self.out.len() > MAX_OUTPUT_BYTES;
        self.failure.or(too_large.then_some(TOO_LARGE))
    }

    fn finish(&mut self, w: &mut OSWorker) -> Value {
        w.alloc_string_val(&std::mem::take(&mut self.out))
    }
}

/// Builds a [`JsonNode`], which unlike text can hold NaN and infinities.
pub(crate) struct JsonTree {
    open: Vec<JsonNode>,
    /// The keys of the open objects whose member values are still to come.
    keys: Vec<String>,
    root: JsonNode,
    /// The least this would take as text, so that a tree is never refused
    /// where text would not be.
    bytes: usize,
}

impl JsonTree {
    pub(crate) const fn new() -> Self {
        Self {
            open: Vec::new(),
            keys: Vec::new(),
            root: JsonNode::Null,
            bytes: 0,
        }
    }

    fn put(&mut self, node: JsonNode) {
        // A character and a comma.
        self.bytes += 2;
        match self.open.last_mut() {
            Some(JsonNode::Array(items)) => items.push(node),
            Some(JsonNode::Object(entries)) => {
                entries.push((self.keys.pop().unwrap_or_default(), node));
            }
            _ => self.root = node,
        }
    }

    fn end(&mut self) {
        if let Some(node) = self.open.pop() {
            self.put(node);
        }
    }
}

impl JsonSink for JsonTree {
    fn null(&mut self) {
        self.put(JsonNode::Null);
    }

    fn bool(&mut self, b: bool) {
        self.put(JsonNode::Bool(b));
    }

    fn int(&mut self, i: i64) {
        self.put(JsonNode::Int(i));
    }

    fn float(&mut self, f: f64) -> bool {
        self.put(JsonNode::Float(f));
        true
    }

    unsafe fn bigint(&mut self, val: Value) {
        let limbs = unsafe { bigint_limbs(val) };
        // Over three bits make a digit; the top limb may hold just the sign.
        self.bytes += (limbs.len() - 1) * 16;
        self.put(JsonNode::BigInt(limbs));
    }

    fn string(&mut self, s: &str) {
        self.bytes += s.len();
        self.put(JsonNode::String(s.to_owned()));
    }

    fn begin_array(&mut self) {
        self.open.push(JsonNode::Array(Vec::new()));
    }

    fn element(&mut self) {}

    fn end_array(&mut self) {
        self.end();
    }

    fn begin_object(&mut self) {
        self.open.push(JsonNode::Object(Vec::new()));
    }

    fn key(&mut self, key: &str) {
        self.bytes += key.len() + 3;
        self.keys.push(key.to_owned());
    }

    fn end_object(&mut self) {
        self.end();
    }

    fn failure(&self) -> Option<&'static str> {
        (self.bytes > MAX_OUTPUT_BYTES).then_some(TOO_LARGE)
    }

    fn finish(&mut self, w: &mut OSWorker) -> Value {
        std::mem::replace(&mut self.root, JsonNode::Null).to_baml_json(w)
    }
}

// ============================================================================
// Map keys
// ============================================================================

const BAD_KEY: &str = "JSON object keys must be string, int, bigint, bool, or enum";

fn key_ty_is_serializable(ty: &RealizedTy<TypeHead>, within: &mut Vec<usize>) -> bool {
    match ty {
        RealizedTy::String
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Bool
        | RealizedTy::Enum(_)
        | RealizedTy::EnumVariant(..)
        | RealizedTy::Literal(
            Literal::String(_) | Literal::Int(_) | Literal::Bigint(_) | Literal::Bool(_),
            _,
        ) => true,
        RealizedTy::TypeAlias(head) => {
            let addr = head.declaration().addr().as_ptr() as usize;
            if within.contains(&addr) {
                return false;
            }
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            within.push(addr);
            let ok = key_ty_is_serializable(&alias.definition, within);
            within.pop();
            ok
        }
        RealizedTy::Union(members) => members.iter().any(|m| key_ty_is_serializable(m, within)),
        _ => false,
    }
}

/// Returns `Err(SerializeErr)` if a map's static key type cannot hold JSON object keys
/// (e.g. `map<float, string>`, `map<KeyClass, string>`, `map<int[], string>`),
/// even when the map is empty.
pub(crate) fn check_map_key_type_serializable(
    w: &OSWorker,
    map_ptr: *const MapObject,
) -> Result<(), SerializeErr> {
    let key_ty = unsafe { (*map_ptr).key_ty };
    let sentinels = w.sentinels();
    if key_ty == sentinels.string_type
        || key_ty == sentinels.unknown_type
        || key_ty == sentinels.int_type
        || key_ty == sentinels.bigint_type
        || key_ty == sentinels.bool_type
    {
        return Ok(());
    }
    let key_ty_ref = unsafe { key_ty.as_ref() };
    let mut within = Vec::new();
    if !key_ty_is_serializable(&key_ty_ref.ty, &mut within) {
        return Err(SerializeErr::new("map_key", BAD_KEY));
    }
    Ok(())
}

/// The name of an enum variant in JSON.
fn enum_json_name(ev: &EnumVariantObject, aliased: bool) -> Result<&str, SerializeErr> {
    if aliased && ev.attrs.skip {
        return Err(SerializeErr::new(
            "enum",
            format!(
                "enum variant `{}` is `@sap.Skip`, so JSON has no name for it",
                &*ev.name
            ),
        ));
    }
    Ok(enum_variant_json_key(ev, aliased))
}

/// Encodes a single map key `Value` into a JSON object key string (`string`, `int`,
/// `bigint`, `bool`, or `enum`), respecting enum variant naming and rejecting
/// `@sap.Skip` variants under `Naming.Aliased`.
pub(crate) unsafe fn encode_map_key_str(key: Value, aliased: bool) -> Result<String, SerializeErr> {
    let key = unwrap_cells(key).unwrap_or(key);
    if let Some(s) = unsafe { read_str(key) } {
        return Ok(s.to_owned());
    }
    if let Some(i) = key.as_int() {
        let mut out = String::new();
        write_int(i, |s| out.push_str(s));
        return Ok(out);
    }
    if let Some(b) = key.as_boolean() {
        return Ok(if b { "true" } else { "false" }.to_owned());
    }
    match unsafe { value_layout(key) } {
        Some(ObjectLayout::BigInt) => {
            let mut out = String::new();
            unsafe { write_bigint(key, &mut out) };
            Ok(out)
        }
        Some(ObjectLayout::EnumVariant) => {
            let ev = unsafe { &*value_as_raw_ptr(key).cast::<EnumVariantObject>() };
            enum_json_name(ev, aliased).map(str::to_owned)
        }
        _ => Err(SerializeErr::new("map_key", BAD_KEY)),
    }
}

/// A member of an object whose keys had to be worked out up front.
struct Member {
    key: String,
    /// Root index of the value.
    value: usize,
    /// The key came from a map rather than a class field.
    from_map: bool,
}

/// The members of a map whose `len` entries were pushed at root `first`, or an
/// error for a key with no JSON form or two keys with the same one, such as
/// `1` and `"1"`.
fn map_members(
    w: &OSWorker,
    roots: &impl Roots,
    (first, len): (usize, usize),
    aliased: bool,
) -> Result<Vec<Member>, SerializeErr> {
    let mut members = Vec::with_capacity(len);
    let mut bad_key = None;
    for i in 0..len {
        // SAFETY: a live rooted value.
        match unsafe { encode_map_key_str(roots.get(w, first + 2 * i), aliased) } {
            Ok(key) => members.push(Member {
                key,
                value: first + 2 * i + 1,
                from_map: true,
            }),
            Err(e) => {
                bad_key = Some(e);
                break;
            }
        }
    }
    let mut seen: HashSet<&str> = HashSet::with_capacity(members.len());
    for m in &members {
        if !seen.insert(&m.key) {
            return Err(SerializeErr::new(
                "map_key",
                format!("duplicate JSON object key `{}` after key conversion", m.key),
            ));
        }
    }
    bad_key.map_or(Ok(members), Err)
}

// ============================================================================
// Encoder
// ============================================================================

/// How far an [`Encoder`] got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoded {
    /// The document is complete.
    Done,
    /// The instance at this root has a custom `ToJson` hook, which must run
    /// before the walk can go on.
    Hook(usize),
}

/// A container the walk is inside of. `root` is its first root: leaving it
/// drops that root and everything above.
struct Frame {
    root: usize,
    /// The next child to visit.
    next: usize,
    opts: JsonWriteOpts,
    kind: FrameKind,
}

enum FrameKind {
    Array,
    Tuple,
    /// A map with only string keys. Entry `i` is at roots `first + 2 * i` and
    /// `first + 2 * i + 1`.
    StringMap {
        first: usize,
        len: usize,
    },
    /// A class instance. The value of field `i` is at root `first + i`: hooks
    /// run while the walk is inside, and must not change what it writes.
    Fields {
        first: usize,
    },
    Members(Vec<Member>),
}

#[derive(Clone, Copy)]
struct Task {
    val: Value,
    opts: JsonWriteOpts,
    skip_hook: bool,
}

/// The walk. Holds no values, only root indices, so it can outlive a call that
/// collects garbage.
pub(crate) struct Encoder<S> {
    sink: S,
    /// A hook may change the containers being written, whose values were taken
    /// before, so what they hold no longer says how long the text will be.
    hook_ran: bool,
    hooks: HookLookup,
    frames: Vec<Frame>,
    active: ActiveContainers,
    /// The instance whose hook is running, and the options it was reached with.
    waiting: Option<(usize, JsonWriteOpts)>,
    /// How many values the walk has written.
    written: usize,
}

impl<S: JsonSink> Encoder<S> {
    pub(crate) fn new(sink: S, hooks: HookLookup) -> Self {
        Self {
            sink,
            hook_ran: false,
            hooks,
            frames: Vec::new(),
            active: ActiveContainers::new(),
            waiting: None,
            written: 0,
        }
    }

    /// The finished document as a BAML value.
    pub(crate) fn finish(&mut self, w: &mut OSWorker) -> Value {
        self.sink.finish(w)
    }

    /// Starts encoding `val`; `skip_hook` ignores a hook on `val` itself.
    pub(crate) fn start(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        val: Value,
        opts: JsonWriteOpts,
        skip_hook: bool,
    ) -> Result<Encoded, SerializeErr> {
        self.run(
            w,
            roots,
            Task {
                val,
                opts,
                skip_hook,
            },
        )
    }

    /// Continues after a hook returned `val`, which takes the instance's place.
    ///
    /// A custom `ToJson` owns its whole subtree: outer `naming` and
    /// `omit_nulls` do not reach inside it.
    pub(crate) fn resume(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        val: Value,
    ) -> Result<Encoded, SerializeErr> {
        if let Some((root, _)) = self.waiting.take() {
            roots.truncate(w, root);
        }
        self.hook_ran = true;
        let opts = JsonWriteOpts::default();
        self.run(
            w,
            roots,
            Task {
                val,
                opts,
                skip_hook: false,
            },
        )
    }

    /// Continues when the instance turned out to have no hook to run.
    pub(crate) fn resume_without_hook(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
    ) -> Result<Encoded, SerializeErr> {
        let (root, opts) = self.waiting.take().unwrap_or_default();
        let val = roots.get(w, root);
        roots.truncate(w, root);
        self.run(
            w,
            roots,
            Task {
                val,
                opts,
                skip_hook: true,
            },
        )
    }

    /// The error for a hook that threw, `message` being what it threw.
    pub(crate) fn hook_failed(
        &self,
        w: &OSWorker,
        roots: &impl Roots,
        message: String,
    ) -> SerializeErr {
        self.at_path(w, roots, SerializeErr::new("unserializable", message))
    }

    fn run(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        task: Task,
    ) -> Result<Encoded, SerializeErr> {
        let mut task = Some(task);
        loop {
            if let Some(t) = task.take() {
                match self.visit(w, roots, t) {
                    Ok(None) => {}
                    Ok(Some(hook)) => return Ok(hook),
                    Err(e) => return Err(self.at_path(w, roots, e)),
                }
            }
            self.written += 1;
            if self.written == LONG_WALK
                && !self.hook_ran
                && let Some(outer) = self.frames.first()
                && least_text(w, roots.get(w, outer.root), self.hooks, outer.opts)
                    > MAX_OUTPUT_BYTES
            {
                return Err(SerializeErr::new("too_large", TOO_LARGE));
            }
            if let Some(message) = self.sink.failure() {
                return Err(SerializeErr::new("too_large", message));
            }
            let Some(frame) = self.frames.last_mut() else {
                return Ok(Encoded::Done);
            };
            let i = frame.next;
            frame.next += 1;
            let opts = frame.opts;
            let container = roots.get(w, frame.root);
            // SAFETY: `container` is the live object the frame was made for.
            let child = match &frame.kind {
                FrameKind::Array => {
                    let child = unsafe { array_element(container, i) };
                    if child.is_some() {
                        self.sink.element();
                    }
                    child
                }
                FrameKind::Tuple => {
                    let child = unsafe { tuple_element(container, i) };
                    if child.is_some() {
                        self.sink.element();
                    }
                    child
                }
                FrameKind::StringMap { first, len } => (i < *len).then(|| {
                    let key = roots.get(w, first + 2 * i);
                    let key = unwrap_cells(key).unwrap_or(key);
                    self.sink.key(unsafe { read_str(key) }.unwrap_or_default());
                    roots.get(w, first + 2 * i + 1)
                }),
                FrameKind::Fields { first } => {
                    let cls = unsafe { instance_class_ref(container).unwrap_unchecked() };
                    let Some(field) = cls.fields().get(i) else {
                        self.leave(w, roots);
                        continue;
                    };
                    let val = roots.get(w, first + i);
                    if (opts.aliased && field.attrs.skip)
                        || ((opts.omit_nulls || field.attrs.json_omit_null) && val.is_null())
                    {
                        continue;
                    }
                    self.sink.key(field_json_key(field, opts.aliased));
                    Some(val)
                }
                FrameKind::Members(members) => members.get(i).map(|m| {
                    self.sink.key(&m.key);
                    roots.get(w, m.value)
                }),
            };
            match child {
                Some(val) => {
                    task = Some(Task {
                        val,
                        opts,
                        skip_hook: false,
                    });
                }
                None => self.leave(w, roots),
            }
        }
    }

    fn leave(&mut self, w: &mut OSWorker, roots: &impl Roots) {
        let Some(frame) = self.frames.pop() else {
            return;
        };
        match frame.kind {
            FrameKind::Array | FrameKind::Tuple => self.sink.end_array(),
            _ => self.sink.end_object(),
        }
        self.active.leave(w, roots);
        roots.truncate(w, frame.root);
    }

    /// Writes a leaf or opens a container.
    fn visit(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        task: Task,
    ) -> Result<Option<Encoded>, SerializeErr> {
        let Task {
            val,
            opts,
            skip_hook,
        } = task;
        let val = unwrap_cells(val).unwrap_or(val);
        if val.is_null() {
            self.sink.null();
            return Ok(None);
        }
        if let Some(b) = val.as_boolean() {
            self.sink.bool(b);
            return Ok(None);
        }
        if let Some(i) = val.as_int() {
            self.sink.int(i);
            return Ok(None);
        }
        if let Some(f) = val.as_float() {
            if self.sink.float(f) {
                return Ok(None);
            }
            let label = if f.is_nan() {
                "NaN"
            } else if f.is_sign_positive() {
                "inf"
            } else {
                "-inf"
            };
            return Err(SerializeErr::new(
                "non_finite",
                format!("{label} has no JSON form: a JSON number is finite"),
            ));
        }
        // SAFETY: `val` is a live value.
        let Some(layout) = (unsafe { value_layout(val) }) else {
            return Err(SerializeErr::new(
                "unserializable",
                format!(
                    "cannot serialize immediate value {:?} to JSON",
                    val.header().type_tag()
                ),
            ));
        };
        // SAFETY (whole match): each arm reads `val` as the object its layout
        // names.
        match layout {
            ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
                self.sink
                    .string(unsafe { read_str(val) }.unwrap_or_default());
            }
            ObjectLayout::BigInt => unsafe { self.sink.bigint(val) },
            ObjectLayout::EnumVariant => {
                let ev = unsafe { &*value_as_raw_ptr(val).cast::<EnumVariantObject>() };
                self.sink.string(enum_json_name(ev, opts.aliased)?);
            }
            ObjectLayout::Array => {
                let root = self.enter(w, roots, val, "array")?;
                self.sink.begin_array();
                self.push_frame(root, opts, FrameKind::Array);
            }
            ObjectLayout::Tuple => {
                let root = self.enter(w, roots, val, "tuple")?;
                self.sink.begin_array();
                self.push_frame(root, opts, FrameKind::Tuple);
            }
            ObjectLayout::Map => {
                let root = self.enter(w, roots, val, "map")?;
                // `enter` may have moved the map.
                let map = value_as_raw_ptr(roots.get(w, root)).cast();
                check_map_key_type_serializable(w, map)?;
                let (first, len) = roots.push_map_entries(w, root);
                let all_strings = (0..len).all(|i| {
                    let key = roots.get(w, first + 2 * i);
                    unsafe { read_str(unwrap_cells(key).unwrap_or(key)) }.is_some()
                });
                let kind = if all_strings {
                    FrameKind::StringMap { first, len }
                } else {
                    FrameKind::Members(map_members(w, roots, (first, len), opts.aliased)?)
                };
                self.sink.begin_object();
                self.push_frame(root, opts, kind);
            }
            ObjectLayout::Instance | ObjectLayout::RustInstance => {
                let cls = unsafe { instance_class_ref(val).unwrap_unchecked() };
                let root = if layout == ObjectLayout::Instance {
                    self.enter(w, roots, val, "class instance")?
                } else {
                    roots.push(w, val)
                };
                if !skip_hook
                    && self
                        .hooks
                        .has_hook(w, cls, roots.get(w, root), HookKind::ToJson)
                {
                    if layout == ObjectLayout::Instance {
                        self.active.leave(w, roots);
                    }
                    self.waiting = Some((root, opts));
                    return Ok(Some(Encoded::Hook(root)));
                }
                if layout == ObjectLayout::RustInstance || cls.kind().contains(ClassKind::RUST) {
                    return Err(SerializeErr::new(
                        "unserializable",
                        format!("cannot serialize native class `{}` to JSON", &**cls.name()),
                    ));
                }
                // A `@baml.json.Fallback` class encodes directly as its raw map.
                if let Some(i) = cls.fields().iter().position(|f| f.attrs.json_fallback) {
                    let raw = unsafe { instance_field(roots.get(w, root), cls, i) };
                    self.active.leave(w, roots);
                    roots.truncate(w, root);
                    return self.visit(
                        w,
                        roots,
                        Task {
                            val: raw,
                            opts,
                            skip_hook: false,
                        },
                    );
                }
                let kind = instance_members(w, roots, root, cls, opts)?;
                self.sink.begin_object();
                self.push_frame(root, opts, kind);
            }
            ObjectLayout::Bytes => {
                return Err(SerializeErr::new(
                    "uint8array",
                    "uint8array requires explicit encoding (use to_base64() or to_hex())",
                ));
            }
            ObjectLayout::Closure
            | ObjectLayout::BoundMethod
            | ObjectLayout::RawFunction
            | ObjectLayout::RealizedFunction
            | ObjectLayout::HostClosure => {
                return Err(SerializeErr::new(
                    "function",
                    "cannot serialize function to JSON",
                ));
            }
            ObjectLayout::Future => {
                return Err(SerializeErr::new(
                    "future",
                    "cannot serialize `future` to JSON",
                ));
            }
            other => {
                return Err(SerializeErr::new(
                    "unserializable",
                    format!("cannot serialize value with layout {other:?} to JSON"),
                ));
            }
        }
        Ok(None)
    }

    /// Roots the container `val`, or reports that the walk is inside it already.
    fn enter(
        &mut self,
        w: &mut OSWorker,
        roots: &impl Roots,
        val: Value,
        what: &str,
    ) -> Result<usize, SerializeErr> {
        let root = roots.push(w, val);
        if self.active.enter(w, roots, root) {
            Ok(root)
        } else {
            Err(SerializeErr::new(
                "cycle",
                format!("cyclic {what} in JSON serialization"),
            ))
        }
    }

    fn push_frame(&mut self, root: usize, opts: JsonWriteOpts, kind: FrameKind) {
        self.frames.push(Frame {
            root,
            next: 0,
            opts,
            kind,
        });
    }

    /// Adds the path (`.field`, `[0]`, `["key"]`) of the child being visited.
    fn at_path(&self, w: &OSWorker, roots: &impl Roots, mut err: SerializeErr) -> SerializeErr {
        let mut path = String::new();
        for frame in &self.frames {
            let i = frame.next - 1;
            let key = match &frame.kind {
                FrameKind::Array | FrameKind::Tuple => {
                    let _ = write!(path, "[{i}]");
                    continue;
                }
                FrameKind::StringMap { first, .. } => {
                    let key = roots.get(w, first + 2 * i);
                    let key = unwrap_cells(key).unwrap_or(key);
                    // SAFETY: a live rooted value.
                    unsafe { read_str(key) }.unwrap_or_default()
                }
                FrameKind::Members(members) if members[i].from_map => &members[i].key,
                FrameKind::Members(members) => {
                    let _ = write!(path, ".{}", members[i].key);
                    continue;
                }
                FrameKind::Fields { .. } => {
                    // SAFETY: the frame's root is a live instance.
                    let cls =
                        unsafe { instance_class_ref(roots.get(w, frame.root)).unwrap_unchecked() };
                    let key = field_json_key(&cls.fields()[i], frame.opts.aliased);
                    let _ = write!(path, ".{key}");
                    continue;
                }
            };
            path.push('[');
            write_escaped_str(&mut path, key);
            path.push(']');
        }
        err.path = path;
        err
    }
}

/// A lower bound for the JSON text of `val`, found by looking at every object
/// once however often it is written. Every part is counted with a comma after
/// it, and a container without the comma its last part does not have. The part a custom hook writes is not
/// counted, nor is a `@baml.json.Flatten` or `Fallback` class.
fn least_text(w: &mut OSWorker, val: Value, hooks: HookLookup, opts: JsonWriteOpts) -> usize {
    let roots = WorkerRoots::new(w);
    let epoch = w.heap().gc_epoch();
    // By address, so good until a collection. An object still being measured
    // counts as nothing: a cycle is the walk's to report.
    let mut sizes: HashMap<usize, usize> = HashMap::new();
    // `(root, size so far)` of the containers being measured. The roots above
    // the last one are its children still to come.
    let mut open: Vec<(usize, usize)> = Vec::new();
    let mut done = 0;
    roots.push(w, val);
    while roots.len(w) > 0 && w.heap().gc_epoch() == epoch {
        let top = roots.len(w) - 1;
        let val = roots.get(w, top);
        if let Some(&(root, size)) = open.last()
            && root == top
        {
            sizes.insert(value_as_raw_ptr(val) as usize, size);
            open.pop();
            done = size;
        } else {
            let val = unwrap_cells(val).unwrap_or(val);
            // SAFETY (whole block): `val` is live, and each arm reads it as the
            // object its layout names.
            let layout = unsafe { value_layout(val) };
            done = match layout {
                Some(
                    ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice,
                ) => unsafe { read_str(val) }.unwrap_or_default().len() + 3,
                Some(
                    ObjectLayout::Array
                    | ObjectLayout::Tuple
                    | ObjectLayout::Map
                    | ObjectLayout::Instance,
                ) => {
                    let addr = value_as_raw_ptr(val) as usize;
                    if let Some(&size) = sizes.get(&addr) {
                        size
                    } else {
                        sizes.insert(addr, 0);
                        roots.truncate(w, top);
                        roots.push(w, val);
                        let leaves = unsafe { push_children(w, &roots, top, hooks, opts) };
                        open.push((top, 2 + 2 * leaves));
                        continue;
                    }
                }
                _ => 2,
            };
        }
        roots.truncate(w, top);
        if let Some((_, size)) = open.last_mut() {
            *size = size.saturating_add(done);
        }
    }
    let finished = roots.len(w) == 0;
    roots.truncate(w, 0);
    if finished { done.saturating_sub(1) } else { 0 }
}

/// Roots what [`least_text`] counts of the container at `root`. Returns how
/// many list items it left out because they are no objects.
///
/// # Safety
/// The root must be a live `Array`, `Tuple`, `Map` or `Instance`.
unsafe fn push_children(
    w: &mut OSWorker,
    roots: &WorkerRoots,
    root: usize,
    hooks: HookLookup,
    opts: JsonWriteOpts,
) -> usize {
    let mut leaves = 0;
    let val = roots.get(w, root);
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::Map) => {
            roots.push_map_entries(w, root);
        }
        Some(ObjectLayout::Instance) => {
            let cls = unsafe { instance_class_ref(val).unwrap_unchecked() };
            let fields = cls.fields();
            if hooks.has_hook(w, cls, val, HookKind::ToJson)
                || cls.kind().contains(ClassKind::RUST)
                || fields
                    .iter()
                    .any(|f| f.attrs.json_flatten || f.attrs.json_fallback)
            {
                return 0;
            }
            for (i, field) in fields.iter().enumerate() {
                let child = unsafe { instance_field(val, cls, i) };
                if !(child.is_null() || (opts.aliased && field.attrs.skip)) {
                    roots.push(w, child);
                }
            }
        }
        layout => {
            let element = if layout == Some(ObjectLayout::Array) {
                array_element
            } else {
                tuple_element
            };
            let mut i = 0;
            while let Some(child) = unsafe { element(roots.get(w, root), i) } {
                if child.is_object() {
                    roots.push(w, child);
                } else {
                    leaves += 1;
                }
                i += 1;
            }
        }
    }
    leaves
}

/// Roots the field values of the instance at `root` and works out its members,
/// honoring `@sap.Skip`, `@baml.json.OmitNulls` and the `@baml.json.Flatten`
/// map, whose entries are written in place unless a declared field that is
/// written has the same key. Two declared fields that are written must not have
/// the same key.
fn instance_members(
    w: &mut OSWorker,
    roots: &impl Roots,
    root: usize,
    cls: Ref<'_, ClassObject>,
    opts: JsonWriteOpts,
) -> Result<FrameKind, SerializeErr> {
    let fields = cls.fields();
    let first = root + 1;
    for i in 0..fields.len() {
        // SAFETY: the root is a live instance of `cls`.
        let val = unsafe { instance_field(roots.get(w, root), cls, i) };
        roots.push(w, unwrap_cells(val).unwrap_or(val));
    }
    // Declared names are unique, so only a renamed field can share a key.
    let shares_key = |(i, field): (usize, &bex2_heap_types::ClassField)| {
        let key = field_json_key(field, opts.aliased);
        key != &*field.name
            && fields
                .iter()
                .enumerate()
                .any(|(j, other)| i != j && field_json_key(other, opts.aliased) == key)
    };
    if !fields.iter().any(|f| f.attrs.json_flatten) && !fields.iter().enumerate().any(shares_key) {
        return Ok(FrameKind::Fields { first });
    }

    let mut members: Vec<Member> = Vec::with_capacity(fields.len());
    // `(position in members, field index)` of each flattened map.
    let mut flattened = Vec::new();
    for (i, field) in fields.iter().enumerate() {
        if opts.aliased && field.attrs.skip {
            continue;
        }
        if field.attrs.json_flatten {
            flattened.push((members.len(), i));
            continue;
        }
        if (opts.omit_nulls || field.attrs.json_omit_null) && roots.get(w, first + i).is_null() {
            continue;
        }
        let key = field_json_key(field, opts.aliased);
        if members.iter().any(|m| m.key == key) {
            return Err(SerializeErr::new(
                "map_key",
                format!(
                    "duplicate JSON object key `{key}` in class `{}`",
                    &**cls.name()
                ),
            ));
        }
        members.push(Member {
            key: key.to_owned(),
            value: first + i,
            from_map: false,
        });
    }
    let mut spliced = Vec::with_capacity(flattened.len());
    for (at, i) in flattened {
        // SAFETY: a live rooted value.
        if unsafe { value_layout(roots.get(w, first + i)) } == Some(ObjectLayout::Map) {
            let entries = roots.push_map_entries(w, first + i);
            let mut extra = map_members(w, roots, entries, opts.aliased)?;
            extra.retain(|e| !members.iter().any(|m| m.key == e.key));
            spliced.push((at, extra));
        }
    }
    for (at, extra) in spliced.into_iter().rev() {
        members.splice(at..at, extra);
    }
    Ok(FrameKind::Members(members))
}

/// Writes `val` as JSON text without running hooks: a value that has one stops
/// the walk with [`Encoded::Hook`].
pub(crate) fn encode_text(
    w: &mut OSWorker,
    val: Value,
    hooks: HookLookup,
) -> Result<Option<String>, SerializeErr> {
    let roots = WorkerRoots::new(w);
    let mut encoder = Encoder::new(JsonText::new(String::new()), hooks);
    let res = encoder.start(w, &roots, val, JsonWriteOpts::default(), false);
    roots.truncate(w, 0);
    Ok(match res? {
        Encoded::Done => Some(encoder.sink.out),
        Encoded::Hook(_) => None,
    })
}

/// Serializes a BAML [`Value`] into compact JSON text; fails on a custom
/// `ToJson` hook.
///
/// # Safety
/// `val` must be a live value.
pub unsafe fn stringify_json_value(
    w: &mut OSWorker,
    val: Value,
    _ty: *const TypeObject,
) -> Result<String, String> {
    match encode_text(w, val, HookLookup::all()) {
        Ok(Some(text)) => Ok(text),
        Ok(None) => Err("custom ToJson hook requires resumable dispatch".to_owned()),
        Err(e) if e.path.is_empty() => Err(e.message),
        Err(e) => Err(format!("{}: {}", e.path, e.message)),
    }
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::*;

    fn float(f: f64) -> String {
        let mut out = String::new();
        write_float(f, |s| out.push_str(s));
        out
    }

    /// A fixed xorshift sequence, so that a failure repeats.
    fn random_bits() -> impl Iterator<Item = u64> {
        std::iter::successors(Some(0x9e37_79b9_7f4a_7c15_u64), |&x| {
            let x = x ^ (x << 13);
            let x = x ^ (x >> 7);
            Some(x ^ (x << 17))
        })
    }

    #[test]
    fn floats_are_written_as_serde_json_writes_them() {
        for (f, text) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (0.1, "0.1"),
            (-1234.5, "-1234.5"),
            (0.00001, "0.00001"),
            (1e-6, "1e-6"),
            (1e15, "1000000000000000.0"),
            (1e16, "1e+16"),
            (1e300, "1e+300"),
            (1.5e-7, "1.5e-7"),
            (9_007_199_254_740_992.0, "9007199254740992.0"),
        ] {
            assert_eq!(float(f), text);
        }
        let edges = [
            f64::MAX,
            f64::MIN_POSITIVE,
            f64::EPSILON,
            f64::from_bits(1),
            0.3,
        ]
        .into_iter()
        .chain((-20..20).map(|e| 10f64.powi(e)))
        .chain((-20..20).map(|e| 1.234_567_890_123_456_7 * 10f64.powi(e)));
        let random = random_bits().take(200_000).map(f64::from_bits);
        #[allow(clippy::cast_precision_loss)]
        let decimal = random_bits()
            .take(50_000)
            .map(|b| (b >> 40) as f64 / 1000.0);
        // Where two shortest decimals can be equally close.
        #[allow(clippy::cast_precision_loss)]
        let ties = random_bits()
            .take(50_000)
            .map(|b| (b >> 11) as f64 / 8.0 * f64::from(1 << (b % 24)));
        let powers = (0..2047).map(|e| f64::from_bits(e << 52));
        let floats = edges.chain(random).chain(decimal).chain(ties).chain(powers);
        for f in floats {
            if let Some(expected) = serde_json::Number::from_f64(f) {
                assert_eq!(float(f), expected.to_string(), "bits {:#x}", f.to_bits());
            }
        }
    }

    #[test]
    fn decimals_match_num_bigint() {
        let mut bits = random_bits();
        for len in 1..40usize {
            for pattern in 0..4 {
                let mut limbs: Vec<u64> = bits.by_ref().take(len).collect();
                match pattern {
                    0 => limbs[len - 1] = 0,
                    1 => limbs[len - 1] = u64::MAX,
                    2 => limbs = [vec![0; len - 1], vec![1 << 63]].concat(),
                    _ => {}
                }
                let bytes: Vec<u8> = limbs.iter().flat_map(|l| l.to_le_bytes()).collect();
                let mut text = String::new();
                write_twos_comp_decimal(&limbs, &mut text);
                assert_eq!(text, BigInt::from_signed_bytes_le(&bytes).to_string());
            }
        }
        let mut zero = String::new();
        write_twos_comp_decimal(&[0], &mut zero);
        write_twos_comp_decimal(&[], &mut zero);
        assert_eq!(zero, "00");
    }

    #[test]
    fn ints_and_strings_are_written_as_serde_json_writes_them() {
        for i in [0, 7, -7, 10, 1_234_567_890, i64::MAX, i64::MIN] {
            let mut out = String::new();
            write_int(i, |s| out.push_str(s));
            assert_eq!(out, i.to_string());
        }
        let every_char: String = (0..0x300).filter_map(char::from_u32).collect();
        for s in ["", "plain", "\"\\/", "é\u{1f600}\n\t", &every_char] {
            let mut out = String::new();
            write_escaped_str(&mut out, s);
            assert_eq!(out, serde_json::to_string(s).unwrap());
        }
    }
}
