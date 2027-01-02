//! Lossless, deterministic Borsh wire codec for [`crate::RealizedTy<WireHead>`].
//!
//! [`RealizedTy`] already derives [`borsh::BorshSerialize`] and
//! [`borsh::BorshDeserialize`] with `#[borsh(use_discriminant = true)]`, so its
//! wire representation is directly the Borsh encoding of
//! `RealizedTy<WireHead>` with zero schema compiler or intermediate message
//! layer:
//!
//! - Every `RealizedTy` variant begins with its explicit `u8` discriminant
//!   matching `baml_type::family::Ty` (`0..=38`), followed by its fields in
//!   declaration order.
//! - Fixed-width integers are little-endian (`u64`, `i64`, `u32`).
//! - `Option<T>` is `0u8` (`None`) or `1u8` followed by `T` (`Some`).
//! - `String`, `Name`, and slices (`Box<[T]>`) are `u32` LE length followed by
//!   elements/UTF-8 bytes.
//! - `Literal` uses sequential discriminants (`0` Int, `1` Bigint as `u32` LE
//!   length + two's-complement signed LE bytes, `2` Float string, `3` String,
//!   `4` Bool `0|1`).
//! - `Freshness` is `0` (`Fresh`) or `1` (`Regular`).
//! - `FunctionParamMode` is `0` (`Required`) or `1` (`Optional`).

use std::fmt;

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{Freshness, HeadDisplay, Literal, Name, RealizedFunctionParamTy, RealizedTy};

/// Owned nominal type head carried across the FFI boundary.
///
/// Runtime identity is `type_tag` (matching `baml_type::TaggedTypeName` and
/// `TypeHead`). All fields participate in `PartialEq`/`Eq`/`Hash`/`Ord` so
/// wire round-trip checks verify lossless preservation of every field.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct WireHead {
    /// Runtime unique `TypeTag` (distinguishes shadowed/unlisted/anonymous declarations).
    pub type_tag: u64,
    /// Index into `baml_lib_describe.types` when exported (`None` for unlisted/internal types).
    pub describe_type_id: Option<u32>,
    /// Canonical qualified spelling (e.g. `"user.Box"`, `"baml.media.Image"`), or `""` if anonymous.
    pub qualified_name: String,
}

impl WireHead {
    pub fn new(
        type_tag: u64,
        describe_type_id: Option<u32>,
        qualified_name: impl Into<String>,
    ) -> Self {
        Self {
            type_tag,
            describe_type_id,
            qualified_name: qualified_name.into(),
        }
    }
}

impl HeadDisplay for WireHead {
    fn head_display_name(&self) -> String {
        self.qualified_name.clone()
    }
}

/// Maximum `RealizedTy` nesting depth supported across the Borsh wire boundary
/// by both encoder and decoder (and mirrored by every native SDK decoder).
pub const MAX_WIRE_DEPTH: usize = 100;

/// Errors returned when encoding a [`RealizedTy<WireHead>`] to Borsh bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireEncodeError {
    DepthLimitExceeded { depth: usize, limit: usize },
    Borsh(String),
}

impl fmt::Display for WireEncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DepthLimitExceeded { depth, limit } => write!(
                f,
                "realized type nesting depth {depth} exceeds maximum supported depth {limit}"
            ),
            Self::Borsh(msg) => write!(f, "borsh wire encode error: {msg}"),
        }
    }
}

impl std::error::Error for WireEncodeError {}

/// Errors returned when decoding a [`RealizedTy<WireHead>`] from Borsh bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireDecodeError {
    DepthLimitExceeded { limit: usize },
    InvalidWire(String),
}

impl fmt::Display for WireDecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DepthLimitExceeded { limit } => write!(
                f,
                "realized type nesting depth exceeds maximum supported depth {limit}"
            ),
            Self::InvalidWire(msg) => write!(f, "borsh wire decode error: {msg}"),
        }
    }
}

impl std::error::Error for WireDecodeError {}

fn push_children<'a>(
    ty: &'a RealizedTy<WireHead>,
    child_depth: usize,
    stack: &mut Vec<(&'a RealizedTy<WireHead>, usize)>,
) {
    match ty {
        RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Float
        | RealizedTy::String
        | RealizedTy::Bool
        | RealizedTy::Null
        | RealizedTy::Uint8Array
        | RealizedTy::Literal(_, _)
        | RealizedTy::Enum(_)
        | RealizedTy::EnumVariant(_, _)
        | RealizedTy::Type
        | RealizedTy::Resource
        | RealizedTy::PromptAst
        | RealizedTy::TypeAlias(_)
        | RealizedTy::Unknown
        | RealizedTy::Never => {}
        RealizedTy::List(elem) => stack.push((elem, child_depth)),
        RealizedTy::Class(_, args) | RealizedTy::Union(args) | RealizedTy::Tuple(args) => {
            for arg in args {
                stack.push((arg, child_depth));
            }
        }
        RealizedTy::Interface(_, generics, assoc) => {
            for g in generics {
                stack.push((g, child_depth));
            }
            for (_, t) in assoc {
                stack.push((t, child_depth));
            }
        }
        RealizedTy::Map { key, value } => {
            stack.push((key, child_depth));
            stack.push((value, child_depth));
        }
        RealizedTy::Future(value, throws) => {
            stack.push((value, child_depth));
            stack.push((throws, child_depth));
        }
        RealizedTy::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for p in params {
                stack.push((&p.ty, child_depth));
            }
            stack.push((ret, child_depth));
            stack.push((throws, child_depth));
        }
    }
}

/// Compute the recursive `RealizedTy` nesting depth of `ty` iteratively (stack-safe).
///
/// Leaf variants (`Int`, `Literal`, `Enum`, `EnumVariant`, `TypeAlias`, etc.)
/// have depth `1`; each recursive wrapper (`List`, `Map`, `Class`, `Interface`,
/// `Union`, `Tuple`, `Function`, `Future`) adds `1` above its deepest child.
pub fn wire_nesting_depth(ty: &RealizedTy<WireHead>) -> usize {
    let mut max_depth = 0;
    let mut stack = vec![(ty, 1usize)];
    while let Some((node, depth)) = stack.pop() {
        if depth > max_depth {
            max_depth = depth;
        }
        push_children(node, depth + 1, &mut stack);
    }
    max_depth
}

/// Bounded iterative check rejecting trees deeper than `limit` during descent.
fn check_wire_depth(ty: &RealizedTy<WireHead>, limit: usize) -> Result<(), WireEncodeError> {
    let mut stack = vec![(ty, 1usize)];
    while let Some((node, depth)) = stack.pop() {
        if depth > limit {
            return Err(WireEncodeError::DepthLimitExceeded { depth, limit });
        }
        push_children(node, depth + 1, &mut stack);
    }
    Ok(())
}

/// Encode a [`RealizedTy<WireHead>`] into Borsh wire bytes, rejecting types
/// whose nesting depth exceeds [`MAX_WIRE_DEPTH`].
pub fn try_encode_realized_ty(ty: &RealizedTy<WireHead>) -> Result<Vec<u8>, WireEncodeError> {
    check_wire_depth(ty, MAX_WIRE_DEPTH)?;
    borsh::to_vec(ty).map_err(|e| WireEncodeError::Borsh(e.to_string()))
}

/// Encode a [`RealizedTy<WireHead>`] into Borsh wire bytes.
///
/// # Panics
///
/// Panics if `ty` exceeds [`MAX_WIRE_DEPTH`] nested types (use
/// [`try_encode_realized_ty`] for fallible encoding).
pub fn encode_realized_ty(ty: &RealizedTy<WireHead>) -> Vec<u8> {
    try_encode_realized_ty(ty).unwrap_or_else(|e| panic!("{e}"))
}

/// Zero-allocation depth-bounded validator over untrusted Borsh `RealizedTy`
/// bytes so deeply nested or malformed length prefixes fail cleanly before
/// invoking `borsh::from_slice`.
struct SliceCursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> SliceCursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    fn read_u8(&mut self) -> Result<u8, WireDecodeError> {
        if self.pos >= self.bytes.len() {
            return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
        }
        let b = self.bytes[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn skip_exact(&mut self, n: usize) -> Result<(), WireDecodeError> {
        if n > self.remaining() {
            return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
        }
        self.pos += n;
        Ok(())
    }

    fn read_u32(&mut self) -> Result<u32, WireDecodeError> {
        if self.remaining() < 4 {
            return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
        }
        let mut buf = [0u8; 4];
        buf.copy_from_slice(&self.bytes[self.pos..self.pos + 4]);
        self.pos += 4;
        Ok(u32::from_le_bytes(buf))
    }

    fn skip_bytes(&mut self) -> Result<(), WireDecodeError> {
        let len = self.read_u32()? as usize;
        self.skip_exact(len)
    }

    fn skip_string(&mut self) -> Result<(), WireDecodeError> {
        let len = self.read_u32()? as usize;
        if len > self.remaining() {
            return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
        }
        let s = &self.bytes[self.pos..self.pos + len];
        if std::str::from_utf8(s).is_err() {
            return Err(WireDecodeError::InvalidWire("invalid UTF-8".to_string()));
        }
        self.pos += len;
        Ok(())
    }

    fn skip_head(&mut self) -> Result<(), WireDecodeError> {
        self.skip_exact(8)?; // type_tag: u64
        match self.read_u8()? {
            0 => {}
            1 => self.skip_exact(4)?, // describe_type_id: u32
            tag => {
                return Err(WireDecodeError::InvalidWire(format!(
                    "invalid Option tag {tag}"
                )));
            }
        }
        self.skip_string()
    }

    fn skip_literal(&mut self) -> Result<(), WireDecodeError> {
        match self.read_u8()? {
            0 => self.skip_exact(8),     // Int(i64)
            1 => self.skip_bytes(),      // Bigint(signed LE bytes)
            2 | 3 => self.skip_string(), // Float(String) | String(String)
            4 => match self.read_u8()? {
                0 | 1 => Ok(()),
                b => Err(WireDecodeError::InvalidWire(format!(
                    "invalid bool byte {b}"
                ))),
            },
            tag => Err(WireDecodeError::InvalidWire(format!(
                "invalid Literal discriminant {tag}"
            ))),
        }
    }

    fn skip_realized_ty(&mut self, depth: usize) -> Result<(), WireDecodeError> {
        if depth > MAX_WIRE_DEPTH {
            return Err(WireDecodeError::DepthLimitExceeded {
                limit: MAX_WIRE_DEPTH,
            });
        }
        match self.read_u8()? {
            // Unit variants
            0 | 1 | 2 | 3 | 4 | 5 | 6 | 19 | 20 | 21 | 27 | 28 => Ok(()),
            // Literal(Literal, Freshness)
            8 => {
                self.skip_literal()?;
                match self.read_u8()? {
                    0 | 1 => Ok(()),
                    f => Err(WireDecodeError::InvalidWire(format!(
                        "invalid Freshness discriminant {f}"
                    ))),
                }
            }
            // Class(WireHead, Box<[RealizedTy]>)
            9 => {
                self.skip_head()?;
                let n = self.read_u32()? as usize;
                if n > self.remaining() {
                    return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
                }
                for _ in 0..n {
                    self.skip_realized_ty(depth + 1)?;
                }
                Ok(())
            }
            // Interface(WireHead, Box<[RealizedTy]>, Box<[(Name, RealizedTy)]>)
            10 => {
                self.skip_head()?;
                let n_gen = self.read_u32()? as usize;
                if n_gen > self.remaining() {
                    return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
                }
                for _ in 0..n_gen {
                    self.skip_realized_ty(depth + 1)?;
                }
                let n_assoc = self.read_u32()? as usize;
                if n_assoc > self.remaining() {
                    return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
                }
                for _ in 0..n_assoc {
                    self.skip_string()?;
                    self.skip_realized_ty(depth + 1)?;
                }
                Ok(())
            }
            // Enum(WireHead) | TypeAlias(WireHead)
            11 | 24 => self.skip_head(),
            // EnumVariant(WireHead, Name)
            12 => {
                self.skip_head()?;
                self.skip_string()
            }
            // List(Box<RealizedTy>)
            13 => self.skip_realized_ty(depth + 1),
            // Map { key, value } | Future(value, throws)
            14 | 17 => {
                self.skip_realized_ty(depth + 1)?;
                self.skip_realized_ty(depth + 1)
            }
            // Union(Box<[RealizedTy]>) | Tuple(Box<[RealizedTy]>)
            15 | 38 => {
                let n = self.read_u32()? as usize;
                if n > self.remaining() {
                    return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
                }
                for _ in 0..n {
                    self.skip_realized_ty(depth + 1)?;
                }
                Ok(())
            }
            // Function { kind, params, ret, lends, throws }
            16 => {
                match self.read_u8()? {
                    0..=2 => {}
                    k => {
                        return Err(WireDecodeError::InvalidWire(format!(
                            "invalid ClosureKind discriminant {k}"
                        )));
                    }
                }
                let n = self.read_u32()? as usize;
                if n > self.remaining() {
                    return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
                }
                for _ in 0..n {
                    match self.read_u8()? {
                        0 => {}
                        1 => self.skip_string()?,
                        tag => {
                            return Err(WireDecodeError::InvalidWire(format!(
                                "invalid Option tag {tag}"
                            )));
                        }
                    }
                    self.skip_realized_ty(depth + 1)?;
                    match self.read_u8()? {
                        0 | 1 => {}
                        m => {
                            return Err(WireDecodeError::InvalidWire(format!(
                                "invalid FunctionParamMode discriminant {m}"
                            )));
                        }
                    }
                    match self.read_u8()? {
                        0..=3 => {}
                        o => {
                            return Err(WireDecodeError::InvalidWire(format!(
                                "invalid ParamOwnership discriminant {o}"
                            )));
                        }
                    }
                }
                self.skip_realized_ty(depth + 1)?;
                match self.read_u8()? {
                    0 => {}
                    1 => {
                        match self.read_u8()? {
                            0 | 1 => {}
                            b => {
                                return Err(WireDecodeError::InvalidWire(format!(
                                    "invalid bool byte {b}"
                                )));
                            }
                        }
                        let n_places = self.read_u32()? as usize;
                        if n_places > self.remaining() {
                            return Err(WireDecodeError::InvalidWire("unexpected EOF".to_string()));
                        }
                        for _ in 0..n_places {
                            match self.read_u8()? {
                                0 | 1 => {}
                                b => {
                                    return Err(WireDecodeError::InvalidWire(format!(
                                        "invalid bool byte {b}"
                                    )));
                                }
                            }
                            self.skip_string()?;
                            let n_fields = self.read_u32()? as usize;
                            if n_fields > self.remaining() {
                                return Err(WireDecodeError::InvalidWire(
                                    "unexpected EOF".to_string(),
                                ));
                            }
                            for _ in 0..n_fields {
                                self.skip_string()?;
                            }
                        }
                    }
                    tag => {
                        return Err(WireDecodeError::InvalidWire(format!(
                            "invalid Option tag {tag}"
                        )));
                    }
                }
                self.skip_realized_ty(depth + 1)
            }
            tag => Err(WireDecodeError::InvalidWire(format!(
                "unknown RealizedTy discriminant {tag}"
            ))),
        }
    }
}

/// Decode a [`RealizedTy<WireHead>`] from Borsh wire bytes.
pub fn decode_realized_ty(bytes: &[u8]) -> Result<RealizedTy<WireHead>, WireDecodeError> {
    let mut cursor = SliceCursor::new(bytes);
    cursor.skip_realized_ty(1)?;
    if cursor.remaining() != 0 {
        return Err(WireDecodeError::InvalidWire(format!(
            "trailing {} bytes after RealizedTy",
            cursor.remaining()
        )));
    }
    borsh::from_slice(bytes).map_err(|e| WireDecodeError::InvalidWire(e.to_string()))
}

/// Canonicalize a [`RealizedTy<WireHead>`] for runtime equality and canonical
/// wire transmission: normalizes [`Freshness::Fresh`] to [`Freshness::Regular`]
/// and sorts `Interface` associated-type bindings by name.
pub fn canonicalize(ty: &RealizedTy<WireHead>) -> RealizedTy<WireHead> {
    match ty {
        RealizedTy::Literal(lit, _) => RealizedTy::Literal(lit.clone(), Freshness::Regular),
        RealizedTy::Interface(head, generics, assoc) => {
            let generics = generics.iter().map(canonicalize).collect();
            let mut assoc_vec: Vec<(Name, RealizedTy<WireHead>)> = assoc
                .iter()
                .map(|(n, t)| (n.clone(), canonicalize(t)))
                .collect();
            assoc_vec.sort_by(|(a, _), (b, _)| a.cmp(b));
            RealizedTy::Interface(head.clone(), generics, assoc_vec.into_boxed_slice())
        }
        other => other.map_children(&mut |child| canonicalize(child)),
    }
}

/// Deterministic golden fixture corpus covering all 24 `RealizedTy` variants,
/// leaf edge cases, and nested compositions. Suitable for cross-language wire
/// decoder parity tests (Rust / Go / Python / TypeScript).
pub fn golden_fixtures() -> Vec<(&'static str, RealizedTy<WireHead>)> {
    use num_bigint::BigInt;

    let class_head = WireHead::new(0x1111_2222_3333_4444, Some(7), "user.Box");
    let anon_head = WireHead::new(0xDEAD_BEEF_CAFE_BABE, None, "");
    let iface_head = WireHead::new(0x2222_3333_4444_5555, Some(12), "user.Iterator");
    let enum_head = WireHead::new(0x3333_4444_5555_6666, Some(3), "user.Color");
    let alias_head = WireHead::new(0x4444_5555_6666_7777, None, "user.JsonValue");

    let huge_pos = BigInt::parse_bytes(b"12345678901234567890123456789012345678901234567890", 10)
        .expect("valid bigint");
    let huge_neg = -huge_pos.clone();

    vec![
        ("int", RealizedTy::Int),
        ("bigint", RealizedTy::Bigint),
        ("float", RealizedTy::Float),
        ("string", RealizedTy::String),
        ("bool", RealizedTy::Bool),
        ("null", RealizedTy::Null),
        ("uint8_array", RealizedTy::Uint8Array),
        (
            "literal_int_regular",
            RealizedTy::Literal(Literal::Int(-42), Freshness::Regular),
        ),
        (
            "literal_int_fresh",
            RealizedTy::Literal(Literal::Int(0), Freshness::Fresh),
        ),
        (
            "literal_bigint_zero",
            RealizedTy::Literal(Literal::Bigint(BigInt::ZERO), Freshness::Regular),
        ),
        (
            "literal_bigint_pos_huge",
            RealizedTy::Literal(Literal::Bigint(huge_pos), Freshness::Regular),
        ),
        (
            "literal_bigint_neg_huge",
            RealizedTy::Literal(Literal::Bigint(huge_neg), Freshness::Fresh),
        ),
        (
            "literal_float",
            RealizedTy::Literal(Literal::Float("-0.0e5".to_string()), Freshness::Regular),
        ),
        (
            "literal_string",
            RealizedTy::Literal(
                Literal::String("hello\nworld".to_string()),
                Freshness::Regular,
            ),
        ),
        (
            "literal_bool",
            RealizedTy::Literal(Literal::Bool(true), Freshness::Fresh),
        ),
        (
            "class_simple",
            RealizedTy::Class(class_head.clone(), Box::new([])),
        ),
        (
            "class_generic",
            RealizedTy::Class(
                class_head.clone(),
                Box::new([RealizedTy::Int, RealizedTy::String]),
            ),
        ),
        (
            "class_anonymous",
            RealizedTy::Class(anon_head, Box::new([RealizedTy::Null])),
        ),
        (
            "interface",
            RealizedTy::Interface(
                iface_head,
                Box::new([RealizedTy::String]),
                Box::new([
                    (Name::new("Error"), RealizedTy::Never),
                    (
                        Name::new("Item"),
                        RealizedTy::Class(class_head.clone(), Box::new([RealizedTy::Int])),
                    ),
                ]),
            ),
        ),
        ("enum", RealizedTy::Enum(enum_head.clone())),
        (
            "enum_variant",
            RealizedTy::EnumVariant(enum_head, Name::new("Red")),
        ),
        ("list", RealizedTy::List(Box::new(RealizedTy::Int))),
        (
            "map",
            RealizedTy::Map {
                key: Box::new(RealizedTy::String),
                value: Box::new(RealizedTy::List(Box::new(RealizedTy::Bool))),
            },
        ),
        (
            "union",
            RealizedTy::Union(Box::new([
                RealizedTy::Int,
                RealizedTy::String,
                RealizedTy::Null,
            ])),
        ),
        (
            "function",
            RealizedTy::Function {
                kind: crate::ClosureKind::Shared,
                params: Box::new([
                    RealizedFunctionParamTy::required(None, RealizedTy::Int),
                    RealizedFunctionParamTy::required(Some(Name::new("")), RealizedTy::String),
                    RealizedFunctionParamTy::optional(
                        Some(Name::new("limit")),
                        RealizedTy::Union(Box::new([RealizedTy::Int, RealizedTy::Null])),
                    ),
                ]),
                ret: Box::new(RealizedTy::Class(class_head, Box::new([RealizedTy::Float]))),
                lends: None,
                throws: Box::new(RealizedTy::Never),
            },
        ),
        (
            "future",
            RealizedTy::Future(
                Box::new(RealizedTy::String),
                Box::new(RealizedTy::Union(Box::new([
                    RealizedTy::String,
                    RealizedTy::Int,
                ]))),
            ),
        ),
        ("type", RealizedTy::Type),
        ("resource", RealizedTy::Resource),
        ("prompt_ast", RealizedTy::PromptAst),
        ("type_alias", RealizedTy::TypeAlias(alias_head)),
        ("unknown", RealizedTy::Unknown),
        ("never", RealizedTy::Never),
        (
            "tuple",
            RealizedTy::Tuple(Box::new([
                RealizedTy::Int,
                RealizedTy::Bool,
                RealizedTy::Uint8Array,
            ])),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use num_bigint::BigInt;

    use super::*;
    use crate::FunctionParamMode;

    /// Locked Borsh wire discriminants for every `RealizedTy` variant.
    /// Matches `baml_type::family::Ty` (`#[borsh(use_discriminant = true)]`)
    /// and every SDK's Borsh decoder switch table.
    const LOCKED_VARIANT_TAGS: &[(&str, u8)] = &[
        ("Int", 0),
        ("Bigint", 1),
        ("Float", 2),
        ("String", 3),
        ("Bool", 4),
        ("Null", 5),
        ("Uint8Array", 6),
        ("Literal", 8),
        ("Class", 9),
        ("Interface", 10),
        ("Enum", 11),
        ("EnumVariant", 12),
        ("List", 13),
        ("Map", 14),
        ("Union", 15),
        ("Function", 16),
        ("Future", 17),
        ("Type", 19),
        ("Resource", 20),
        ("PromptAst", 21),
        ("TypeAlias", 24),
        ("Unknown", 27),
        ("Never", 28),
        ("Tuple", 38),
    ];

    #[test]
    fn golden_fixtures_all_round_trip() {
        let fixtures = golden_fixtures();
        assert!(fixtures.len() >= 24);
        for (label, ty) in &fixtures {
            let bytes = encode_realized_ty(ty);
            let decoded = decode_realized_ty(&bytes)
                .unwrap_or_else(|e| panic!("fixture `{label}` failed to decode: {e}"));
            assert_eq!(&decoded, ty, "fixture `{label}` round-trip mismatch");
        }
    }

    #[test]
    fn borsh_discriminants_locked_for_all_24_variants() {
        assert_eq!(LOCKED_VARIANT_TAGS.len(), 24);

        let head = WireHead::new(1, Some(0), "user.T");
        let sample_for = |name: &str| -> RealizedTy<WireHead> {
            match name {
                "Int" => RealizedTy::Int,
                "Bigint" => RealizedTy::Bigint,
                "Float" => RealizedTy::Float,
                "String" => RealizedTy::String,
                "Bool" => RealizedTy::Bool,
                "Null" => RealizedTy::Null,
                "Uint8Array" => RealizedTy::Uint8Array,
                "Literal" => RealizedTy::Literal(Literal::Int(1), Freshness::Regular),
                "Class" => RealizedTy::Class(head.clone(), Box::new([])),
                "Interface" => RealizedTy::Interface(head.clone(), Box::new([]), Box::new([])),
                "Enum" => RealizedTy::Enum(head.clone()),
                "EnumVariant" => RealizedTy::EnumVariant(head.clone(), Name::new("A")),
                "List" => RealizedTy::List(Box::new(RealizedTy::Int)),
                "Map" => RealizedTy::Map {
                    key: Box::new(RealizedTy::String),
                    value: Box::new(RealizedTy::Int),
                },
                "Union" => RealizedTy::Union(Box::new([RealizedTy::Int, RealizedTy::Null])),
                "Function" => RealizedTy::Function {
                    kind: crate::ClosureKind::Shared,
                    params: Box::new([]),
                    ret: Box::new(RealizedTy::Null),
                    lends: None,
                    throws: Box::new(RealizedTy::Never),
                },
                "Future" => {
                    RealizedTy::Future(Box::new(RealizedTy::Int), Box::new(RealizedTy::Never))
                }
                "Type" => RealizedTy::Type,
                "Resource" => RealizedTy::Resource,
                "PromptAst" => RealizedTy::PromptAst,
                "TypeAlias" => RealizedTy::TypeAlias(head.clone()),
                "Unknown" => RealizedTy::Unknown,
                "Never" => RealizedTy::Never,
                "Tuple" => RealizedTy::Tuple(Box::new([RealizedTy::Int])),
                other => panic!("missing sample constructor for variant `{other}`"),
            }
        };

        for &(name, expected_tag) in LOCKED_VARIANT_TAGS {
            let ty = sample_for(name);

            // Exhaustive check so adding any new variant fails compilation.
            let check_tag = |t: &RealizedTy<WireHead>| -> u8 {
                match t {
                    RealizedTy::Int => 0,
                    RealizedTy::Bigint => 1,
                    RealizedTy::Float => 2,
                    RealizedTy::String => 3,
                    RealizedTy::Bool => 4,
                    RealizedTy::Null => 5,
                    RealizedTy::Uint8Array => 6,
                    RealizedTy::Literal(_, _) => 8,
                    RealizedTy::Class(_, _) => 9,
                    RealizedTy::Interface(_, _, _) => 10,
                    RealizedTy::Enum(_) => 11,
                    RealizedTy::EnumVariant(_, _) => 12,
                    RealizedTy::List(_) => 13,
                    RealizedTy::Map { .. } => 14,
                    RealizedTy::Union(_) => 15,
                    RealizedTy::Function { .. } => 16,
                    RealizedTy::Future(_, _) => 17,
                    RealizedTy::Type => 19,
                    RealizedTy::Resource => 20,
                    RealizedTy::PromptAst => 21,
                    RealizedTy::TypeAlias(_) => 24,
                    RealizedTy::Unknown => 27,
                    RealizedTy::Never => 28,
                    RealizedTy::Tuple(_) => 38,
                }
            };
            assert_eq!(check_tag(&ty), expected_tag);

            let bytes = encode_realized_ty(&ty);
            assert!(!bytes.is_empty(), "variant `{name}` encoded to empty bytes");
            assert_eq!(
                bytes[0], expected_tag,
                "variant `{name}` Borsh discriminant drift: got {}, expected {expected_tag}",
                bytes[0]
            );
            assert_eq!(decode_realized_ty(&bytes).unwrap(), ty);
        }
    }

    #[test]
    fn leaf_enum_borsh_discriminants_are_locked() {
        assert_eq!(borsh::to_vec(&Freshness::Fresh).unwrap(), vec![0]);
        assert_eq!(borsh::to_vec(&Freshness::Regular).unwrap(), vec![1]);

        assert_eq!(
            borsh::to_vec(&FunctionParamMode::Required).unwrap(),
            vec![0]
        );
        assert_eq!(
            borsh::to_vec(&FunctionParamMode::Optional).unwrap(),
            vec![1]
        );

        assert_eq!(borsh::to_vec(&Literal::Int(0)).unwrap()[0], 0);
        assert_eq!(borsh::to_vec(&Literal::Bigint(BigInt::ZERO)).unwrap()[0], 1);
        assert_eq!(
            borsh::to_vec(&Literal::Float("1.0".to_string())).unwrap()[0],
            2
        );
        assert_eq!(
            borsh::to_vec(&Literal::String(String::new())).unwrap()[0],
            3
        );
        assert_eq!(borsh::to_vec(&Literal::Bool(false)).unwrap(), vec![4, 0]);
        assert_eq!(borsh::to_vec(&Literal::Bool(true)).unwrap(), vec![4, 1]);
    }

    #[test]
    fn bigint_edge_cases_round_trip() {
        let cases = [
            BigInt::ZERO,
            BigInt::from(1),
            BigInt::from(-1),
            BigInt::from(127),
            BigInt::from(128),
            BigInt::from(-128),
            BigInt::from(-129),
            BigInt::from(255),
            BigInt::from(256),
            BigInt::from(-256),
            BigInt::from(i64::MIN),
            BigInt::from(i64::MAX),
            BigInt::from(u128::MAX),
            -BigInt::from(u128::MAX) - BigInt::from(1),
            BigInt::from(1u8) << 512u32,
            -(BigInt::from(1u8) << 512u32) + BigInt::from(1),
        ];

        for val in cases {
            let ty = RealizedTy::Literal(Literal::Bigint(val.clone()), Freshness::Regular);
            let bytes = encode_realized_ty(&ty);
            let decoded = decode_realized_ty(&bytes).unwrap();
            assert_eq!(decoded, ty, "bigint `{val}` failed round-trip");
        }
    }

    #[test]
    fn function_param_name_presence_distinguishes_none_empty_and_named() {
        let fn_ty = RealizedTy::Function {
            kind: crate::ClosureKind::Shared,
            params: Box::new([
                RealizedFunctionParamTy {
                    name: None,
                    ty: RealizedTy::Int,
                    mode: FunctionParamMode::Required,
                    ownership: crate::ParamOwnership::Look,
                },
                RealizedFunctionParamTy {
                    name: Some(Name::new("")),
                    ty: RealizedTy::String,
                    mode: FunctionParamMode::Required,
                    ownership: crate::ParamOwnership::Look,
                },
                RealizedFunctionParamTy {
                    name: Some(Name::new("x")),
                    ty: RealizedTy::Bool,
                    mode: FunctionParamMode::Optional,
                    ownership: crate::ParamOwnership::Look,
                },
            ]),
            ret: Box::new(RealizedTy::Null),
            lends: None,
            throws: Box::new(RealizedTy::Never),
        };
        let bytes = encode_realized_ty(&fn_ty);
        let decoded = decode_realized_ty(&bytes).unwrap();
        assert_eq!(decoded, fn_ty);
    }

    #[test]
    fn deeply_nested_tree_round_trips() {
        let head = |tag, id, name| WireHead::new(tag, id, name);
        let ty = RealizedTy::Future(
            Box::new(RealizedTy::Map {
                key: Box::new(RealizedTy::EnumVariant(
                    head(10, Some(1), "user.Key"),
                    Name::new("Primary"),
                )),
                value: Box::new(RealizedTy::Tuple(Box::new([
                    RealizedTy::Function {
                        kind: crate::ClosureKind::Shared,
                        params: Box::new([RealizedFunctionParamTy::optional(
                            Some(Name::new("cb")),
                            RealizedTy::Interface(
                                head(20, Some(2), "user.Handler"),
                                Box::new([RealizedTy::List(Box::new(RealizedTy::Class(
                                    head(30, None, ""),
                                    Box::new([RealizedTy::TypeAlias(head(
                                        40,
                                        Some(3),
                                        "user.Rec",
                                    ))]),
                                )))]),
                                Box::new([(
                                    Name::new("Out"),
                                    RealizedTy::Union(Box::new([
                                        RealizedTy::Literal(Literal::Bool(false), Freshness::Fresh),
                                        RealizedTy::Type,
                                        RealizedTy::Resource,
                                        RealizedTy::PromptAst,
                                        RealizedTy::Unknown,
                                    ])),
                                )]),
                            ),
                        )]),
                        ret: Box::new(RealizedTy::Uint8Array),
                        lends: None,
                        throws: Box::new(RealizedTy::Bigint),
                    },
                    RealizedTy::Float,
                ]))),
            }),
            Box::new(RealizedTy::Never),
        );

        let bytes = encode_realized_ty(&ty);
        let decoded = decode_realized_ty(&bytes).unwrap();
        assert_eq!(decoded, ty);
    }

    #[test]
    fn decode_rejects_malformed_inputs() {
        // Empty input
        assert!(matches!(
            decode_realized_ty(&[]),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Unknown RealizedTy discriminant (7 = Media, excluded from RealizedTy)
        assert!(matches!(
            decode_realized_ty(&[7]),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Trailing bytes after Int (0)
        assert!(matches!(
            decode_realized_ty(&[0, 0]),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Truncated List
        assert!(matches!(
            decode_realized_ty(&[13]),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Invalid Freshness discriminant (99) on Literal(Int(1), 99)
        let mut bad_freshness = vec![8, 0];
        bad_freshness.extend_from_slice(&1i64.to_le_bytes());
        bad_freshness.push(99);
        assert!(matches!(
            decode_realized_ty(&bad_freshness),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Invalid FunctionParamMode discriminant (42)
        let bad_mode = vec![
            16, // Function
            1, 0, 0, 0,  // 1 param
            0,  // name: None
            0,  // ty: Int
            42, // invalid mode
            5,  // ret: Null
            28, // throws: Never
        ];
        assert!(matches!(
            decode_realized_ty(&bad_mode),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Malicious huge length prefix does not OOM
        let huge_union = vec![15, 0xFF, 0xFF, 0xFF, 0xFF];
        assert!(matches!(
            decode_realized_ty(&huge_union),
            Err(WireDecodeError::InvalidWire(_))
        ));
        // Invalid UTF-8 in Enum head qualified_name
        let bad_utf8 = vec![
            11, // Enum
            1, 0, 0, 0, 0, 0, 0, 0, // type_tag = 1
            0, // describe_type_id = None
            2, 0, 0, 0, // len = 2
            0xFF, 0xFE, // invalid UTF-8
        ];
        assert!(matches!(
            decode_realized_ty(&bad_utf8),
            Err(WireDecodeError::InvalidWire(_))
        ));
    }

    #[test]
    fn canonicalize_normalizes_freshness_and_sorts_associated_types() {
        let head = WireHead::new(1, Some(1), "user.I");
        let ty = RealizedTy::Interface(
            head.clone(),
            Box::new([RealizedTy::Literal(Literal::Int(5), Freshness::Fresh)]),
            Box::new([
                (Name::new("Z"), RealizedTy::String),
                (
                    Name::new("A"),
                    RealizedTy::Literal(Literal::Bool(true), Freshness::Fresh),
                ),
            ]),
        );
        let canon = canonicalize(&ty);
        assert_eq!(
            canon,
            RealizedTy::Interface(
                head,
                Box::new([RealizedTy::Literal(Literal::Int(5), Freshness::Regular)]),
                Box::new([
                    (
                        Name::new("A"),
                        RealizedTy::Literal(Literal::Bool(true), Freshness::Regular),
                    ),
                    (Name::new("Z"), RealizedTy::String),
                ]),
            )
        );
    }

    #[test]
    fn deterministic_golden_fixture_encoding() {
        for (label, ty) in golden_fixtures() {
            let a = encode_realized_ty(&ty);
            let b = encode_realized_ty(&ty);
            assert_eq!(a, b, "fixture `{label}` encoding is not deterministic");
        }
    }

    #[test]
    fn wire_depth_limit_enforced_on_encode_and_decode() {
        let mut at_limit = RealizedTy::Int;
        for _ in 0..(MAX_WIRE_DEPTH - 1) {
            at_limit = RealizedTy::List(Box::new(at_limit));
        }
        assert_eq!(wire_nesting_depth(&at_limit), MAX_WIRE_DEPTH);
        let bytes = try_encode_realized_ty(&at_limit).expect("at-limit type must encode");
        assert_eq!(
            decode_realized_ty(&bytes).expect("at-limit type must decode"),
            at_limit
        );

        let over_limit = RealizedTy::List(Box::new(at_limit));
        assert_eq!(wire_nesting_depth(&over_limit), MAX_WIRE_DEPTH + 1);
        assert_eq!(
            try_encode_realized_ty(&over_limit),
            Err(WireEncodeError::DepthLimitExceeded {
                depth: MAX_WIRE_DEPTH + 1,
                limit: MAX_WIRE_DEPTH,
            })
        );
        let raw_over = borsh::to_vec(&over_limit).expect("raw borsh serialize");
        assert_eq!(
            decode_realized_ty(&raw_over),
            Err(WireDecodeError::DepthLimitExceeded {
                limit: MAX_WIRE_DEPTH,
            })
        );

        // Extremely deep raw payload fails cleanly without stack overflow.
        let mut malicious = vec![13u8; 50_000];
        malicious.push(0);
        assert_eq!(
            decode_realized_ty(&malicious),
            Err(WireDecodeError::DepthLimitExceeded {
                limit: MAX_WIRE_DEPTH,
            })
        );

        // Extremely deep in-memory List chain is rejected iteratively without stack overflow.
        let mut very_deep = RealizedTy::Int;
        for _ in 0..20_000 {
            very_deep = RealizedTy::List(Box::new(very_deep));
        }
        assert_eq!(wire_nesting_depth(&very_deep), 20_001);
        assert_eq!(
            try_encode_realized_ty(&very_deep),
            Err(WireEncodeError::DepthLimitExceeded {
                depth: MAX_WIRE_DEPTH + 1,
                limit: MAX_WIRE_DEPTH,
            })
        );
        // Tear down iteratively so recursive Drop does not overflow the test stack.
        while let RealizedTy::List(inner) = very_deep {
            very_deep = *inner;
        }
    }

    #[test]
    #[should_panic(expected = "exceeds maximum supported depth")]
    fn encode_realized_ty_panics_past_depth_limit() {
        let mut over = RealizedTy::Int;
        for _ in 0..MAX_WIRE_DEPTH {
            over = RealizedTy::List(Box::new(over));
        }
        let _ = encode_realized_ty(&over);
    }
}
