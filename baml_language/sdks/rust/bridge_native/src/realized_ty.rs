//! Zero-dependency pure-Rust representation and Protobuf 3 binary wire decoder
//! for `baml.type.v1.RealizedTyPb` (`crates/baml_type_pb/proto/realized_ty.proto`).
//!
//! Because `bridge_native` is embedded directly into generated Rust SDK crates
//! without a `prost` dependency, this module decodes `RealizedTyPb` wire bytes
//! directly, canonicalizes types for deterministic matching, and implements
//! structural equality matching (`RealizedTy::matches_expected`) for handle
//! validation and zero-rewind union dispatch.

use std::fmt;

use num_bigint::{BigInt, Sign};

const MAX_PROTO_DEPTH: usize = 128;

/// Owned nominal type head carried across the FFI boundary (`NominalHeadPb`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct WireHead {
    /// Runtime unique `TypeTag` (distinguishes shadowed/unlisted/anonymous declarations).
    pub type_tag: u64,
    /// Index into `baml_lib_describe.types` when exported (`None` for unlisted/internal types).
    pub describe_type_id: Option<u32>,
    /// Canonical qualified spelling (e.g. `"Box"`, `"baml.media.Image"`), or `""` if anonymous.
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

    /// Matches an actual runtime `WireHead` against an expected host `WireHead`.
    ///
    /// Prefers `describe_type_id` when both carry one, then non-zero `type_tag`,
    /// then non-empty `qualified_name` fallback (tolerating `"user."` prefix
    /// differences for recursive type aliases).
    pub fn matches(&self, expected: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.describe_type_id, expected.describe_type_id) {
            a == b
        } else if self.type_tag != 0 && expected.type_tag != 0 {
            self.type_tag == expected.type_tag
        } else if !self.qualified_name.is_empty() && !expected.qualified_name.is_empty() {
            self.qualified_name == expected.qualified_name
                || self.qualified_name.strip_prefix("user.")
                    == Some(expected.qualified_name.as_str())
                || expected.qualified_name.strip_prefix("user.")
                    == Some(self.qualified_name.as_str())
        } else {
            false
        }
    }
}

impl fmt::Display for WireHead {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.qualified_name.is_empty() {
            f.write_str(&self.qualified_name)
        } else if let Some(id) = self.describe_type_id {
            write!(f, "<type#{id}>")
        } else {
            write!(f, "<anon:{:#x}>", self.type_tag)
        }
    }
}

/// Freshness flag on literal types (`FreshnessPb`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Freshness {
    #[default]
    Regular,
    Fresh,
}

/// Literal value carried by `RealizedTy::Literal` (`LiteralValuePb`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Literal {
    Int(i64),
    Bigint(BigInt),
    Float(String),
    String(String),
    Bool(bool),
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Literal::Int(v) => write!(f, "{v}"),
            Literal::Bigint(v) => write!(f, "{v}n"),
            Literal::Float(s) => f.write_str(s),
            Literal::String(s) => write!(f, "{s:?}"),
            Literal::Bool(b) => write!(f, "{b}"),
        }
    }
}

/// Function parameter mode (`FunctionParamModePb`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FunctionParamMode {
    #[default]
    Required,
    Optional,
}

/// Function parameter type (`FunctionParamTyPb`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FunctionParamTy {
    pub name: Option<String>,
    pub ty: RealizedTy,
    pub mode: FunctionParamMode,
}

impl FunctionParamTy {
    pub fn required(name: Option<String>, ty: RealizedTy) -> Self {
        Self {
            name,
            ty,
            mode: FunctionParamMode::Required,
        }
    }

    pub fn optional(name: Option<String>, ty: RealizedTy) -> Self {
        Self {
            name,
            ty,
            mode: FunctionParamMode::Optional,
        }
    }
}

/// Lossless host-side representation of `baml.type.v1.RealizedTyPb` (all 24 variants).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RealizedTy {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Literal(Literal, Freshness),
    Class(WireHead, Box<[RealizedTy]>),
    Interface(WireHead, Box<[RealizedTy]>, Box<[(String, RealizedTy)]>),
    Enum(WireHead),
    EnumVariant(WireHead, String),
    List(Box<RealizedTy>),
    Map {
        key: Box<RealizedTy>,
        value: Box<RealizedTy>,
    },
    Union(Box<[RealizedTy]>),
    Function {
        params: Box<[FunctionParamTy]>,
        ret: Box<RealizedTy>,
        throws: Box<RealizedTy>,
    },
    Future(Box<RealizedTy>, Box<RealizedTy>),
    Type,
    Resource,
    PromptAst,
    TypeAlias(WireHead),
    Unknown,
    Never,
    Tuple(Box<[RealizedTy]>),
}

impl RealizedTy {
    /// Canonicalizes this type for runtime equality and cache storage:
    /// - normalizes `Freshness::Fresh` to `Freshness::Regular`,
    /// - flattens, deduplicates, and sorts `Union` members,
    /// - sorts `Interface` associated-type bindings by name.
    #[must_use]
    pub fn canonicalize(&self) -> Self {
        match self {
            RealizedTy::Int => RealizedTy::Int,
            RealizedTy::Bigint => RealizedTy::Bigint,
            RealizedTy::Float => RealizedTy::Float,
            RealizedTy::String => RealizedTy::String,
            RealizedTy::Bool => RealizedTy::Bool,
            RealizedTy::Null => RealizedTy::Null,
            RealizedTy::Uint8Array => RealizedTy::Uint8Array,
            RealizedTy::Type => RealizedTy::Type,
            RealizedTy::Resource => RealizedTy::Resource,
            RealizedTy::PromptAst => RealizedTy::PromptAst,
            RealizedTy::Unknown => RealizedTy::Unknown,
            RealizedTy::Never => RealizedTy::Never,
            RealizedTy::Literal(lit, _) => RealizedTy::Literal(lit.clone(), Freshness::Regular),
            RealizedTy::Class(head, args) => {
                RealizedTy::Class(head.clone(), args.iter().map(Self::canonicalize).collect())
            }
            RealizedTy::Interface(head, generics, assoc) => {
                let generics = generics.iter().map(Self::canonicalize).collect();
                let mut assoc_vec: Vec<(String, RealizedTy)> = assoc
                    .iter()
                    .map(|(n, t)| (n.clone(), t.canonicalize()))
                    .collect();
                assoc_vec.sort_by(|(a, _), (b, _)| a.cmp(b));
                RealizedTy::Interface(head.clone(), generics, assoc_vec.into_boxed_slice())
            }
            RealizedTy::Enum(head) => RealizedTy::Enum(head.clone()),
            RealizedTy::EnumVariant(head, variant) => {
                RealizedTy::EnumVariant(head.clone(), variant.clone())
            }
            RealizedTy::List(elem) => RealizedTy::List(Box::new(elem.canonicalize())),
            RealizedTy::Map { key, value } => RealizedTy::Map {
                key: Box::new(key.canonicalize()),
                value: Box::new(value.canonicalize()),
            },
            RealizedTy::Union(members) => {
                fn push_flat(ty: &RealizedTy, out: &mut Vec<RealizedTy>) {
                    match ty {
                        RealizedTy::Union(inner) => {
                            for m in inner {
                                push_flat(m, out);
                            }
                        }
                        other => {
                            let c = other.canonicalize();
                            if let RealizedTy::Union(inner) = c {
                                for m in inner {
                                    if !out.contains(&m) {
                                        out.push(m);
                                    }
                                }
                            } else if !out.contains(&c) {
                                out.push(c);
                            }
                        }
                    }
                }
                let mut flat: Vec<RealizedTy> = Vec::new();
                for m in members {
                    push_flat(m, &mut flat);
                }
                flat.sort();
                flat.dedup();
                if flat.len() == 1 {
                    flat.pop().unwrap()
                } else {
                    RealizedTy::Union(flat.into_boxed_slice())
                }
            }
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => RealizedTy::Function {
                params: params
                    .iter()
                    .map(|p| FunctionParamTy {
                        name: p.name.clone(),
                        ty: p.ty.canonicalize(),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(ret.canonicalize()),
                throws: Box::new(throws.canonicalize()),
            },
            RealizedTy::Future(val, throws) => RealizedTy::Future(
                Box::new(val.canonicalize()),
                Box::new(throws.canonicalize()),
            ),
            RealizedTy::TypeAlias(head) => RealizedTy::TypeAlias(head.clone()),
            RealizedTy::Tuple(elems) => {
                RealizedTy::Tuple(elems.iter().map(Self::canonicalize).collect())
            }
        }
    }

    /// Structural equality matching of an actual runtime `RealizedTy` (`self`)
    /// against an expected host `RealizedTy` (`expected`).
    ///
    /// - Nominal heads are matched via [`WireHead::matches`].
    /// - `Literal` freshness is ignored.
    /// - `Union` members are matched as flattened sets (order-independent and
    ///   immune to `type_tag` vs `describe_type_id` sort-order differences).
    /// - `Function` parameter names are ignored (arity, param modes, param types,
    ///   return type, and throws type are checked; `throws: Unknown` on `expected`
    ///   accepts any concrete `throws` clause).
    /// - `Future` checks exact value equality and exact throws equality (with
    ///   `throws: Unknown` on `expected` accepting any throws clause).
    /// - Containers (`List`, `Map`, `Tuple`, generic `Class`) use exact
    ///   structural invariance (`H8`).
    pub fn matches_expected(&self, expected: &Self) -> bool {
        if matches!(self, RealizedTy::Union(_)) || matches!(expected, RealizedTy::Union(_)) {
            return match_union_sets(self, expected);
        }
        match (self, expected) {
            (RealizedTy::Int, RealizedTy::Int)
            | (RealizedTy::Bigint, RealizedTy::Bigint)
            | (RealizedTy::Float, RealizedTy::Float)
            | (RealizedTy::String, RealizedTy::String)
            | (RealizedTy::Bool, RealizedTy::Bool)
            | (RealizedTy::Null, RealizedTy::Null)
            | (RealizedTy::Uint8Array, RealizedTy::Uint8Array)
            | (RealizedTy::Type, RealizedTy::Type)
            | (RealizedTy::Resource, RealizedTy::Resource)
            | (RealizedTy::PromptAst, RealizedTy::PromptAst)
            | (RealizedTy::Unknown, RealizedTy::Unknown)
            | (RealizedTy::Never, RealizedTy::Never) => true,
            (RealizedTy::Literal(a, _), RealizedTy::Literal(b, _)) => a == b,
            (RealizedTy::Class(ha, args_a), RealizedTy::Class(hb, args_b)) => {
                ha.matches(hb)
                    && args_a.len() == args_b.len()
                    && args_a
                        .iter()
                        .zip(args_b.iter())
                        .all(|(a, b)| a.matches_expected(b))
            }
            (RealizedTy::Interface(ha, ga, aa), RealizedTy::Interface(hb, gb, ab)) => {
                ha.matches(hb)
                    && ga.len() == gb.len()
                    && ga.iter().zip(gb.iter()).all(|(a, b)| a.matches_expected(b))
                    && aa.len() == ab.len()
                    && aa.iter().all(|(na, ta)| {
                        ab.iter()
                            .find(|(nb, _)| nb == na)
                            .is_some_and(|(_, tb)| ta.matches_expected(tb))
                    })
            }
            (RealizedTy::Enum(ha), RealizedTy::Enum(hb))
            | (RealizedTy::TypeAlias(ha), RealizedTy::TypeAlias(hb)) => ha.matches(hb),
            (RealizedTy::EnumVariant(ha, va), RealizedTy::EnumVariant(hb, vb)) => {
                ha.matches(hb) && va == vb
            }
            (RealizedTy::List(a), RealizedTy::List(b)) => a.matches_expected(b),
            (RealizedTy::Map { key: ka, value: va }, RealizedTy::Map { key: kb, value: vb }) => {
                ka.matches_expected(kb) && va.matches_expected(vb)
            }
            (
                RealizedTy::Function {
                    params: pa,
                    ret: ra,
                    throws: ta,
                },
                RealizedTy::Function {
                    params: pb,
                    ret: rb,
                    throws: tb,
                },
            ) => {
                pa.len() == pb.len()
                    && pa
                        .iter()
                        .zip(pb.iter())
                        .all(|(a, b)| a.mode == b.mode && a.ty.matches_expected(&b.ty))
                    && ra.matches_expected(rb)
                    && (matches!(tb.as_ref(), RealizedTy::Unknown) || ta.matches_expected(tb))
            }
            (RealizedTy::Future(va, ta), RealizedTy::Future(vb, tb)) => {
                va.matches_expected(vb)
                    && (matches!(tb.as_ref(), RealizedTy::Unknown) || ta.matches_expected(tb))
            }
            (RealizedTy::Tuple(ea), RealizedTy::Tuple(eb)) => {
                ea.len() == eb.len() && ea.iter().zip(eb.iter()).all(|(a, b)| a.matches_expected(b))
            }
            _ => false,
        }
    }

    /// Whether a value (or handle) of this `RealizedTy` can inhabit `baml.json.json`.
    pub fn inhabits_json(&self) -> bool {
        match self {
            RealizedTy::Null
            | RealizedTy::Bool
            | RealizedTy::Int
            | RealizedTy::Float
            | RealizedTy::String
            | RealizedTy::Bigint
            | RealizedTy::Literal(_, _)
            | RealizedTy::Unknown => true,
            RealizedTy::TypeAlias(head) => head.qualified_name == "baml.json.json",
            RealizedTy::List(elem) => elem.inhabits_json(),
            RealizedTy::Map { key, value } => is_string_key_ty(key) && value.inhabits_json(),
            RealizedTy::Union(members) => members.iter().all(Self::inhabits_json),
            _ => false,
        }
    }

    /// Whether a handle (specifically `List` or `Map`) of this `RealizedTy` inhabits `Json`.
    pub fn handle_inhabits_json(&self) -> bool {
        match self {
            RealizedTy::List(elem) => elem.inhabits_json(),
            RealizedTy::Map { key, value } => is_string_key_ty(key) && value.inhabits_json(),
            _ => false,
        }
    }
}

fn is_string_key_ty(ty: &RealizedTy) -> bool {
    match ty {
        RealizedTy::String | RealizedTy::Literal(Literal::String(_), _) => true,
        RealizedTy::Union(members) => !members.is_empty() && members.iter().all(is_string_key_ty),
        _ => false,
    }
}

fn flatten_union_members<'a>(ty: &'a RealizedTy, out: &mut Vec<&'a RealizedTy>) {
    match ty {
        RealizedTy::Union(members) => {
            for m in members {
                flatten_union_members(m, out);
            }
        }
        other => {
            if !out.iter().any(|existing| existing.matches_expected(other)) {
                out.push(other);
            }
        }
    }
}

fn match_union_sets(actual: &RealizedTy, expected: &RealizedTy) -> bool {
    let mut a_members = Vec::new();
    let mut b_members = Vec::new();
    flatten_union_members(actual, &mut a_members);
    flatten_union_members(expected, &mut b_members);
    if a_members.len() != b_members.len() {
        return false;
    }
    let mut used = vec![false; b_members.len()];
    for a in &a_members {
        let Some(pos) = b_members
            .iter()
            .enumerate()
            .position(|(idx, b)| !used[idx] && a.matches_expected(b))
        else {
            return false;
        };
        used[pos] = true;
    }
    true
}

impl fmt::Display for RealizedTy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RealizedTy::Int => f.write_str("int"),
            RealizedTy::Bigint => f.write_str("bigint"),
            RealizedTy::Float => f.write_str("float"),
            RealizedTy::String => f.write_str("string"),
            RealizedTy::Bool => f.write_str("bool"),
            RealizedTy::Null => f.write_str("null"),
            RealizedTy::Uint8Array => f.write_str("uint8array"),
            RealizedTy::Literal(lit, _) => write!(f, "{lit}"),
            RealizedTy::Class(head, args) => {
                write!(f, "{head}")?;
                if !args.is_empty() {
                    f.write_str("<")?;
                    for (i, arg) in args.iter().enumerate() {
                        if i > 0 {
                            f.write_str(", ")?;
                        }
                        write!(f, "{arg}")?;
                    }
                    f.write_str(">")?;
                }
                Ok(())
            }
            RealizedTy::Interface(head, generics, assoc) => {
                write!(f, "{head}")?;
                if !generics.is_empty() || !assoc.is_empty() {
                    f.write_str("<")?;
                    let mut first = true;
                    for g in generics {
                        if !first {
                            f.write_str(", ")?;
                        }
                        first = false;
                        write!(f, "{g}")?;
                    }
                    for (name, ty) in assoc {
                        if !first {
                            f.write_str(", ")?;
                        }
                        first = false;
                        write!(f, "{name} = {ty}")?;
                    }
                    f.write_str(">")?;
                }
                Ok(())
            }
            RealizedTy::Enum(head) => write!(f, "{head}"),
            RealizedTy::EnumVariant(head, var) => write!(f, "{head}.{var}"),
            RealizedTy::List(elem) => write!(f, "{elem}[]"),
            RealizedTy::Map { key, value } => write!(f, "map<{key}, {value}>"),
            RealizedTy::Union(members) => {
                for (i, m) in members.iter().enumerate() {
                    if i > 0 {
                        f.write_str(" | ")?;
                    }
                    write!(f, "{m}")?;
                }
                Ok(())
            }
            RealizedTy::Function {
                params,
                ret,
                throws,
            } => {
                f.write_str("(")?;
                for (i, p) in params.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    if let Some(name) = &p.name {
                        write!(f, "{name}: ")?;
                    }
                    write!(f, "{}", p.ty)?;
                    if p.mode == FunctionParamMode::Optional {
                        f.write_str("?")?;
                    }
                }
                write!(f, ") -> {ret} throws {throws}")
            }
            RealizedTy::Future(val, throws) => write!(f, "Future<{val}, {throws}>"),
            RealizedTy::Type => f.write_str("type"),
            RealizedTy::Resource => f.write_str("resource"),
            RealizedTy::PromptAst => f.write_str("prompt_ast"),
            RealizedTy::TypeAlias(head) => write!(f, "{head}"),
            RealizedTy::Unknown => f.write_str("unknown"),
            RealizedTy::Never => f.write_str("never"),
            RealizedTy::Tuple(elems) => {
                f.write_str("(")?;
                for (i, e) in elems.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{e}")?;
                }
                f.write_str(")")
            }
        }
    }
}

// ============================================================================
// Zero-dependency Protobuf 3 binary wire decoder
// ============================================================================

/// Decodes a `baml.type.v1.RealizedTyPb` message from Protobuf 3 binary wire bytes.
pub fn decode_realized_ty_pb(bytes: &[u8]) -> Result<RealizedTy, String> {
    decode_realized_ty_depth(bytes, 0)
}

struct ProtoReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ProtoReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn read_varint(&mut self) -> Result<u64, String> {
        let mut val: u64 = 0;
        let mut shift: u32 = 0;
        for i in 0..10 {
            let b = *self
                .buf
                .get(self.pos)
                .ok_or_else(|| "truncated protobuf varint".to_string())?;
            self.pos += 1;
            if i == 9 && b > 1 {
                return Err("protobuf varint overflow".to_string());
            }
            val |= u64::from(b & 0x7F) << shift;
            if b & 0x80 == 0 {
                return Ok(val);
            }
            shift += 7;
        }
        Err("protobuf varint exceeded 10 bytes".to_string())
    }

    fn read_tag(&mut self) -> Result<(u32, u8), String> {
        let tag = self.read_varint()?;
        let field_num = u32::try_from(tag >> 3)
            .map_err(|_| format!("protobuf field number overflow: {tag}"))?;
        if field_num == 0 {
            return Err("invalid protobuf field number 0".to_string());
        }
        let wire_type = (tag & 0x07) as u8;
        Ok((field_num, wire_type))
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], String> {
        let len = usize::try_from(self.read_varint()?)
            .map_err(|_| "protobuf length exceeds usize".to_string())?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| "protobuf length overflow".to_string())?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| "truncated protobuf length-delimited field".to_string())?;
        self.pos = end;
        Ok(slice)
    }

    fn read_string(&mut self) -> Result<String, String> {
        let bytes = self.read_bytes()?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 in protobuf string field".to_string())
    }

    fn skip_field(&mut self, wire_type: u8) -> Result<(), String> {
        match wire_type {
            0 => {
                self.read_varint()?;
                Ok(())
            }
            1 => {
                let end = self
                    .pos
                    .checked_add(8)
                    .ok_or_else(|| "protobuf offset overflow".to_string())?;
                if end > self.buf.len() {
                    return Err("truncated protobuf 64-bit field".to_string());
                }
                self.pos = end;
                Ok(())
            }
            2 => {
                self.read_bytes()?;
                Ok(())
            }
            5 => {
                let end = self
                    .pos
                    .checked_add(4)
                    .ok_or_else(|| "protobuf offset overflow".to_string())?;
                if end > self.buf.len() {
                    return Err("truncated protobuf 32-bit field".to_string());
                }
                self.pos = end;
                Ok(())
            }
            other => Err(format!("unsupported protobuf wire type {other}")),
        }
    }
}

fn expect_wire_type(got: u8, want: u8, field: &str) -> Result<(), String> {
    if got == want {
        Ok(())
    } else {
        Err(format!(
            "unexpected protobuf wire type {got} for `{field}` (expected {want})"
        ))
    }
}

fn check_depth(depth: usize) -> Result<(), String> {
    if depth >= MAX_PROTO_DEPTH {
        Err(format!(
            "RealizedTyPb nesting exceeded maximum depth {MAX_PROTO_DEPTH}"
        ))
    } else {
        Ok(())
    }
}

fn decode_unit(bytes: &[u8]) -> Result<(), String> {
    let mut r = ProtoReader::new(bytes);
    while !r.is_empty() {
        let (_, wt) = r.read_tag()?;
        r.skip_field(wt)?;
    }
    Ok(())
}

fn decode_nominal_head(bytes: &[u8]) -> Result<WireHead, String> {
    let mut r = ProtoReader::new(bytes);
    let mut type_tag: u64 = 0;
    let mut describe_type_id: Option<u32> = None;
    let mut qualified_name = String::new();
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 0, "NominalHeadPb.type_tag")?;
                type_tag = r.read_varint()?;
            }
            2 => {
                expect_wire_type(wt, 0, "NominalHeadPb.describe_type_id")?;
                let v = r.read_varint()?;
                let id = u32::try_from(v)
                    .map_err(|_| format!("NominalHeadPb.describe_type_id overflow: {v}"))?;
                describe_type_id = Some(id);
            }
            3 => {
                expect_wire_type(wt, 2, "NominalHeadPb.qualified_name")?;
                qualified_name = r.read_string()?;
            }
            _ => r.skip_field(wt)?,
        }
    }
    Ok(WireHead {
        type_tag,
        describe_type_id,
        qualified_name,
    })
}

fn decode_bigint(bytes: &[u8]) -> Result<BigInt, String> {
    let mut r = ProtoReader::new(bytes);
    let mut negative = false;
    let mut magnitude_le: &[u8] = &[];
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 0, "BigIntPb.negative")?;
                negative = r.read_varint()? != 0;
            }
            2 => {
                expect_wire_type(wt, 2, "BigIntPb.magnitude_le")?;
                magnitude_le = r.read_bytes()?;
            }
            _ => r.skip_field(wt)?,
        }
    }
    let sign = if negative { Sign::Minus } else { Sign::Plus };
    Ok(BigInt::from_bytes_le(sign, magnitude_le))
}

fn decode_literal_value(bytes: &[u8]) -> Result<Literal, String> {
    let mut r = ProtoReader::new(bytes);
    let mut value: Option<Literal> = None;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 0, "LiteralValuePb.int_val")?;
                #[allow(clippy::cast_possible_wrap)]
                let v = r.read_varint()? as i64;
                value = Some(Literal::Int(v));
            }
            2 => {
                expect_wire_type(wt, 2, "LiteralValuePb.bigint_val")?;
                let sub = r.read_bytes()?;
                value = Some(Literal::Bigint(decode_bigint(sub)?));
            }
            3 => {
                expect_wire_type(wt, 2, "LiteralValuePb.float_val")?;
                value = Some(Literal::Float(r.read_string()?));
            }
            4 => {
                expect_wire_type(wt, 2, "LiteralValuePb.string_val")?;
                value = Some(Literal::String(r.read_string()?));
            }
            5 => {
                expect_wire_type(wt, 0, "LiteralValuePb.bool_val")?;
                value = Some(Literal::Bool(r.read_varint()? != 0));
            }
            _ => r.skip_field(wt)?,
        }
    }
    value.ok_or_else(|| "missing required oneof `value` in `LiteralValuePb`".to_string())
}

fn decode_literal_ty(bytes: &[u8]) -> Result<(Literal, Freshness), String> {
    let mut r = ProtoReader::new(bytes);
    let mut literal: Option<Literal> = None;
    let mut freshness = Freshness::Regular;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "LiteralTyPb.literal")?;
                let sub = r.read_bytes()?;
                literal = Some(decode_literal_value(sub)?);
            }
            2 => {
                expect_wire_type(wt, 0, "LiteralTyPb.freshness")?;
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                let raw = r.read_varint()? as i32;
                freshness = match raw {
                    0 => Freshness::Regular,
                    1 => Freshness::Fresh,
                    other => {
                        return Err(format!(
                            "invalid protobuf enum discriminant {other} for `FreshnessPb`"
                        ));
                    }
                };
            }
            _ => r.skip_field(wt)?,
        }
    }
    let literal =
        literal.ok_or_else(|| "missing required submessage `LiteralValuePb`".to_string())?;
    Ok((literal, freshness))
}

fn decode_class_ty(bytes: &[u8], depth: usize) -> Result<(WireHead, Box<[RealizedTy]>), String> {
    let mut r = ProtoReader::new(bytes);
    let mut head: Option<WireHead> = None;
    let mut type_args = Vec::new();
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "ClassTyPb.head")?;
                head = Some(decode_nominal_head(r.read_bytes()?)?);
            }
            2 => {
                expect_wire_type(wt, 2, "ClassTyPb.type_args")?;
                type_args.push(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    let head = head.ok_or_else(|| "missing required submessage `NominalHeadPb`".to_string())?;
    Ok((head, type_args.into_boxed_slice()))
}

fn decode_assoc_binding(bytes: &[u8], depth: usize) -> Result<(String, RealizedTy), String> {
    let mut r = ProtoReader::new(bytes);
    let mut name = String::new();
    let mut ty: Option<RealizedTy> = None;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "AssociatedTypeBindingPb.name")?;
                name = r.read_string()?;
            }
            2 => {
                expect_wire_type(wt, 2, "AssociatedTypeBindingPb.ty")?;
                ty = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    let ty = ty.ok_or_else(|| "missing required submessage `RealizedTyPb`".to_string())?;
    Ok((name, ty))
}

#[allow(clippy::type_complexity)]
fn decode_interface_ty(
    bytes: &[u8],
    depth: usize,
) -> Result<(WireHead, Box<[RealizedTy]>, Box<[(String, RealizedTy)]>), String> {
    let mut r = ProtoReader::new(bytes);
    let mut head: Option<WireHead> = None;
    let mut generics = Vec::new();
    let mut assoc = Vec::new();
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "InterfaceTyPb.head")?;
                head = Some(decode_nominal_head(r.read_bytes()?)?);
            }
            2 => {
                expect_wire_type(wt, 2, "InterfaceTyPb.generics")?;
                generics.push(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            3 => {
                expect_wire_type(wt, 2, "InterfaceTyPb.associated_types")?;
                assoc.push(decode_assoc_binding(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    let head = head.ok_or_else(|| "missing required submessage `NominalHeadPb`".to_string())?;
    Ok((head, generics.into_boxed_slice(), assoc.into_boxed_slice()))
}

fn decode_enum_variant_ty(bytes: &[u8]) -> Result<(WireHead, String), String> {
    let mut r = ProtoReader::new(bytes);
    let mut head: Option<WireHead> = None;
    let mut variant = String::new();
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "EnumVariantTyPb.head")?;
                head = Some(decode_nominal_head(r.read_bytes()?)?);
            }
            2 => {
                expect_wire_type(wt, 2, "EnumVariantTyPb.variant")?;
                variant = r.read_string()?;
            }
            _ => r.skip_field(wt)?,
        }
    }
    let head = head.ok_or_else(|| "missing required submessage `NominalHeadPb`".to_string())?;
    Ok((head, variant))
}

fn decode_map_ty(bytes: &[u8], depth: usize) -> Result<(RealizedTy, RealizedTy), String> {
    let mut r = ProtoReader::new(bytes);
    let mut key: Option<RealizedTy> = None;
    let mut value: Option<RealizedTy> = None;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "MapTyPb.key")?;
                key = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            2 => {
                expect_wire_type(wt, 2, "MapTyPb.value")?;
                value = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    let key = key.ok_or_else(|| "missing required submessage `RealizedTyPb` (key)".to_string())?;
    let value =
        value.ok_or_else(|| "missing required submessage `RealizedTyPb` (value)".to_string())?;
    Ok((key, value))
}

fn decode_union_ty(bytes: &[u8], depth: usize) -> Result<Box<[RealizedTy]>, String> {
    let mut r = ProtoReader::new(bytes);
    let mut members = Vec::new();
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "UnionTyPb.members")?;
                members.push(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    Ok(members.into_boxed_slice())
}

fn decode_function_param(bytes: &[u8], depth: usize) -> Result<FunctionParamTy, String> {
    let mut r = ProtoReader::new(bytes);
    let mut name: Option<String> = None;
    let mut ty: Option<RealizedTy> = None;
    let mut mode = FunctionParamMode::Required;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "FunctionParamTyPb.name")?;
                name = Some(r.read_string()?);
            }
            2 => {
                expect_wire_type(wt, 2, "FunctionParamTyPb.ty")?;
                ty = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            3 => {
                expect_wire_type(wt, 0, "FunctionParamTyPb.mode")?;
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                let raw = r.read_varint()? as i32;
                mode = match raw {
                    0 => FunctionParamMode::Required,
                    1 => FunctionParamMode::Optional,
                    other => {
                        return Err(format!(
                            "invalid protobuf enum discriminant {other} for `FunctionParamModePb`"
                        ));
                    }
                };
            }
            _ => r.skip_field(wt)?,
        }
    }
    let ty = ty.ok_or_else(|| "missing required submessage `RealizedTyPb` (param)".to_string())?;
    Ok(FunctionParamTy { name, ty, mode })
}

fn decode_function_ty(
    bytes: &[u8],
    depth: usize,
) -> Result<(Box<[FunctionParamTy]>, RealizedTy, RealizedTy), String> {
    let mut r = ProtoReader::new(bytes);
    let mut params = Vec::new();
    let mut ret: Option<RealizedTy> = None;
    let mut throws: Option<RealizedTy> = None;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "FunctionTyPb.params")?;
                params.push(decode_function_param(r.read_bytes()?, depth + 1)?);
            }
            2 => {
                expect_wire_type(wt, 2, "FunctionTyPb.ret")?;
                ret = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            3 => {
                expect_wire_type(wt, 2, "FunctionTyPb.throws")?;
                throws = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    let ret = ret.ok_or_else(|| "missing required submessage `RealizedTyPb` (ret)".to_string())?;
    let throws =
        throws.ok_or_else(|| "missing required submessage `RealizedTyPb` (throws)".to_string())?;
    Ok((params.into_boxed_slice(), ret, throws))
}

fn decode_future_ty(bytes: &[u8], depth: usize) -> Result<(RealizedTy, RealizedTy), String> {
    let mut r = ProtoReader::new(bytes);
    let mut value: Option<RealizedTy> = None;
    let mut throws: Option<RealizedTy> = None;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "FutureTyPb.value")?;
                value = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            2 => {
                expect_wire_type(wt, 2, "FutureTyPb.throws")?;
                throws = Some(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    let value =
        value.ok_or_else(|| "missing required submessage `RealizedTyPb` (value)".to_string())?;
    let throws =
        throws.ok_or_else(|| "missing required submessage `RealizedTyPb` (throws)".to_string())?;
    Ok((value, throws))
}

fn decode_tuple_ty(bytes: &[u8], depth: usize) -> Result<Box<[RealizedTy]>, String> {
    let mut r = ProtoReader::new(bytes);
    let mut elems = Vec::new();
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "TupleTyPb.elements")?;
                elems.push(decode_realized_ty_depth(r.read_bytes()?, depth + 1)?);
            }
            _ => r.skip_field(wt)?,
        }
    }
    Ok(elems.into_boxed_slice())
}

fn decode_realized_ty_depth(bytes: &[u8], depth: usize) -> Result<RealizedTy, String> {
    check_depth(depth)?;
    let mut r = ProtoReader::new(bytes);
    let mut kind: Option<RealizedTy> = None;
    while !r.is_empty() {
        let (field, wt) = r.read_tag()?;
        match field {
            1 => {
                expect_wire_type(wt, 2, "RealizedTyPb.int_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Int);
            }
            2 => {
                expect_wire_type(wt, 2, "RealizedTyPb.bigint_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Bigint);
            }
            3 => {
                expect_wire_type(wt, 2, "RealizedTyPb.float_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Float);
            }
            4 => {
                expect_wire_type(wt, 2, "RealizedTyPb.string_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::String);
            }
            5 => {
                expect_wire_type(wt, 2, "RealizedTyPb.bool_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Bool);
            }
            6 => {
                expect_wire_type(wt, 2, "RealizedTyPb.null_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Null);
            }
            7 => {
                expect_wire_type(wt, 2, "RealizedTyPb.uint8_array_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Uint8Array);
            }
            9 => {
                expect_wire_type(wt, 2, "RealizedTyPb.literal_ty")?;
                let (lit, freshness) = decode_literal_ty(r.read_bytes()?)?;
                kind = Some(RealizedTy::Literal(lit, freshness));
            }
            10 => {
                expect_wire_type(wt, 2, "RealizedTyPb.class_ty")?;
                let (head, args) = decode_class_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Class(head, args));
            }
            11 => {
                expect_wire_type(wt, 2, "RealizedTyPb.interface_ty")?;
                let (head, generics, assoc) = decode_interface_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Interface(head, generics, assoc));
            }
            12 => {
                expect_wire_type(wt, 2, "RealizedTyPb.enum_ty")?;
                let head = decode_nominal_head(r.read_bytes()?)?;
                kind = Some(RealizedTy::Enum(head));
            }
            13 => {
                expect_wire_type(wt, 2, "RealizedTyPb.enum_variant_ty")?;
                let (head, variant) = decode_enum_variant_ty(r.read_bytes()?)?;
                kind = Some(RealizedTy::EnumVariant(head, variant));
            }
            14 => {
                expect_wire_type(wt, 2, "RealizedTyPb.list_ty")?;
                let elem = decode_realized_ty_depth(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::List(Box::new(elem)));
            }
            15 => {
                expect_wire_type(wt, 2, "RealizedTyPb.map_ty")?;
                let (key, value) = decode_map_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Map {
                    key: Box::new(key),
                    value: Box::new(value),
                });
            }
            16 => {
                expect_wire_type(wt, 2, "RealizedTyPb.union_ty")?;
                let members = decode_union_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Union(members));
            }
            17 => {
                expect_wire_type(wt, 2, "RealizedTyPb.function_ty")?;
                let (params, ret, throws) = decode_function_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Function {
                    params,
                    ret: Box::new(ret),
                    throws: Box::new(throws),
                });
            }
            18 => {
                expect_wire_type(wt, 2, "RealizedTyPb.future_ty")?;
                let (value, throws) = decode_future_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Future(Box::new(value), Box::new(throws)));
            }
            20 => {
                expect_wire_type(wt, 2, "RealizedTyPb.type_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Type);
            }
            21 => {
                expect_wire_type(wt, 2, "RealizedTyPb.resource_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Resource);
            }
            22 => {
                expect_wire_type(wt, 2, "RealizedTyPb.prompt_ast_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::PromptAst);
            }
            25 => {
                expect_wire_type(wt, 2, "RealizedTyPb.type_alias_ty")?;
                let head = decode_nominal_head(r.read_bytes()?)?;
                kind = Some(RealizedTy::TypeAlias(head));
            }
            28 => {
                expect_wire_type(wt, 2, "RealizedTyPb.unknown_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Unknown);
            }
            29 => {
                expect_wire_type(wt, 2, "RealizedTyPb.never_ty")?;
                decode_unit(r.read_bytes()?)?;
                kind = Some(RealizedTy::Never);
            }
            39 => {
                expect_wire_type(wt, 2, "RealizedTyPb.tuple_ty")?;
                let elems = decode_tuple_ty(r.read_bytes()?, depth + 1)?;
                kind = Some(RealizedTy::Tuple(elems));
            }
            _ => r.skip_field(wt)?,
        }
    }
    kind.ok_or_else(|| "missing required oneof `kind` in `RealizedTyPb`".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert_head(h: &baml_type_pb::WireHead) -> WireHead {
        WireHead {
            type_tag: h.type_tag,
            describe_type_id: h.describe_type_id,
            qualified_name: h.qualified_name.clone(),
        }
    }

    fn convert_ty(ty: &baml_type::RealizedTy<baml_type_pb::WireHead>) -> RealizedTy {
        match ty {
            baml_type::RealizedTy::Int => RealizedTy::Int,
            baml_type::RealizedTy::Bigint => RealizedTy::Bigint,
            baml_type::RealizedTy::Float => RealizedTy::Float,
            baml_type::RealizedTy::String => RealizedTy::String,
            baml_type::RealizedTy::Bool => RealizedTy::Bool,
            baml_type::RealizedTy::Null => RealizedTy::Null,
            baml_type::RealizedTy::Uint8Array => RealizedTy::Uint8Array,
            baml_type::RealizedTy::Literal(lit, freshness) => {
                let lit = match lit {
                    baml_type::Literal::Int(v) => Literal::Int(*v),
                    baml_type::Literal::Bigint(v) => Literal::Bigint(v.clone()),
                    baml_type::Literal::Float(s) => Literal::Float(s.clone()),
                    baml_type::Literal::String(s) => Literal::String(s.clone()),
                    baml_type::Literal::Bool(b) => Literal::Bool(*b),
                };
                let freshness = match freshness {
                    baml_type::Freshness::Regular => Freshness::Regular,
                    baml_type::Freshness::Fresh => Freshness::Fresh,
                };
                RealizedTy::Literal(lit, freshness)
            }
            baml_type::RealizedTy::Class(h, args) => {
                RealizedTy::Class(convert_head(h), args.iter().map(convert_ty).collect())
            }
            baml_type::RealizedTy::Interface(h, generics, assoc) => RealizedTy::Interface(
                convert_head(h),
                generics.iter().map(convert_ty).collect(),
                assoc
                    .iter()
                    .map(|(n, t)| (n.to_string(), convert_ty(t)))
                    .collect(),
            ),
            baml_type::RealizedTy::Enum(h) => RealizedTy::Enum(convert_head(h)),
            baml_type::RealizedTy::EnumVariant(h, v) => {
                RealizedTy::EnumVariant(convert_head(h), v.to_string())
            }
            baml_type::RealizedTy::List(e) => RealizedTy::List(Box::new(convert_ty(e))),
            baml_type::RealizedTy::Map { key, value } => RealizedTy::Map {
                key: Box::new(convert_ty(key)),
                value: Box::new(convert_ty(value)),
            },
            baml_type::RealizedTy::Union(ms) => {
                RealizedTy::Union(ms.iter().map(convert_ty).collect())
            }
            baml_type::RealizedTy::Function {
                params,
                ret,
                throws,
            } => RealizedTy::Function {
                params: params
                    .iter()
                    .map(|p| FunctionParamTy {
                        name: p.name.as_ref().map(ToString::to_string),
                        ty: convert_ty(&p.ty),
                        mode: match p.mode {
                            baml_type::FunctionParamMode::Required => FunctionParamMode::Required,
                            baml_type::FunctionParamMode::Optional => FunctionParamMode::Optional,
                        },
                    })
                    .collect(),
                ret: Box::new(convert_ty(ret)),
                throws: Box::new(convert_ty(throws)),
            },
            baml_type::RealizedTy::Future(v, t) => {
                RealizedTy::Future(Box::new(convert_ty(v)), Box::new(convert_ty(t)))
            }
            baml_type::RealizedTy::Type => RealizedTy::Type,
            baml_type::RealizedTy::Resource => RealizedTy::Resource,
            baml_type::RealizedTy::PromptAst => RealizedTy::PromptAst,
            baml_type::RealizedTy::TypeAlias(h) => RealizedTy::TypeAlias(convert_head(h)),
            baml_type::RealizedTy::Unknown => RealizedTy::Unknown,
            baml_type::RealizedTy::Never => RealizedTy::Never,
            baml_type::RealizedTy::Tuple(es) => {
                RealizedTy::Tuple(es.iter().map(convert_ty).collect())
            }
        }
    }

    #[test]
    fn golden_fixtures_byte_for_byte_parity() {
        let fixtures = baml_type_pb::golden_fixtures();
        assert!(fixtures.len() >= 24);
        for (label, pb_ty) in &fixtures {
            let bytes = baml_type_pb::encode_realized_ty(pb_ty);
            let decoded = decode_realized_ty_pb(&bytes)
                .unwrap_or_else(|e| panic!("fixture `{label}` decode error: {e}"));
            let expected = convert_ty(pb_ty);
            assert_eq!(decoded, expected, "fixture `{label}` mismatch");
        }
    }

    #[test]
    fn canonicalize_and_matches_expected_invariants() {
        // Freshness ignored.
        let fresh = RealizedTy::Literal(Literal::String("ok".into()), Freshness::Fresh);
        let reg = RealizedTy::Literal(Literal::String("ok".into()), Freshness::Regular);
        assert_eq!(fresh.canonicalize(), reg);
        assert!(fresh.matches_expected(&reg));

        // Union flattening, dedup, order-independence, and WireHead sort-order immunity.
        let actual_a = RealizedTy::Class(WireHead::new(0x2000, Some(1), "A"), Box::new([]));
        let actual_b = RealizedTy::Class(WireHead::new(0x1000, Some(2), "B"), Box::new([]));
        let expected_a = RealizedTy::Class(WireHead::new(0, Some(1), "A"), Box::new([]));
        let expected_b = RealizedTy::Class(WireHead::new(0, Some(2), "B"), Box::new([]));

        let actual_u = RealizedTy::Union(Box::new([actual_a.clone(), actual_b])).canonicalize();
        let expected_u =
            RealizedTy::Union(Box::new([expected_b.clone(), expected_a.clone()])).canonicalize();
        assert!(actual_u.matches_expected(&expected_u));
        assert!(
            RealizedTy::List(Box::new(actual_u))
                .matches_expected(&RealizedTy::List(Box::new(expected_u)))
        );

        // Container invariance (H8): List(A) != List(A | B).
        assert!(
            !RealizedTy::List(Box::new(actual_a)).matches_expected(&RealizedTy::List(Box::new(
                RealizedTy::Union(Box::new([expected_a, expected_b]))
            )))
        );

        // WireHead matching rules.
        assert!(WireHead::new(100, Some(7), "Foo").matches(&WireHead::new(0, Some(7), "Foo")));
        assert!(!WireHead::new(100, Some(7), "Foo").matches(&WireHead::new(0, Some(8), "Foo")));
        assert!(WireHead::new(0xABCD, None, "").matches(&WireHead::new(0xABCD, None, "")));
        assert!(!WireHead::new(0xABCD, None, "").matches(&WireHead::new(0x1234, None, "")));
        assert!(WireHead::new(0x555, None, "user.Tree").matches(&WireHead::new(0, None, "Tree")));
        assert!(!WireHead::new(0, None, "").matches(&WireHead::new(0, None, "")));

        // Function param names ignored; throws Unknown matches Never.
        let actual_fn = RealizedTy::Function {
            params: Box::new([FunctionParamTy::required(
                Some("x".to_string()),
                RealizedTy::Int,
            )]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        let expected_fn_open = RealizedTy::Function {
            params: Box::new([FunctionParamTy::required(None, RealizedTy::Int)]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Unknown),
        };
        assert!(actual_fn.matches_expected(&expected_fn_open));

        // Rejects empty/corrupt wire bytes cleanly.
        assert!(decode_realized_ty_pb(&[]).is_err());
        assert!(decode_realized_ty_pb(&[0xFF, 0xFF]).is_err());
    }
}
