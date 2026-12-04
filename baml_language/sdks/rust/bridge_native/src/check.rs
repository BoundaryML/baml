//! The load-time check of an SDK against a library, and the one place the
//! two may differ in layout.
//!
//! The SDK ships a shape string per function and per type (see
//! `sdkgen_rust/src/native.rs`, `write_shape`). Here they are parsed and
//! compared structurally with the library's `describe`. Two layouts are
//! accepted as the same type:
//!
//! - equal, or
//! - equal once the library's nested unions are flattened. The types the
//!   generator reads lose some grouping the library keeps: `IS? | bool` and
//!   `(IS | bool)?` are one type to the generator, but the library describes
//!   the first as `<<int|string>|bool>?` and the second as
//!   `<int|string|bool>?`. The generated codec uses the flat member list;
//!   when the library nests, the result bytes are rewritten to the flat
//!   layout ([`transcode`]) before they are decoded. From host to library a
//!   union is self-describing, so arguments need no rewrite.
//!
//! Anything else is a mismatch: the function or type is never used, and a
//! call or decode that reaches it fails with the reason.

use crate::{
    error::DecodeError,
    library::{Linked, TypeKind},
    value::DescribedTy,
    wire::{Reader, tag},
};

/// A type as the SDK spells it in a shape string.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ShapeTy {
    Int,
    Float,
    Bool,
    Null,
    String,
    Bytes,
    BigInt,
    Unknown,
    /// A literal, as spelled (`"red"`, `7`, `true`).
    Literal(String),
    /// A class or enum, by qualified name.
    Named(String),
    Optional(Box<ShapeTy>),
    List(Box<ShapeTy>),
    Map(Box<ShapeTy>, Box<ShapeTy>),
    Tuple(Vec<ShapeTy>),
    Union(Vec<ShapeTy>),
}

/// A parsed type shape: a class's fields or an enum's variants.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum TypeShape {
    Class(Vec<(String, ShapeTy)>),
    Enum(Vec<String>),
}

/// A parsed function shape.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FunctionShape {
    /// (name, has default, type)
    pub(crate) params: Vec<(String, bool, ShapeTy)>,
    pub(crate) returns: ShapeTy,
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

impl<'a> Parser<'a> {
    fn new(s: &'a str) -> Self {
        Self {
            s: s.as_bytes(),
            i: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.s[self.i..].starts_with(lit.as_bytes()) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, lit: &str) -> Option<()> {
        self.eat(lit).then_some(())
    }

    fn word(&mut self) -> &'a str {
        let start = self.i;
        while let Some(c) = self.peek() {
            if c.is_ascii_alphanumeric() || c == b'_' || c == b'.' || c == b'$' || c == b'@' {
                self.i += 1;
            } else {
                break;
            }
        }
        std::str::from_utf8(&self.s[start..self.i]).unwrap_or("")
    }

    /// A literal as spelled: a Rust-`Debug` string (quotes included), or a
    /// number or bool up to the next delimiter.
    fn literal(&mut self) -> Option<String> {
        let start = self.i;
        if self.peek() == Some(b'"') {
            self.i += 1;
            while let Some(c) = self.peek() {
                self.i += 1;
                match c {
                    b'\\' => self.i += 1,
                    b'"' => break,
                    _ => {}
                }
            }
        } else {
            while let Some(c) = self.peek() {
                if b",|>)?[]}".contains(&c) {
                    break;
                }
                self.i += 1;
            }
        }
        std::str::from_utf8(self.s.get(start..self.i)?)
            .ok()
            .map(str::to_string)
    }

    fn ty(&mut self) -> Option<ShapeTy> {
        let mut t = self.base()?;
        loop {
            if self.eat("?") {
                t = ShapeTy::Optional(Box::new(t));
            } else if self.eat("[]") {
                t = ShapeTy::List(Box::new(t));
            } else {
                return Some(t);
            }
        }
    }

    fn list(&mut self, sep: &str, close: &str) -> Option<Vec<ShapeTy>> {
        let mut items = Vec::new();
        if self.eat(close) {
            return Some(items);
        }
        loop {
            items.push(self.ty()?);
            if self.eat(close) {
                return Some(items);
            }
            self.expect(sep)?;
        }
    }

    fn base(&mut self) -> Option<ShapeTy> {
        if self.eat("<") {
            return self.list("|", ">").map(ShapeTy::Union);
        }
        if self.eat("(") {
            return self.list(",", ")").map(ShapeTy::Tuple);
        }
        if self.eat("map<") {
            let k = self.ty()?;
            self.expect(",")?;
            let v = self.ty()?;
            self.expect(">")?;
            return Some(ShapeTy::Map(Box::new(k), Box::new(v)));
        }
        if self.eat("lit:") {
            return self.literal().map(ShapeTy::Literal);
        }
        if self.eat("@") {
            return Some(ShapeTy::Named(self.word().to_string()));
        }
        Some(match self.word() {
            "int" => ShapeTy::Int,
            "float" => ShapeTy::Float,
            "bool" => ShapeTy::Bool,
            "null" => ShapeTy::Null,
            "string" => ShapeTy::String,
            "bytes" => ShapeTy::Bytes,
            "bigint" => ShapeTy::BigInt,
            "unknown" => ShapeTy::Unknown,
            _ => return None,
        })
    }

    fn done(&self) -> bool {
        self.i == self.s.len()
    }
}

pub(crate) fn parse_function(shape: &str) -> Option<FunctionShape> {
    let mut p = Parser::new(shape);
    p.expect("(")?;
    let mut params = Vec::new();
    if !p.eat(")") {
        loop {
            let has_default = p.eat("?");
            let name = p.word().to_string();
            p.expect(":")?;
            params.push((name, has_default, p.ty()?));
            if p.eat(")") {
                break;
            }
            p.expect(",")?;
        }
    }
    p.expect("->")?;
    let returns = p.ty()?;
    p.done().then_some(FunctionShape { params, returns })
}

pub(crate) fn parse_type(shape: &str) -> Option<TypeShape> {
    let mut p = Parser::new(shape);
    if p.eat("#(") {
        let mut variants = Vec::new();
        if !p.eat(")") {
            loop {
                variants.push(p.word().to_string());
                if p.eat(")") {
                    break;
                }
                p.expect(",")?;
            }
        }
        return p.done().then_some(TypeShape::Enum(variants));
    }
    p.expect("{")?;
    let mut fields = Vec::new();
    if !p.eat("}") {
        loop {
            let name = p.word().to_string();
            p.expect(":")?;
            fields.push((name, p.ty()?));
            if p.eat("}") {
                break;
            }
            p.expect(",")?;
        }
    }
    p.done().then_some(TypeShape::Class(fields))
}

/// A library union's members with nested unions flattened, and whether any
/// was nested.
fn flatten(members: &[DescribedTy]) -> (Vec<&DescribedTy>, bool) {
    let mut out = Vec::new();
    let mut nested = false;
    for m in members {
        if let DescribedTy::Union(inner) = m {
            nested = true;
            out.extend(flatten(inner).0);
        } else {
            out.push(m);
        }
    }
    (out, nested)
}

/// Whether the library type `lib` is the SDK's `sdk`. `Some(true)` when they
/// match only once the library's nested unions are flattened (the bytes need
/// [`transcode`]); classes and enums match by name here, their bodies are
/// checked per type.
pub(crate) fn same(lib: &DescribedTy, sdk: &ShapeTy, linked: &Linked) -> Option<bool> {
    use DescribedTy as L;
    use ShapeTy as S;
    match (lib, sdk) {
        (L::Int, S::Int)
        | (L::Float, S::Float)
        | (L::Bool, S::Bool)
        | (L::Null, S::Null)
        | (L::String, S::String)
        | (L::Bytes, S::Bytes)
        | (L::BigInt, S::BigInt)
        | (L::Dynamic, S::Unknown) => Some(false),
        (L::Literal(v), S::Literal(s)) => {
            (crate::library::literal_spelling(v) == *s).then_some(false)
        }
        (L::Class(id) | L::Enum(id), S::Named(name)) => {
            (linked.described(*id)?.qualified == *name).then_some(false)
        }
        (L::Optional(a), S::Optional(b)) | (L::List(a), S::List(b)) => same(a, b, linked),
        (L::Map(k1, v1), S::Map(k2, v2)) => Some(same(k1, k2, linked)? | same(v1, v2, linked)?),
        (L::Tuple(a), S::Tuple(b)) if a.len() == b.len() => {
            let mut needs = false;
            for (x, y) in a.iter().zip(b) {
                needs |= same(x, y, linked)?;
            }
            Some(needs)
        }
        (L::Union(a), S::Union(b)) => {
            let (flat, nested) = flatten(a);
            if flat.len() != b.len() {
                return None;
            }
            let mut needs = nested;
            for (x, y) in flat.into_iter().zip(b) {
                needs |= same(x, y, linked)?;
            }
            Some(needs)
        }
        _ => None,
    }
}

/// The class and enum ids a library type mentions (not through class bodies).
pub(crate) fn mentions(ty: &DescribedTy, out: &mut Vec<u32>) {
    match ty {
        DescribedTy::Class(id) | DescribedTy::Enum(id) => out.push(*id),
        DescribedTy::Optional(a) | DescribedTy::List(a) => mentions(a, out),
        DescribedTy::Map(k, v) => {
            mentions(k, out);
            mentions(v, out);
        }
        DescribedTy::Tuple(items) | DescribedTy::Union(items) => {
            for t in items {
                mentions(t, out);
            }
        }
        _ => {}
    }
}

/// Whether a value of `ty` contains a nested union, directly or through the
/// classes in `nested_classes` (library ids whose bodies have one).
pub(crate) fn has_nesting(
    ty: &DescribedTy,
    nested_classes: &std::collections::HashSet<u32>,
) -> bool {
    match ty {
        DescribedTy::Union(members) => {
            members.iter().any(|m| matches!(m, DescribedTy::Union(_)))
                || members.iter().any(|m| has_nesting(m, nested_classes))
        }
        DescribedTy::Class(id) => nested_classes.contains(id),
        DescribedTy::Optional(a) | DescribedTy::List(a) => has_nesting(a, nested_classes),
        DescribedTy::Map(k, v) => has_nesting(k, nested_classes) || has_nesting(v, nested_classes),
        DescribedTy::Tuple(items) => items.iter().any(|t| has_nesting(t, nested_classes)),
        _ => false,
    }
}

const MAX_DEPTH: usize = 256;

/// Rewrites a value in the library's typed form of `ty` to the SDK's: the
/// same bytes, except that a member of a nested union is reported by its
/// index in the flattened member list.
#[allow(clippy::many_single_char_names)]
pub(crate) fn transcode(
    ty: &DescribedTy,
    r: &mut Reader<'_>,
    out: &mut Vec<u8>,
    linked: &Linked,
    depth: usize,
) -> Result<(), DecodeError> {
    if depth > MAX_DEPTH {
        return Err(DecodeError::TooDeep);
    }
    let d = depth + 1;
    match ty {
        DescribedTy::Int | DescribedTy::Float => out.extend_from_slice(&r.i64()?.to_le_bytes()),
        DescribedTy::Bool => out.push(u8::from(r.bool()?)),
        DescribedTy::Null | DescribedTy::Literal(_) => {}
        DescribedTy::String | DescribedTy::Bytes => {
            let b = r.byte_slice()?;
            put_bytes(out, b);
        }
        DescribedTy::BigInt => {
            out.push(u8::from(r.bool()?));
            let b = r.byte_slice()?;
            put_bytes(out, b);
        }
        DescribedTy::Enum(_) => out.extend_from_slice(&r.u32()?.to_le_bytes()),
        DescribedTy::Class(id) => {
            let Some(TypeKind::Class(fields)) = linked.described(*id).map(|d| &d.kind) else {
                return Err(DecodeError::UnknownTypeId { id: *id });
            };
            for (_, fty) in fields {
                transcode(fty, r, out, linked, d)?;
            }
        }
        DescribedTy::Optional(inner) => {
            let present = r.bool()?;
            out.push(u8::from(present));
            if present {
                transcode(inner, r, out, linked, d)?;
            }
        }
        DescribedTy::List(inner) => {
            let n = r.count()?;
            put_count(out, n);
            for _ in 0..n {
                transcode(inner, r, out, linked, d)?;
            }
        }
        DescribedTy::Map(k, v) => {
            let n = r.count()?;
            put_count(out, n);
            for _ in 0..n {
                transcode(k, r, out, linked, d)?;
                transcode(v, r, out, linked, d)?;
            }
        }
        DescribedTy::Tuple(items) => {
            for item in items {
                transcode(item, r, out, linked, d)?;
            }
        }
        DescribedTy::Union(members) => {
            let (flat, member) = flat_member(members, r)?;
            out.extend_from_slice(&u32::try_from(flat).unwrap_or(u32::MAX).to_le_bytes());
            transcode(member, r, out, linked, d)?;
        }
        DescribedTy::Dynamic => copy_dynamic(r, out, linked, d)?,
        DescribedTy::Other(_) => {
            return Err(DecodeError::WrongType {
                expected: "a value that crosses as bytes",
                got: "a value that needs a handle",
            });
        }
    }
    Ok(())
}

/// Reads a union's member index (and the indexes of nested unions), and
/// returns the member's index in the flattened list and its type.
fn flat_member<'t>(
    members: &'t [DescribedTy],
    r: &mut Reader<'_>,
) -> Result<(usize, &'t DescribedTy), DecodeError> {
    let index = r.u32()? as usize;
    let Some(member) = members.get(index) else {
        return Err(DecodeError::InvalidUnionOptionIndex {
            union: "union",
            index: u32::try_from(index).unwrap_or(u32::MAX),
            arm_count: members.len(),
        });
    };
    let before: usize = members[..index].iter().map(flat_len).sum();
    match member {
        DescribedTy::Union(inner) => {
            let (flat, t) = flat_member(inner, r)?;
            Ok((before + flat, t))
        }
        other => Ok((before, other)),
    }
}

fn flat_len(m: &DescribedTy) -> usize {
    match m {
        DescribedTy::Union(inner) => inner.iter().map(flat_len).sum(),
        _ => 1,
    }
}

fn put_count(out: &mut Vec<u8>, n: usize) {
    out.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
}

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    put_count(out, b.len());
    out.extend_from_slice(b);
}

/// Copies a self-describing value (whose classes are in the library's typed
/// form, rewritten like any other).
#[allow(clippy::many_single_char_names)]
fn copy_dynamic(
    r: &mut Reader<'_>,
    out: &mut Vec<u8>,
    linked: &Linked,
    depth: usize,
) -> Result<(), DecodeError> {
    if depth > MAX_DEPTH {
        return Err(DecodeError::TooDeep);
    }
    let d = depth + 1;
    let t = r.u8()?;
    out.push(t);
    match t {
        tag::NULL => {}
        tag::BOOL => out.push(u8::from(r.bool()?)),
        tag::INT | tag::FLOAT => out.extend_from_slice(&r.i64()?.to_le_bytes()),
        tag::STRING | tag::BYTES => {
            let b = r.byte_slice()?;
            put_bytes(out, b);
        }
        tag::BIGINT => {
            out.push(u8::from(r.bool()?));
            let b = r.byte_slice()?;
            put_bytes(out, b);
        }
        tag::LIST | tag::TUPLE => {
            let n = r.count()?;
            put_count(out, n);
            for _ in 0..n {
                copy_dynamic(r, out, linked, d)?;
            }
        }
        tag::MAP => {
            let n = r.count()?;
            put_count(out, n);
            for _ in 0..2 * n {
                copy_dynamic(r, out, linked, d)?;
            }
        }
        tag::INSTANCE => {
            let id = r.u32()?;
            out.extend_from_slice(&id.to_le_bytes());
            transcode(&DescribedTy::Class(id), r, out, linked, d)?;
        }
        tag::ENUM => {
            out.extend_from_slice(&r.u32()?.to_le_bytes());
            out.extend_from_slice(&r.u32()?.to_le_bytes());
        }
        tag::UNLISTED_INSTANCE => {
            let name = r.byte_slice()?;
            put_bytes(out, name);
            let n = r.count()?;
            put_count(out, n);
            for _ in 0..n {
                let field = r.byte_slice()?;
                put_bytes(out, field);
                copy_dynamic(r, out, linked, d)?;
            }
        }
        tag::UNLISTED_ENUM => {
            let a = r.byte_slice()?;
            put_bytes(out, a);
            let b = r.byte_slice()?;
            put_bytes(out, b);
        }
        other => return Err(DecodeError::UnknownTag { tag: other }),
    }
    Ok(())
}
