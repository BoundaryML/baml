//! Lean zero-dependency JSON parser/formatter and direct host-boundary value
//! codec for [`crate::embed`].
//!
//! Keeps wasm32 binaries free of `serde_json`, `BTreeMap`, `baml_type::normalize`,
//! `baml_type::family`, `resumable::Driver`, `reflect`, and `num_bigint` when a
//! program does not use custom `FromJson`/`ToJson`/`ToString` hooks. Programs
//! that do define custom hooks register the full resumable codec automatically
//! via [`crate::embed::install_full_codec`].

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::too_many_lines
)]

use std::{fmt::Write as _, ptr::NonNull};

use baml_type::{Literal, RealizedFunctionParamTy, RealizedTy, TyTemplate};
use bex2_abi::{
    OSWorker, TAG_OBJ_TYPE, array_storage_data_ptr, bigint_limbs_ptr, enum_variant_to_value,
    instance_slots_ptr, tuple_data_ptr, value_as_raw_ptr, value_layout,
};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BytesObject, CellObject, ClassField, ClassObject, EnumObject,
    EnumVariantObject, InstanceObject, Object, ObjectLayout, ThinPtr, TupleObject, TypeAliasObject,
    TypeHead, TypeObject, Value,
};

use crate::ops::{
    HookKind, array_push, format_float, instance_class_ref, lookup_class_hook, map_set_lean_host,
    read_str, sentinel_type_ptr_for_realized, snapshot_array_len_and_storage,
    snapshot_map_entries_rooted, unwrap_cells,
};

const MAX_DEPTH: usize = 128;

// ============================================================================
// Zero-dependency RFC 8259 JSON parser & writer (`mini_json`)
// ============================================================================

/// Lightweight JSON tree with insertion-ordered objects (`Vec` instead of
/// `BTreeMap`, zero `serde_json` dependency).
#[derive(Clone, Debug, PartialEq)]
pub enum JsonVal {
    Null,
    Bool(bool),
    Int(i64),
    /// Out-of-`i64`-range integer kept as exact decimal text (no `num_bigint`).
    BigInt(String),
    Float(f64),
    String(String),
    Array(Vec<JsonVal>),
    Object(Vec<(String, JsonVal)>),
}

impl JsonVal {
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Int(i) if *i >= 0 => Some(*i as u64),
            Self::BigInt(s) => s.parse::<u64>().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(i) => Some(*i as f64),
            Self::BigInt(s) => s.parse::<f64>().ok().filter(|f| f.is_finite()),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonVal]> {
        match self {
            Self::Array(items) => Some(items.as_slice()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, JsonVal)]> {
        match self {
            Self::Object(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    /// Converts into `serde_json::Value`. Only called by the optional full
    /// resumable codec (dead-stripped by `wasm-ld --gc-sections` when unused).
    pub(crate) fn to_serde_value(&self) -> serde_json::Value {
        match self {
            Self::Null => serde_json::Value::Null,
            Self::Bool(b) => serde_json::Value::Bool(*b),
            Self::Int(i) => serde_json::Value::Number((*i).into()),
            Self::BigInt(s) => serde_json::from_str::<serde_json::Value>(s)
                .unwrap_or_else(|_| serde_json::Value::String(s.clone())),
            Self::Float(f) => serde_json::Number::from_f64(*f)
                .map_or(serde_json::Value::Null, serde_json::Value::Number),
            Self::String(s) => serde_json::Value::String(s.clone()),
            Self::Array(items) => {
                serde_json::Value::Array(items.iter().map(Self::to_serde_value).collect())
            }
            Self::Object(entries) => {
                let mut map = serde_json::Map::with_capacity(entries.len());
                for (k, v) in entries {
                    map.insert(k.clone(), v.to_serde_value());
                }
                serde_json::Value::Object(map)
            }
        }
    }
}

/// Parses a UTF-8 JSON document into a [`JsonVal`].
pub fn parse_json(input: &str) -> Result<JsonVal, String> {
    let mut p = Parser {
        bytes: input.as_bytes(),
        pos: 0,
    };
    let val = p.parse_value(0)?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(format!("trailing characters at byte {}", p.pos));
    }
    Ok(val)
}

/// Parses a JSON byte slice into a [`JsonVal`].
pub fn parse_json_bytes(input: &[u8]) -> Result<JsonVal, String> {
    let text = std::str::from_utf8(input).map_err(|e| format!("invalid UTF-8: {e}"))?;
    parse_json(text)
}

/// Appends a JSON-escaped string (including surrounding quotes) to `out`.
pub fn write_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\r' | b'\n')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonVal, String> {
        if depth > MAX_DEPTH {
            return Err("JSON nesting depth limit exceeded".into());
        }
        self.skip_ws();
        let Some(b) = self.peek() else {
            return Err("unexpected end of JSON input".into());
        };
        match b {
            b'n' => self.expect_lit(b"null").map(|()| JsonVal::Null),
            b't' => self.expect_lit(b"true").map(|()| JsonVal::Bool(true)),
            b'f' => self.expect_lit(b"false").map(|()| JsonVal::Bool(false)),
            b'"' => self.parse_string().map(JsonVal::String),
            b'[' => self.parse_array(depth + 1),
            b'{' => self.parse_object(depth + 1),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!(
                "unexpected byte `{}` at offset {}",
                b as char, self.pos
            )),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid JSON literal at offset {}", self.pos))
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // opening `"`
        let mut out = String::new();
        let mut chunk_start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                out.push_str(
                    std::str::from_utf8(&self.bytes[chunk_start..self.pos])
                        .map_err(|_| "invalid UTF-8 in JSON string")?,
                );
                self.pos += 1;
                return Ok(out);
            }
            if b < 0x20 {
                return Err(format!(
                    "unescaped control character at offset {}",
                    self.pos
                ));
            }
            if b == b'\\' {
                out.push_str(
                    std::str::from_utf8(&self.bytes[chunk_start..self.pos])
                        .map_err(|_| "invalid UTF-8 in JSON string")?,
                );
                self.pos += 1;
                let Some(&esc) = self.bytes.get(self.pos) else {
                    return Err("EOF while parsing JSON string escape".into());
                };
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("unpaired high surrogate in JSON string".into());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate in JSON string".into());
                            }
                            let cp = 0x10000
                                + ((u32::from(code) - 0xD800) << 10)
                                + (u32::from(low) - 0xDC00);
                            let ch = char::from_u32(cp)
                                .ok_or_else(|| "invalid Unicode scalar".to_string())?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err("unpaired low surrogate in JSON string".into());
                        } else {
                            let ch = char::from_u32(u32::from(code))
                                .ok_or_else(|| "invalid Unicode scalar".to_string())?;
                            out.push(ch);
                        }
                    }
                    _ => return Err(format!("invalid escape `\\{}`", esc as char)),
                }
                chunk_start = self.pos;
            } else {
                self.pos += 1;
            }
        }
        Err("EOF while parsing JSON string".into())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let Some(slice) = self.bytes.get(self.pos..self.pos + 4) else {
            return Err("EOF while parsing \\uXXXX escape".into());
        };
        let mut val = 0u16;
        for &b in slice {
            let d = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a' + 10),
                b'A'..=b'F' => u16::from(b - b'A' + 10),
                _ => return Err("invalid hex digit in \\uXXXX escape".into()),
            };
            val = (val << 4) | d;
        }
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid JSON number at offset {start}")),
        }
        let mut is_float = false;
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("missing fractional digits at offset {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(format!("missing exponent digits at offset {}", self.pos));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in number")?;
        if !is_float {
            if let Ok(i) = raw.parse::<i64>() {
                return Ok(JsonVal::Int(i));
            }
            return Ok(JsonVal::BigInt(raw.to_owned()));
        }
        let f = raw
            .parse::<f64>()
            .map_err(|e| format!("invalid float `{raw}`: {e}"))?;
        if !f.is_finite() {
            return Err(format!("JSON number `{raw}` overflows float"));
        }
        Ok(JsonVal::Float(f))
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonVal, String> {
        self.pos += 1; // `[`
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(items));
                }
                _ => return Err(format!("expected `,` or `]` at offset {}", self.pos)),
            }
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonVal, String> {
        self.pos += 1; // `{`
        let mut entries = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected string key at offset {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected `:` at offset {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(entries));
                }
                _ => return Err(format!("expected `,` or `}}` at offset {}", self.pos)),
            }
        }
    }
}

// ============================================================================
// Pure-Rust two's-complement BigInt decimal conversion (zero `num_bigint`)
// ============================================================================

/// Parses an ASCII base-10 integer string into canonical little-endian two's-
/// complement `u64` limbs suitable for `OSWorker::alloc_bigint_val`.
pub(crate) fn decimal_to_twos_comp_limbs(raw: &str) -> Result<Vec<u64>, String> {
    let (neg, digits) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw.strip_prefix('+').unwrap_or(raw)),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("invalid bigint literal `{raw}`"));
    }
    let mut mag: Vec<u64> = Vec::new();
    for b in digits.bytes() {
        let mut carry = u128::from(b - b'0');
        for limb in &mut mag {
            let v = u128::from(*limb) * 10 + carry;
            *limb = v as u64;
            carry = v >> 64;
        }
        if carry != 0 {
            mag.push(carry as u64);
        }
    }
    if mag.is_empty() {
        return Ok(vec![0]);
    }
    if !neg {
        if (*mag.last().unwrap() & (1u64 << 63)) != 0 {
            mag.push(0);
        }
        return Ok(mag);
    }
    // Two's complement negate: invert bits and add 1.
    let mut carry = 1u128;
    for limb in &mut mag {
        let v = u128::from(!*limb) + carry;
        *limb = v as u64;
        carry = v >> 64;
    }
    if (*mag.last().unwrap() & (1u64 << 63)) == 0 {
        mag.push(u64::MAX);
    }
    // Trim redundant sign-extension limbs.
    while mag.len() > 1 {
        let last = *mag.last().unwrap();
        let prev = mag[mag.len() - 2];
        if last == u64::MAX && (prev & (1u64 << 63)) != 0 {
            mag.pop();
        } else {
            break;
        }
    }
    Ok(mag)
}

/// Formats canonical little-endian two's-complement `u64` limbs as base-10 text.
pub(crate) fn write_twos_comp_decimal(limbs: &[u64], out: &mut String) {
    const BASE: u128 = 1_000_000_000;
    if limbs.is_empty() || (limbs.len() == 1 && limbs[0] == 0) {
        out.push('0');
        return;
    }
    let neg = (*limbs.last().unwrap() & (1u64 << 63)) != 0;
    let mut mag: Vec<u64> = if neg {
        let mut v = Vec::with_capacity(limbs.len());
        let mut carry = 1u128;
        for &l in limbs {
            let s = u128::from(!l) + carry;
            v.push(s as u64);
            carry = s >> 64;
        }
        if carry != 0 {
            v.push(carry as u64);
        }
        v
    } else {
        limbs.to_vec()
    };
    while mag.last() == Some(&0) {
        mag.pop();
    }
    if mag.is_empty() {
        out.push('0');
        return;
    }
    let mut chunks = Vec::new();
    while !mag.is_empty() {
        let mut rem = 0u128;
        for limb in mag.iter_mut().rev() {
            let cur = (rem << 64) | u128::from(*limb);
            *limb = (cur / BASE) as u64;
            rem = cur % BASE;
        }
        chunks.push(rem as u32);
        while mag.last() == Some(&0) {
            mag.pop();
        }
    }
    if neg {
        out.push('-');
    }
    let Some((&first, rest)) = chunks.split_last() else {
        out.push('0');
        return;
    };
    let _ = write!(out, "{first}");
    for &c in rest.iter().rev() {
        let _ = write!(out, "{c:09}");
    }
}

// ============================================================================
// Lean direct host-boundary decoder (`JsonVal` + `RealizedTy` -> `Value`)
// ============================================================================

/// Lightweight `TyTemplate` -> `RealizedTy` substitution without pulling
/// `RuntimeTypeContext` or `baml_type::normalize`.
fn subst_template(
    tt: &TyTemplate<TypeHead>,
    type_args: &[RealizedTy<TypeHead>],
) -> RealizedTy<TypeHead> {
    match tt {
        TyTemplate::Null => RealizedTy::Null,
        TyTemplate::Bool => RealizedTy::Bool,
        TyTemplate::Int => RealizedTy::Int,
        TyTemplate::Float => RealizedTy::Float,
        TyTemplate::String => RealizedTy::String,
        TyTemplate::Uint8Array => RealizedTy::Uint8Array,
        TyTemplate::Bigint => RealizedTy::Bigint,
        TyTemplate::Resource => RealizedTy::Resource,
        TyTemplate::PromptAst => RealizedTy::PromptAst,
        TyTemplate::Unknown | TyTemplate::AssociatedTypeProjection { .. } => RealizedTy::Unknown,
        TyTemplate::Never => RealizedTy::Never,
        TyTemplate::Type => RealizedTy::Type,
        TyTemplate::TypeArgRef(idx) => type_args
            .get(*idx as usize)
            .cloned()
            .unwrap_or(RealizedTy::Unknown),
        TyTemplate::Literal(lit, fresh) => RealizedTy::Literal(lit.clone(), *fresh),
        TyTemplate::Enum(h) => RealizedTy::Enum(*h),
        TyTemplate::EnumVariant(h, v) => RealizedTy::EnumVariant(*h, v.clone()),
        TyTemplate::TypeAlias(h) => RealizedTy::TypeAlias(*h),
        TyTemplate::List(inner) => RealizedTy::List(Box::new(subst_template(inner, type_args))),
        TyTemplate::Map { key, value } => RealizedTy::Map {
            key: Box::new(subst_template(key, type_args)),
            value: Box::new(subst_template(value, type_args)),
        },
        TyTemplate::Tuple(elems) => {
            RealizedTy::Tuple(elems.iter().map(|e| subst_template(e, type_args)).collect())
        }
        TyTemplate::Union(members) => RealizedTy::Union(
            members
                .iter()
                .map(|m| subst_template(m, type_args))
                .collect(),
        ),
        TyTemplate::Class(h, args) => RealizedTy::Class(
            *h,
            args.iter().map(|a| subst_template(a, type_args)).collect(),
        ),
        TyTemplate::Interface(h, args, assoc) => RealizedTy::Interface(
            *h,
            args.iter().map(|a| subst_template(a, type_args)).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.clone(), subst_template(t, type_args)))
                .collect(),
        ),
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => RealizedTy::Function {
            params: params
                .iter()
                .map(|p| RealizedFunctionParamTy {
                    name: p.name.clone(),
                    ty: subst_template(&p.ty, type_args),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(subst_template(ret, type_args)),
            throws: Box::new(subst_template(throws, type_args)),
        },
        TyTemplate::Future(ok, err) => RealizedTy::Future(
            Box::new(subst_template(ok, type_args)),
            Box::new(subst_template(err, type_args)),
        ),
    }
}

fn realized_ty_ptr(w: &mut OSWorker, ty: &RealizedTy<TypeHead>) -> ThinPtr<TypeObject> {
    if let Some(sp) = sentinel_type_ptr_for_realized(w.sentinels(), ty) {
        return sp;
    }
    w.alloc_type(None, ty.clone())
}

fn is_nullable(ty: &RealizedTy<TypeHead>) -> bool {
    match ty {
        RealizedTy::Null | RealizedTy::Unknown => true,
        RealizedTy::Union(ms) => ms.iter().any(is_nullable),
        _ => false,
    }
}

fn decode_map_key(
    w: &mut OSWorker,
    raw: &str,
    key_ty: &RealizedTy<TypeHead>,
) -> Result<Value, String> {
    match key_ty {
        RealizedTy::String | RealizedTy::Unknown => Ok(w.alloc_string_val(raw)),
        RealizedTy::Literal(Literal::String(s), _) if s == raw => Ok(w.alloc_string_val(raw)),
        RealizedTy::Int => raw
            .parse::<i64>()
            .map(Value::int)
            .map_err(|_| format!("invalid int map key `{raw}`")),
        RealizedTy::Bool => match raw {
            "true" => Ok(Value::boolean(true)),
            "false" => Ok(Value::boolean(false)),
            _ => Err(format!("invalid bool map key `{raw}`")),
        },
        RealizedTy::Enum(head) => decode_enum_str(*head, raw),
        RealizedTy::EnumVariant(head, expected) => {
            if raw == expected.as_str() {
                decode_enum_str(*head, raw)
            } else {
                Err(format!("expected enum variant `{expected}`, got `{raw}`"))
            }
        }
        RealizedTy::Bigint => {
            let limbs = decimal_to_twos_comp_limbs(raw)?;
            Ok(w.alloc_bigint_val(&limbs))
        }
        RealizedTy::Union(members) => {
            for m in members {
                if let Ok(v) = decode_map_key(w, raw, m) {
                    return Ok(v);
                }
            }
            Err(format!("map key `{raw}` did not match union key type"))
        }
        RealizedTy::TypeAlias(head) => {
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            decode_map_key(w, raw, &alias.definition)
        }
        _ => Err(format!("unsupported map key `{raw}`")),
    }
}

fn decode_enum_str(head: TypeHead, raw: &str) -> Result<Value, String> {
    let enum_ptr = unsafe { head.declaration().cast::<EnumObject>() };
    let enum_ref = unsafe { enum_ptr.as_ref() };
    for &vp in enum_ref.variants() {
        let vref = unsafe { vp.as_ref() };
        if &*vref.name == raw || vref.attrs.alias.as_deref() == Some(raw) {
            return Ok(unsafe { enum_variant_to_value(vp) });
        }
    }
    Err(format!(
        "unknown variant `{raw}` for enum `{}`",
        &**enum_ref.name()
    ))
}

/// Decodes a [`JsonVal`] into a BAML heap [`Value`] according to `ty`.
pub(crate) fn decode_value_lean(
    w: &mut OSWorker,
    node: &JsonVal,
    ty: &RealizedTy<TypeHead>,
    depth: usize,
) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err("maximum decoding depth exceeded".into());
    }
    match ty {
        RealizedTy::Null => match node {
            JsonVal::Null => Ok(Value::NULL),
            _ => Err("expected `null`".into()),
        },
        RealizedTy::Bool => match node {
            JsonVal::Bool(b) => Ok(Value::boolean(*b)),
            _ => Err("expected `bool`".into()),
        },
        RealizedTy::Int => match node {
            JsonVal::Int(i) => Ok(Value::int(*i)),
            _ => Err("expected `int`".into()),
        },
        RealizedTy::Float => match node {
            JsonVal::Float(f) => Ok(Value::float(*f)),
            JsonVal::Int(i) => Ok(Value::float(*i as f64)),
            JsonVal::BigInt(s) => s
                .parse::<f64>()
                .ok()
                .filter(|f| f.is_finite())
                .map(Value::float)
                .ok_or_else(|| format!("number `{s}` overflows float")),
            _ => Err("expected `float`".into()),
        },
        RealizedTy::String => match node {
            JsonVal::String(s) => Ok(w.alloc_string_val(s)),
            _ => Err("expected `string`".into()),
        },
        RealizedTy::Bigint => match node {
            JsonVal::Int(i) => Ok(w.alloc_bigint_i128_val(i128::from(*i))),
            JsonVal::BigInt(s) | JsonVal::String(s) => {
                let limbs = decimal_to_twos_comp_limbs(s)?;
                Ok(w.alloc_bigint_val(&limbs))
            }
            _ => Err("expected `bigint`".into()),
        },
        RealizedTy::Literal(lit, _) => match (lit, node) {
            (Literal::Int(expected), JsonVal::Int(got)) if expected == got => Ok(Value::int(*got)),
            (Literal::Bool(expected), JsonVal::Bool(got)) if expected == got => {
                Ok(Value::boolean(*got))
            }
            (Literal::String(expected), JsonVal::String(got)) if expected == got => {
                Ok(w.alloc_string_val(got))
            }
            (Literal::Float(expected), _) => {
                let exp = expected.parse::<f64>().unwrap_or(f64::NAN);
                match node.as_f64() {
                    Some(got) if got == exp => Ok(Value::float(got)),
                    _ => Err(format!("expected float literal `{expected}`")),
                }
            }
            _ => Err("value does not match literal type".into()),
        },
        RealizedTy::Enum(head) => match node {
            JsonVal::String(s) => decode_enum_str(*head, s),
            _ => Err("expected string for enum".into()),
        },
        RealizedTy::EnumVariant(head, expected) => match node {
            JsonVal::String(s) if s == expected.as_str() => decode_enum_str(*head, s),
            _ => Err(format!("expected enum variant `{expected}`")),
        },
        RealizedTy::TypeAlias(head) => {
            let alias = unsafe { head.declaration().cast::<TypeAliasObject>().as_ref() };
            decode_value_lean(w, node, &alias.definition, depth + 1)
        }
        RealizedTy::Union(members) => {
            if matches!(node, JsonVal::Null) && members.iter().any(is_nullable) {
                return Ok(Value::NULL);
            }
            for m in members {
                if let Ok(v) = decode_value_lean(w, node, m, depth + 1) {
                    return Ok(v);
                }
            }
            Err("value did not match any member of union".into())
        }
        RealizedTy::List(elem_ty) => {
            let JsonVal::Array(items) = node else {
                return Err("expected JSON array".into());
            };
            let mark = w.root_mark();
            let elem_ptr = realized_ty_ptr(w, elem_ty);
            let arr = w.alloc_array_val(items.len(), elem_ptr);
            let r_arr = w.push_root(arr);
            for item in items {
                let v = match decode_value_lean(w, item, elem_ty, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                unsafe { array_push(w, w.get_root(r_arr), v) };
            }
            let out = w.get_root(r_arr);
            w.pop_roots_to(mark);
            Ok(out)
        }
        RealizedTy::Tuple(elem_tys) => {
            let JsonVal::Array(items) = node else {
                return Err("expected JSON array for tuple".into());
            };
            if items.len() != elem_tys.len() {
                return Err(format!(
                    "expected tuple of length {}, got {}",
                    elem_tys.len(),
                    items.len()
                ));
            }
            let mark = w.root_mark();
            let mut pairs = Vec::with_capacity(items.len());
            for (item, ety) in items.iter().zip(elem_tys.iter()) {
                let v = match decode_value_lean(w, item, ety, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                let rv = w.push_root(v);
                let tp = realized_ty_ptr(w, ety);
                let rt = w.push_root(unsafe { Value::object(TAG_OBJ_TYPE, tp.cast::<Object>()) });
                pairs.push((rt, rv));
            }
            let realized_pairs: Vec<(ThinPtr<TypeObject>, Value)> = pairs
                .into_iter()
                .map(|(rt, rv)| {
                    let tp = unsafe {
                        ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(
                            value_as_raw_ptr(w.get_root(rt)).cast(),
                        ))
                    };
                    (tp, w.get_root(rv))
                })
                .collect();
            let out = w.alloc_tuple_val(&realized_pairs);
            w.pop_roots_to(mark);
            Ok(out)
        }
        RealizedTy::Map { key, value } => {
            let JsonVal::Object(entries) = node else {
                return Err("expected JSON object for map".into());
            };
            let mark = w.root_mark();
            let k_ptr = realized_ty_ptr(w, key);
            let r_kt = w.push_root(unsafe { Value::object(TAG_OBJ_TYPE, k_ptr.cast::<Object>()) });
            let v_ptr = realized_ty_ptr(w, value);
            let k_ptr_live = unsafe {
                ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(w.get_root(r_kt)).cast(),
                ))
            };
            let map = w.alloc_map_val(entries.len(), k_ptr_live, v_ptr);
            let r_map = w.push_root(map);
            for (k_raw, v_node) in entries {
                let k_val = match decode_map_key(w, k_raw, key) {
                    Ok(k) => k,
                    Err(e) => {
                        w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                let r_k = w.push_root(k_val);
                let v_val = match decode_value_lean(w, v_node, value, depth + 1) {
                    Ok(v) => v,
                    Err(e) => {
                        w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                unsafe { map_set_lean_host(w, r_map, w.get_root(r_k), v_val) };
            }
            let out = w.get_root(r_map);
            w.pop_roots_to(mark);
            Ok(out)
        }
        RealizedTy::Class(head, type_args) => {
            let JsonVal::Object(entries) = node else {
                return Err("expected JSON object for class".into());
            };
            let cls_ptr = unsafe { head.declaration().cast::<ClassObject>() };
            let cls_ref = unsafe { cls_ptr.as_ref() };
            let fields = cls_ref.fields();
            let n_targs = usize::from(*cls_ref.type_args());
            let mark = w.root_mark();
            let mut targ_roots = Vec::with_capacity(n_targs);
            for i in 0..n_targs {
                let ta = type_args.get(i).unwrap_or(&RealizedTy::Unknown);
                let tp = realized_ty_ptr(w, ta);
                targ_roots
                    .push(w.push_root(unsafe { Value::object(TAG_OBJ_TYPE, tp.cast::<Object>()) }));
            }
            let mut field_roots = Vec::with_capacity(fields.len());
            for field in fields {
                let key = field.attrs.json_rename.as_deref().unwrap_or(&field.name);
                let field_ty = subst_template(&field.ty, type_args);
                let found = entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v);
                let val = match found {
                    Some(vnode) => match decode_value_lean(w, vnode, &field_ty, depth + 1) {
                        Ok(v) => v,
                        Err(e) => {
                            w.pop_roots_to(mark);
                            return Err(format!("field `{key}`: {e}"));
                        }
                    },
                    None if is_nullable(&field_ty) => Value::NULL,
                    None => {
                        w.pop_roots_to(mark);
                        return Err(format!("missing required field `{key}`"));
                    }
                };
                field_roots.push(w.push_root(val));
            }
            let inst = unsafe { w.alloc_instance_val(cls_ptr) };
            let inst_raw = value_as_raw_ptr(inst);
            let slots = unsafe { instance_slots_ptr(inst_raw) };
            let no_gc = w.no_gc();
            for (i, rt) in targ_roots.into_iter().enumerate() {
                unsafe { w.heap().store_slot(no_gc, &*slots.add(i), w.get_root(rt)) };
            }
            for (i, rf) in field_roots.into_iter().enumerate() {
                unsafe {
                    w.heap()
                        .store_slot(no_gc, &*slots.add(n_targs + i), w.get_root(rf));
                }
            }
            w.pop_roots_to(mark);
            Ok(inst)
        }
        RealizedTy::Unknown => decode_dynamic_json(w, node, depth + 1),
        _ => Err("unsupported parameter type in JSON decode".into()),
    }
}

fn decode_dynamic_json(w: &mut OSWorker, node: &JsonVal, depth: usize) -> Result<Value, String> {
    if depth > MAX_DEPTH {
        return Err("maximum decoding depth exceeded".into());
    }
    match node {
        JsonVal::Null => Ok(Value::NULL),
        JsonVal::Bool(b) => Ok(Value::boolean(*b)),
        JsonVal::Int(i) => Ok(Value::int(*i)),
        JsonVal::BigInt(s) => {
            let limbs = decimal_to_twos_comp_limbs(s)?;
            Ok(w.alloc_bigint_val(&limbs))
        }
        JsonVal::Float(f) => Ok(Value::float(*f)),
        JsonVal::String(s) => Ok(w.alloc_string_val(s)),
        JsonVal::Array(items) => {
            let mark = w.root_mark();
            let elem_ptr = realized_ty_ptr(w, &RealizedTy::Unknown);
            let arr = w.alloc_array_val(items.len(), elem_ptr);
            let r_arr = w.push_root(arr);
            for item in items {
                let v = decode_dynamic_json(w, item, depth + 1)?;
                unsafe { array_push(w, w.get_root(r_arr), v) };
            }
            let out = w.get_root(r_arr);
            w.pop_roots_to(mark);
            Ok(out)
        }
        JsonVal::Object(entries) => {
            let mark = w.root_mark();
            let k_ptr = realized_ty_ptr(w, &RealizedTy::String);
            let r_kt = w.push_root(unsafe { Value::object(TAG_OBJ_TYPE, k_ptr.cast::<Object>()) });
            let v_ptr = realized_ty_ptr(w, &RealizedTy::Unknown);
            let k_ptr_live = unsafe {
                ThinPtr::<TypeObject>::from_addr(NonNull::new_unchecked(
                    value_as_raw_ptr(w.get_root(r_kt)).cast(),
                ))
            };
            let map = w.alloc_map_val(entries.len(), k_ptr_live, v_ptr);
            let r_map = w.push_root(map);
            for (k_raw, v_node) in entries {
                let k_val = w.alloc_string_val(k_raw);
                let r_k = w.push_root(k_val);
                let v_val = decode_dynamic_json(w, v_node, depth + 1)?;
                unsafe { map_set_lean_host(w, r_map, w.get_root(r_k), v_val) };
            }
            let out = w.get_root(r_map);
            w.pop_roots_to(mark);
            Ok(out)
        }
    }
}

// ============================================================================
// Lean direct host-boundary JSON encoder (`Value` -> JSON string)
// ============================================================================

fn field_json_key(field: &ClassField) -> &str {
    field.attrs.json_rename.as_deref().unwrap_or(&field.name)
}

fn encode_map_key_text(val: Value) -> Result<String, String> {
    if let Some(s) = unsafe { read_str(val) } {
        return Ok(s.to_owned());
    }
    if let Some(i) = val.as_int() {
        return Ok(i.to_string());
    }
    if let Some(b) = val.as_boolean() {
        return Ok(if b { "true" } else { "false" }.to_owned());
    }
    match unsafe { value_layout(val) } {
        Some(ObjectLayout::EnumVariant) => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            Ok(unsafe { &*(*ev).name }.to_string())
        }
        Some(ObjectLayout::BigInt) => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            let mut s = String::new();
            write_twos_comp_decimal(limbs, &mut s);
            Ok(s)
        }
        _ => Err("map key cannot be serialized to JSON string".into()),
    }
}

/// Safety bounds on host-boundary JSON serialization so shared DAGs (`x = [x, x]`)
/// return a clean render error instead of exhausting Wasm linear memory.
const JSON_MAX_NODES: usize = 1_000_000;
const JSON_MAX_OUTPUT_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const JSON_LIMIT_MESSAGE: &str = "JSON serialization output limit exceeded";

/// Encodes a live BAML [`Value`] directly into JSON text (no `resumable::Driver`,
/// no `baml_type::normalize`, no `num_bigint`).
pub(crate) unsafe fn encode_value_json_lean(
    w: &mut OSWorker,
    val: Value,
    out: &mut String,
) -> Result<(), String> {
    let mut active = Vec::new();
    let mut nodes = 0usize;
    unsafe { encode_value_json_depth(w, val, &mut active, &mut nodes, 0, out) }
}

/// Whether `val`, written out as a tree, is over the bounds
/// [`encode_value_json_lean`] keeps to. The full resumable codec builds the
/// whole tree in memory before it writes any text, so this is asked first.
///
/// An instance with a `ToJson` hook counts as one node, as the hook decides what
/// is written for it. Cycles and values nested too deeply are left for the codec
/// to report.
pub(crate) unsafe fn exceeds_json_limits(w: &mut OSWorker, val: Value) -> bool {
    let mark = w.root_mark();
    let mut size = JsonSize { nodes: 0, bytes: 0 };
    let exceeded = matches!(
        unsafe { measure_json(w, val, &mut Vec::new(), &mut size, 0) },
        Err(MeasureStop::LimitExceeded)
    );
    w.pop_roots_to(mark);
    exceeded
}

struct JsonSize {
    nodes: usize,
    bytes: usize,
}

enum MeasureStop {
    LimitExceeded,
    /// The codec fails on this value, so its size does not matter.
    CodecReports,
}

/// Leaves its roots for [`exceeds_json_limits`] to pop when it stops early.
unsafe fn measure_json(
    w: &mut OSWorker,
    val: Value,
    active: &mut Vec<usize>,
    size: &mut JsonSize,
    depth: usize,
) -> Result<(), MeasureStop> {
    if depth >= MAX_DEPTH {
        return Err(MeasureStop::CodecReports);
    }
    size.nodes += 1;
    if size.nodes > JSON_MAX_NODES || size.bytes > JSON_MAX_OUTPUT_BYTES {
        return Err(MeasureStop::LimitExceeded);
    }
    let val = unwrap_cells(val).ok_or(MeasureStop::CodecReports)?;
    let layout = match unsafe { value_layout(val) } {
        Some(ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice) => {
            size.bytes += unsafe { read_str(val) }.map_or(0, str::len);
            return Ok(());
        }
        Some(
            layout @ (ObjectLayout::Array
            | ObjectLayout::Tuple
            | ObjectLayout::Map
            | ObjectLayout::Instance),
        ) => layout,
        _ => return Ok(()),
    };

    let raw = value_as_raw_ptr(val);
    if active
        .iter()
        .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
    {
        return Err(MeasureStop::CodecReports);
    }
    let mark = w.root_mark();
    let r_val = w.push_root(val);
    active.push(r_val);
    match layout {
        ObjectLayout::Array => {
            let (len, st) = unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
            let r_st = w.push_root(unsafe {
                Value::object(bex2_abi::TAG_OBJ_GENERIC, st.cast::<Object>())
            });
            for i in 0..len {
                let st_raw = value_as_raw_ptr(w.get_root(r_st));
                let elem = unsafe { (*array_storage_data_ptr(st_raw).add(i)).get_relaxed() };
                unsafe { measure_json(w, elem, active, size, depth + 1) }?;
            }
        }
        ObjectLayout::Tuple => {
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            for i in 0..len {
                let cur_raw = value_as_raw_ptr(w.get_root(r_val));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                unsafe { measure_json(w, elem, active, size, depth + 1) }?;
            }
        }
        ObjectLayout::Map => {
            let entries: Vec<(usize, usize)> = unsafe { snapshot_map_entries_rooted(w, r_val) }
                .into_iter()
                .map(|(k, v, _)| (w.push_root(k), w.push_root(v)))
                .collect();
            for (r_k, r_v) in entries {
                size.bytes += unsafe { read_str(w.get_root(r_k)) }.map_or(0, str::len);
                unsafe { measure_json(w, w.get_root(r_v), active, size, depth + 1) }?;
            }
        }
        ObjectLayout::Instance => {
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls_ref = unsafe { inst.as_ref().class().as_ref() };
            if lookup_class_hook(w, cls_ref, HookKind::ToJson).is_none() {
                let type_args = usize::from(*cls_ref.type_args());
                for (i, field) in cls_ref.fields().iter().enumerate() {
                    size.bytes += field_json_key(field).len();
                    let cur_raw = value_as_raw_ptr(w.get_root(r_val));
                    let fv =
                        unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                    unsafe { measure_json(w, fv, active, size, depth + 1) }?;
                }
            }
        }
        _ => unreachable!("only containers get here"),
    }
    active.pop();
    w.pop_roots_to(mark);
    Ok(())
}

unsafe fn encode_value_json_depth(
    w: &mut OSWorker,
    val: Value,
    active: &mut Vec<usize>,
    nodes: &mut usize,
    depth: usize,
    out: &mut String,
) -> Result<(), String> {
    if depth >= MAX_DEPTH {
        return Err("maximum recursion depth exceeded in JSON serialization".into());
    }
    if *nodes >= JSON_MAX_NODES || out.len() >= JSON_MAX_OUTPUT_BYTES {
        return Err(JSON_LIMIT_MESSAGE.into());
    }
    *nodes += 1;
    if val.is_null() {
        out.push_str("null");
        return Ok(());
    }
    if let Some(b) = val.as_boolean() {
        out.push_str(if b { "true" } else { "false" });
        return Ok(());
    }
    if let Some(i) = val.as_int() {
        let _ = write!(out, "{i}");
        return Ok(());
    }
    if let Some(f) = val.as_float() {
        if !f.is_finite() {
            return Err("cannot serialize non-finite float to JSON".into());
        }
        let s = f.to_string();
        out.push_str(&s);
        // Preserve float-vs-integer distinction at the JSON boundary (matching
        // `serde_json`) so large integral floats like `9007199254740992.0`
        // remain JS `number` rather than being treated as unsafe integers.
        if !s.contains('.') && !s.contains('e') && !s.contains('E') {
            out.push_str(".0");
        }
        return Ok(());
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        return Err("cannot serialize value to JSON".into());
    };
    match layout {
        ObjectLayout::Cell => {
            let inner = unsafe {
                (*value_as_raw_ptr(val).cast::<CellObject>())
                    .value
                    .get_relaxed()
            };
            unsafe { encode_value_json_depth(w, inner, active, nodes, depth + 1, out) }
        }
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
            let s = unsafe { read_str(val).unwrap_or("") };
            write_escaped_str(out, s);
            Ok(())
        }
        ObjectLayout::BigInt => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            write_twos_comp_decimal(limbs, out);
            Ok(())
        }
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            let name: &str = unsafe { &(*ev).name };
            write_escaped_str(out, name);
            Ok(())
        }
        ObjectLayout::Array => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic array in JSON serialization".into());
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            out.push('[');
            let (len, st) = unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
            let r_st = w.push_root(unsafe {
                Value::object(bex2_abi::TAG_OBJ_GENERIC, st.cast::<Object>())
            });
            for i in 0..len {
                if i > 0 {
                    out.push(',');
                }
                let st_raw = value_as_raw_ptr(w.get_root(r_st));
                let elem = unsafe { (*array_storage_data_ptr(st_raw).add(i)).get_relaxed() };
                if let Err(e) =
                    unsafe { encode_value_json_depth(w, elem, active, nodes, depth + 1, out) }
                {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push(']');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic tuple in JSON serialization".into());
            }
            let mark = w.root_mark();
            let r_tup = w.push_root(val);
            active.push(r_tup);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            out.push('[');
            for i in 0..len {
                if i > 0 {
                    out.push(',');
                }
                let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                if let Err(e) =
                    unsafe { encode_value_json_depth(w, elem, active, nodes, depth + 1, out) }
                {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push(']');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Map => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic map in JSON serialization".into());
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                rooted.push((w.push_root(k), w.push_root(v)));
            }
            out.push('{');
            for (idx, (rk, rv)) in rooted.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                let k_str = match encode_map_key_text(w.get_root(rk)) {
                    Ok(s) => s,
                    Err(e) => {
                        active.pop();
                        w.pop_roots_to(mark);
                        return Err(e);
                    }
                };
                write_escaped_str(out, &k_str);
                out.push(':');
                if let Err(e) = unsafe {
                    encode_value_json_depth(w, w.get_root(rv), active, nodes, depth + 1, out)
                } {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push('}');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Instance => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                return Err("cyclic object in JSON serialization".into());
            }
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls_ref = unsafe { inst.as_ref().class().as_ref() };
            let type_args = usize::from(*cls_ref.type_args());
            let fields = cls_ref.fields();
            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            active.push(r_inst);
            out.push('{');
            let mut written = 0usize;
            for (i, field) in fields.iter().enumerate() {
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                let raw_fv =
                    unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                let fv = unwrap_cells(raw_fv).unwrap_or(raw_fv);
                if field.attrs.json_omit_null && fv.is_null() {
                    continue;
                }
                if written > 0 {
                    out.push(',');
                }
                written += 1;
                write_escaped_str(out, field_json_key(field));
                out.push(':');
                if let Err(e) =
                    unsafe { encode_value_json_depth(w, fv, active, nodes, depth + 1, out) }
                {
                    active.pop();
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            }
            out.push('}');
            active.pop();
            w.pop_roots_to(mark);
            Ok(())
        }
        ObjectLayout::Bytes => {
            Err("uint8array requires explicit encoding (use to_base64() or to_hex())".into())
        }
        ObjectLayout::Closure
        | ObjectLayout::BoundMethod
        | ObjectLayout::RawFunction
        | ObjectLayout::RealizedFunction
        | ObjectLayout::HostClosure => Err("cannot serialize function to JSON".into()),
        ObjectLayout::Future => Err("cannot serialize `future` to JSON".into()),
        _ => Err("cannot serialize value to JSON".into()),
    }
}

// ============================================================================
// Lean direct Display formatter (`Value` -> plain text, zero `LoweringTy::fmt`)
// ============================================================================

/// Formats a live BAML [`Value`] for plain-text display / uncaught error
/// rendering without pulling `ops::format_value_depth`, `LoweringTy::fmt`,
/// or `num_bigint`.
const DISPLAY_MAX_NODES: usize = 4_096;
const DISPLAY_MAX_BYTES: usize = 256 * 1024;

struct DisplayBudget {
    nodes: usize,
    truncated: bool,
}

pub(crate) unsafe fn format_value_display_lean(w: &mut OSWorker, val: Value) -> String {
    let mut out = String::new();
    let mut active = Vec::new();
    let mut budget = DisplayBudget {
        nodes: 0,
        truncated: false,
    };
    unsafe { format_display_depth(w, val, false, &mut active, 0, &mut budget, &mut out) };
    out
}

unsafe fn format_display_depth(
    w: &mut OSWorker,
    val: Value,
    nested: bool,
    active: &mut Vec<usize>,
    depth: usize,
    budget: &mut DisplayBudget,
    out: &mut String,
) {
    if depth >= MAX_DEPTH {
        out.push_str("<...>");
        return;
    }
    budget.nodes += 1;
    if budget.nodes > DISPLAY_MAX_NODES || out.len() >= DISPLAY_MAX_BYTES {
        if !budget.truncated {
            budget.truncated = true;
            out.push_str("<...>");
        }
        return;
    }
    if val.is_null() {
        out.push_str("null");
        return;
    }
    if val.is_omitted() {
        out.push_str("<omitted>");
        return;
    }
    if let Some(b) = val.as_boolean() {
        out.push_str(if b { "true" } else { "false" });
        return;
    }
    if let Some(i) = val.as_int() {
        let _ = write!(out, "{i}");
        return;
    }
    if let Some(f) = val.as_float() {
        out.push_str(&format_float(f));
        return;
    }
    let Some(layout) = (unsafe { value_layout(val) }) else {
        out.push_str("<value>");
        return;
    };
    match layout {
        ObjectLayout::Cell => {
            let inner = unsafe {
                (*value_as_raw_ptr(val).cast::<CellObject>())
                    .value
                    .get_relaxed()
            };
            unsafe { format_display_depth(w, inner, nested, active, depth + 1, budget, out) };
        }
        ObjectLayout::SmallString | ObjectLayout::String | ObjectLayout::StringSlice => {
            let s = unsafe { read_str(val).unwrap_or("") };
            if nested {
                write_escaped_str(out, s);
            } else {
                out.push_str(s);
            }
        }
        ObjectLayout::BigInt => {
            let raw = value_as_raw_ptr(val);
            let obj =
                unsafe { ThinPtr::<BigIntObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let count = unsafe { *obj.as_ref().limb_count() } as usize;
            let limbs = unsafe { std::slice::from_raw_parts(bigint_limbs_ptr(raw), count) };
            write_twos_comp_decimal(limbs, out);
        }
        ObjectLayout::EnumVariant => {
            let ev = value_as_raw_ptr(val).cast::<EnumVariantObject>();
            out.push_str(unsafe { &(*ev).name });
        }
        ObjectLayout::Bytes => {
            let raw = value_as_raw_ptr(val).cast::<BytesObject>();
            let len = unsafe { (*raw).len };
            let _ = write!(out, "uint8array({len})");
        }
        ObjectLayout::Type => out.push_str("<type>"),
        ObjectLayout::RustInstance => {
            if let Some(cls) = unsafe { instance_class_ref(val) } {
                out.push_str(cls.name());
            } else {
                out.push_str("<rust>");
            }
        }
        ObjectLayout::Instance => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let inst =
                unsafe { ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let cls_ref = unsafe { inst.as_ref().class().as_ref() };
            out.push_str(cls_ref.name());
            let fields = cls_ref.fields();
            if fields.is_empty() {
                return;
            }
            let mark = w.root_mark();
            let r_inst = w.push_root(val);
            active.push(r_inst);
            let type_args = usize::from(*cls_ref.type_args());
            out.push_str(" { ");
            for (i, field) in fields.iter().enumerate() {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&field.name);
                out.push_str(": ");
                let cur_raw = value_as_raw_ptr(w.get_root(r_inst));
                let fv = unsafe { (*instance_slots_ptr(cur_raw).add(type_args + i)).get_relaxed() };
                unsafe { format_display_depth(w, fv, true, active, depth + 1, budget, out) };
            }
            out.push_str(" }");
            active.pop();
            w.pop_roots_to(mark);
        }
        ObjectLayout::Array => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let mark = w.root_mark();
            let r_arr = w.push_root(val);
            active.push(r_arr);
            let (len, st) = unsafe { snapshot_array_len_and_storage(raw.cast::<ArrayObject>()) };
            let r_st = w.push_root(unsafe {
                Value::object(bex2_abi::TAG_OBJ_GENERIC, st.cast::<Object>())
            });
            out.push('[');
            for i in 0..len {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                let st_raw = value_as_raw_ptr(w.get_root(r_st));
                let elem = unsafe { (*array_storage_data_ptr(st_raw).add(i)).get_relaxed() };
                unsafe { format_display_depth(w, elem, true, active, depth + 1, budget, out) };
            }
            out.push(']');
            active.pop();
            w.pop_roots_to(mark);
        }
        ObjectLayout::Tuple => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let mark = w.root_mark();
            let r_tup = w.push_root(val);
            active.push(r_tup);
            let tup =
                unsafe { ThinPtr::<TupleObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
            let len = unsafe { *tup.as_ref().len() } as usize;
            out.push('(');
            for i in 0..len {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                let cur_raw = value_as_raw_ptr(w.get_root(r_tup));
                let elem = unsafe { (*tuple_data_ptr(cur_raw).add(i)).value };
                unsafe { format_display_depth(w, elem, true, active, depth + 1, budget, out) };
            }
            out.push(')');
            active.pop();
            w.pop_roots_to(mark);
        }
        ObjectLayout::Map => {
            let raw = value_as_raw_ptr(val);
            if active
                .iter()
                .any(|&r| value_as_raw_ptr(w.get_root(r)) == raw)
            {
                out.push_str("<...>");
                return;
            }
            let mark = w.root_mark();
            let r_map = w.push_root(val);
            active.push(r_map);
            let snapshot = unsafe { snapshot_map_entries_rooted(w, r_map) };
            let mut rooted = Vec::with_capacity(snapshot.len());
            for (k, v, _) in snapshot {
                rooted.push((w.push_root(k), w.push_root(v)));
            }
            out.push('{');
            for (i, (rk, rv)) in rooted.into_iter().enumerate() {
                if budget.truncated {
                    break;
                }
                if i > 0 {
                    out.push_str(", ");
                }
                unsafe {
                    format_display_depth(w, w.get_root(rk), true, active, depth + 1, budget, out);
                }
                if budget.truncated {
                    break;
                }
                out.push_str(": ");
                unsafe {
                    format_display_depth(w, w.get_root(rv), true, active, depth + 1, budget, out);
                }
            }
            out.push('}');
            active.pop();
            w.pop_roots_to(mark);
        }
        _ => out.push_str("<value>"),
    }
}
