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
                fn collect_flat(ty: &RealizedTy, out: &mut Vec<RealizedTy>) {
                    match ty {
                        RealizedTy::Union(inner) => {
                            for m in inner {
                                collect_flat(m, out);
                            }
                        }
                        other => {
                            let c = other.canonicalize();
                            if let RealizedTy::Union(inner) = c {
                                out.extend(inner.into_vec());
                            } else {
                                out.push(c);
                            }
                        }
                    }
                }
                let mut raw: Vec<RealizedTy> = Vec::new();
                for m in members {
                    collect_flat(m, &mut raw);
                }
                // Sort raw members deterministically BEFORE deduplication so the
                // representative chosen for each strict-equivalence class (e.g.
                // functions with swapped optional param order) never depends on
                // input order.
                raw.sort();
                let mut flat: Vec<RealizedTy> = Vec::with_capacity(raw.len());
                for m in raw {
                    if !flat.iter().any(|existing| existing.strict_eq(&m)) {
                        flat.push(m);
                    }
                }
                match flat.len() {
                    0 => RealizedTy::Never,
                    1 => flat.pop().unwrap(),
                    _ => RealizedTy::Union(flat.into_boxed_slice()),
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

    /// Strictly transitive structural equivalence between two `RealizedTy`
    /// values (used for order- and grouping-independent union deduplication).
    ///
    /// Identical to [`Self::exact_eq`] except nominal heads compare strictly
    /// (`ha == hb`) rather than falling back to name-only matching across
    /// tagged/tagless heads.
    #[must_use]
    pub fn strict_eq(&self, other: &Self) -> bool {
        let mut memo = CmpMemo::default();
        self.eq_with_head_mode(other, true, &mut memo)
    }

    /// Exact, symmetric structural equivalence between two `RealizedTy` values.
    ///
    /// - Nominal heads are matched symmetrically via [`WireHead::matches`].
    /// - `Literal` freshness is ignored.
    /// - `Function` required parameter names are ignored (matched positionally),
    ///   optional parameters are matched by name independently of declaration
    ///   order, and `Function` / `Future` compare `throws` symmetrically WITHOUT
    ///   the `Unknown` wildcard.
    /// - `Union` members are compared as flattened deduplicated sets using
    ///   order-independent bipartite matching.
    #[must_use]
    pub fn exact_eq(&self, other: &Self) -> bool {
        let mut memo = CmpMemo::default();
        self.eq_with_head_mode(other, false, &mut memo)
    }

    fn eq_with_head_mode(&self, other: &Self, strict_heads: bool, memo: &mut CmpMemo) -> bool {
        if std::ptr::eq(self, other) {
            return true;
        }
        let mode = u8::from(strict_heads);
        let key = (
            std::ptr::from_ref(self) as usize,
            std::ptr::from_ref(other) as usize,
            mode,
        );
        if let Some(&cached) = memo.0.get(&key) {
            return cached;
        }
        let result = self.eq_with_head_mode_uncached(other, strict_heads, memo);
        memo.0.insert(key, result);
        result
    }

    fn eq_with_head_mode_uncached(
        &self,
        other: &Self,
        strict_heads: bool,
        memo: &mut CmpMemo,
    ) -> bool {
        let head_eq = |a: &WireHead, b: &WireHead| -> bool {
            if strict_heads { a == b } else { a.matches(b) }
        };
        if matches!(self, RealizedTy::Union(_)) || matches!(other, RealizedTy::Union(_)) {
            return match_union_sets_eq(self, other, strict_heads, memo);
        }
        match (self, other) {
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
                head_eq(ha, hb)
                    && args_a.len() == args_b.len()
                    && args_a
                        .iter()
                        .zip(args_b.iter())
                        .all(|(a, b)| a.eq_with_head_mode(b, strict_heads, memo))
            }
            (RealizedTy::Interface(ha, ga, aa), RealizedTy::Interface(hb, gb, ab)) => {
                head_eq(ha, hb)
                    && ga.len() == gb.len()
                    && ga
                        .iter()
                        .zip(gb.iter())
                        .all(|(a, b)| a.eq_with_head_mode(b, strict_heads, memo))
                    && bipartite_perfect_match(aa, ab, |(na, ta), (nb, tb)| {
                        na == nb && ta.eq_with_head_mode(tb, strict_heads, memo)
                    })
            }
            (RealizedTy::Enum(ha), RealizedTy::Enum(hb))
            | (RealizedTy::TypeAlias(ha), RealizedTy::TypeAlias(hb)) => head_eq(ha, hb),
            (RealizedTy::EnumVariant(ha, va), RealizedTy::EnumVariant(hb, vb)) => {
                head_eq(ha, hb) && va == vb
            }
            (RealizedTy::List(a), RealizedTy::List(b)) => {
                a.eq_with_head_mode(b, strict_heads, memo)
            }
            (RealizedTy::Map { key: ka, value: va }, RealizedTy::Map { key: kb, value: vb }) => {
                ka.eq_with_head_mode(kb, strict_heads, memo)
                    && va.eq_with_head_mode(vb, strict_heads, memo)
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
                match_function_params(pa, pb, false, strict_heads, memo)
                    && ra.eq_with_head_mode(rb, strict_heads, memo)
                    && ta.eq_with_head_mode(tb, strict_heads, memo)
            }
            (RealizedTy::Future(va, ta), RealizedTy::Future(vb, tb)) => {
                va.eq_with_head_mode(vb, strict_heads, memo)
                    && ta.eq_with_head_mode(tb, strict_heads, memo)
            }
            (RealizedTy::Tuple(ea), RealizedTy::Tuple(eb)) => {
                ea.len() == eb.len()
                    && ea
                        .iter()
                        .zip(eb.iter())
                        .all(|(a, b)| a.eq_with_head_mode(b, strict_heads, memo))
            }
            _ => false,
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
        let mut memo = CmpMemo::default();
        self.matches_expected_memo(expected, &mut memo)
    }

    fn matches_expected_memo(&self, expected: &Self, memo: &mut CmpMemo) -> bool {
        if std::ptr::eq(self, expected) {
            return true;
        }
        let key = (
            std::ptr::from_ref(self) as usize,
            std::ptr::from_ref(expected) as usize,
            2u8,
        );
        if let Some(&cached) = memo.0.get(&key) {
            return cached;
        }
        let result = self.matches_expected_uncached(expected, memo);
        memo.0.insert(key, result);
        result
    }

    fn matches_expected_uncached(&self, expected: &Self, memo: &mut CmpMemo) -> bool {
        if matches!(self, RealizedTy::Union(_)) || matches!(expected, RealizedTy::Union(_)) {
            return match_union_sets(self, expected, memo);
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
                        .all(|(a, b)| a.matches_expected_memo(b, memo))
            }
            (RealizedTy::Interface(ha, ga, aa), RealizedTy::Interface(hb, gb, ab)) => {
                ha.matches(hb)
                    && ga.len() == gb.len()
                    && ga
                        .iter()
                        .zip(gb.iter())
                        .all(|(a, b)| a.matches_expected_memo(b, memo))
                    && bipartite_perfect_match(aa, ab, |(na, ta), (nb, tb)| {
                        na == nb && ta.matches_expected_memo(tb, memo)
                    })
            }
            (RealizedTy::Enum(ha), RealizedTy::Enum(hb))
            | (RealizedTy::TypeAlias(ha), RealizedTy::TypeAlias(hb)) => ha.matches(hb),
            (RealizedTy::EnumVariant(ha, va), RealizedTy::EnumVariant(hb, vb)) => {
                ha.matches(hb) && va == vb
            }
            (RealizedTy::List(a), RealizedTy::List(b)) => a.matches_expected_memo(b, memo),
            (RealizedTy::Map { key: ka, value: va }, RealizedTy::Map { key: kb, value: vb }) => {
                ka.matches_expected_memo(kb, memo) && va.matches_expected_memo(vb, memo)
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
                match_function_params(pa, pb, true, false, memo)
                    && ra.matches_expected_memo(rb, memo)
                    && (matches!(tb.as_ref(), RealizedTy::Unknown)
                        || ta.matches_expected_memo(tb, memo))
            }
            (RealizedTy::Future(va, ta), RealizedTy::Future(vb, tb)) => {
                va.matches_expected_memo(vb, memo)
                    && (matches!(tb.as_ref(), RealizedTy::Unknown)
                        || ta.matches_expected_memo(tb, memo))
            }
            (RealizedTy::Tuple(ea), RealizedTy::Tuple(eb)) => {
                ea.len() == eb.len()
                    && ea
                        .iter()
                        .zip(eb.iter())
                        .all(|(a, b)| a.matches_expected_memo(b, memo))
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
            | RealizedTy::Literal(_, _) => true,
            RealizedTy::TypeAlias(head) => head.qualified_name == "baml.json.json",
            RealizedTy::List(elem) => elem.inhabits_json(),
            RealizedTy::Map { key, value } => is_string_key_ty(key) && value.inhabits_json(),
            RealizedTy::Union(members) => {
                !members.is_empty() && members.iter().all(Self::inhabits_json)
            }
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

/// Per-comparison memoization table caching `(lhs_ptr, rhs_ptr, mode) -> bool`
/// so two-pass union matching and collapse never re-evaluate any pair twice.
#[derive(Default)]
struct CmpMemo(std::collections::HashMap<(usize, usize, u8), bool>);

/// Compare function parameters: required parameters are matched positionally
/// (ignoring their names), while optional parameters are matched by name
/// independently of declaration order. When `directional` is true, an expected
/// optional parameter with `name: None` acts as a host-erased name wildcard and
/// parameter types use `matches_expected`; otherwise exact symmetric equality
/// is used.
fn match_function_params(
    pa: &[FunctionParamTy],
    pb: &[FunctionParamTy],
    directional: bool,
    strict_heads: bool,
    memo: &mut CmpMemo,
) -> bool {
    if pa.len() != pb.len() {
        return false;
    }
    let req_a: Vec<&FunctionParamTy> = pa
        .iter()
        .filter(|p| p.mode == FunctionParamMode::Required)
        .collect();
    let req_b: Vec<&FunctionParamTy> = pb
        .iter()
        .filter(|p| p.mode == FunctionParamMode::Required)
        .collect();
    if req_a.len() != req_b.len() {
        return false;
    }
    let req_ok = req_a.iter().zip(req_b.iter()).all(|(a, b)| {
        if directional {
            a.ty.matches_expected_memo(&b.ty, memo)
        } else {
            a.ty.eq_with_head_mode(&b.ty, strict_heads, memo)
        }
    });
    if !req_ok {
        return false;
    }
    let opt_a: Vec<&FunctionParamTy> = pa
        .iter()
        .filter(|p| p.mode == FunctionParamMode::Optional)
        .collect();
    let opt_b: Vec<&FunctionParamTy> = pb
        .iter()
        .filter(|p| p.mode == FunctionParamMode::Optional)
        .collect();
    bipartite_perfect_match(&opt_a, &opt_b, |a, b| {
        if directional {
            (b.name.is_none() || a.name == b.name) && a.ty.matches_expected_memo(&b.ty, memo)
        } else {
            a.name == b.name && a.ty.eq_with_head_mode(&b.ty, strict_heads, memo)
        }
    })
}

fn is_string_key_ty(ty: &RealizedTy) -> bool {
    match ty {
        RealizedTy::String | RealizedTy::Literal(Literal::String(_), _) => true,
        RealizedTy::Union(members) => !members.is_empty() && members.iter().all(is_string_key_ty),
        _ => false,
    }
}

fn flatten_union_members<'a>(
    ty: &'a RealizedTy,
    out: &mut Vec<&'a RealizedTy>,
    memo: &mut CmpMemo,
) {
    match ty {
        RealizedTy::Union(members) => {
            for m in members {
                flatten_union_members(m, out, memo);
            }
        }
        other => {
            if !out
                .iter()
                .any(|existing| existing.eq_with_head_mode(other, true, memo))
            {
                out.push(other);
            }
        }
    }
}

/// Returns whether a 1:1 matching exists between `left` and `right` under
/// `can_match` using Kuhn's bipartite augmenting-path algorithm.
fn bipartite_perfect_match<L, R, F>(left: &[L], right: &[R], mut can_match: F) -> bool
where
    F: FnMut(&L, &R) -> bool,
{
    fn augment(
        u: usize,
        adj: &[Vec<usize>],
        visited: &mut [bool],
        match_right: &mut [Option<usize>],
    ) -> bool {
        for &v in &adj[u] {
            if !visited[v] {
                visited[v] = true;
                if match_right[v].is_none_or(|prev| augment(prev, adj, visited, match_right)) {
                    match_right[v] = Some(u);
                    return true;
                }
            }
        }
        false
    }

    let n = left.len();
    if n != right.len() {
        return false;
    }
    if n == 0 {
        return true;
    }
    let mut adj: Vec<Vec<usize>> = Vec::with_capacity(n);
    for l in left {
        let mut row = Vec::new();
        for (v, r) in right.iter().enumerate() {
            if can_match(l, r) {
                row.push(v);
            }
        }
        if row.is_empty() {
            return false;
        }
        adj.push(row);
    }
    let mut match_right: Vec<Option<usize>> = vec![None; n];
    for u in 0..n {
        let mut visited = vec![false; n];
        if !augment(u, &adj, &mut visited, &mut match_right) {
            return false;
        }
    }
    true
}

fn head_specificity(ty: &RealizedTy) -> usize {
    fn head_score(h: &WireHead) -> usize {
        usize::from(h.type_tag != 0) * 2 + usize::from(h.describe_type_id.is_some())
    }
    match ty {
        RealizedTy::Class(h, args) => {
            head_score(h) + args.iter().map(head_specificity).sum::<usize>()
        }
        RealizedTy::Interface(h, gens, assoc) => {
            head_score(h)
                + gens.iter().map(head_specificity).sum::<usize>()
                + assoc
                    .iter()
                    .map(|(_, t)| head_specificity(t))
                    .sum::<usize>()
        }
        RealizedTy::Enum(h) | RealizedTy::EnumVariant(h, _) | RealizedTy::TypeAlias(h) => {
            head_score(h)
        }
        RealizedTy::List(e) => head_specificity(e),
        RealizedTy::Map { key, value } => head_specificity(key) + head_specificity(value),
        RealizedTy::Union(ms) | RealizedTy::Tuple(ms) => ms.iter().map(head_specificity).sum(),
        RealizedTy::Function {
            params,
            ret,
            throws,
        } => {
            params
                .iter()
                .map(|p| head_specificity(&p.ty))
                .sum::<usize>()
                + head_specificity(ret)
                + head_specificity(throws)
        }
        RealizedTy::Future(v, t) => head_specificity(v) + head_specificity(t),
        _ => 0,
    }
}

/// During loose (host-vs-runtime) comparison, drops a less-specific member when
/// it unambiguously matches a unique more-specific member in the same union
/// (e.g. `Class(id=1, "Foo") | Class("Foo")` compares equal to `Class(id=1, "Foo")`),
/// while keeping ambiguous tagless heads that collide with multiple conflicting
/// concrete heads.
fn collapse_redundant_for_loose_cmp(members: &mut Vec<&RealizedTy>, memo: &mut CmpMemo) {
    if members.len() <= 1 {
        return;
    }
    let specs: Vec<usize> = members.iter().map(|m| head_specificity(m)).collect();
    let mut keep = vec![true; members.len()];
    for i in 0..members.len() {
        let mut more_specific_matches = 0;
        for j in 0..members.len() {
            if j != i
                && specs[j] > specs[i]
                && members[j].eq_with_head_mode(members[i], false, memo)
            {
                more_specific_matches += 1;
            }
        }
        keep[i] = more_specific_matches != 1;
    }
    let mut idx = 0;
    members.retain(|_| {
        let k = keep[idx];
        idx += 1;
        k
    });
}

fn match_union_sets_eq(
    lhs: &RealizedTy,
    rhs: &RealizedTy,
    strict_heads: bool,
    memo: &mut CmpMemo,
) -> bool {
    let mut a_members = Vec::new();
    let mut b_members = Vec::new();
    flatten_union_members(lhs, &mut a_members, memo);
    flatten_union_members(rhs, &mut b_members, memo);
    if bipartite_perfect_match(&a_members, &b_members, |a, b| {
        a.eq_with_head_mode(b, strict_heads, memo)
    }) {
        return true;
    }
    if strict_heads {
        return false;
    }
    let (orig_a, orig_b) = (a_members.len(), b_members.len());
    collapse_redundant_for_loose_cmp(&mut a_members, memo);
    collapse_redundant_for_loose_cmp(&mut b_members, memo);
    if a_members.len() == orig_a && b_members.len() == orig_b {
        return false;
    }
    bipartite_perfect_match(&a_members, &b_members, |a, b| {
        a.eq_with_head_mode(b, false, memo)
    })
}

fn match_union_sets(actual: &RealizedTy, expected: &RealizedTy, memo: &mut CmpMemo) -> bool {
    let mut a_members = Vec::new();
    let mut b_members = Vec::new();
    flatten_union_members(actual, &mut a_members, memo);
    flatten_union_members(expected, &mut b_members, memo);
    if bipartite_perfect_match(&a_members, &b_members, |a, b| {
        a.matches_expected_memo(b, memo)
    }) {
        return true;
    }
    let (orig_a, orig_b) = (a_members.len(), b_members.len());
    collapse_redundant_for_loose_cmp(&mut a_members, memo);
    collapse_redundant_for_loose_cmp(&mut b_members, memo);
    if a_members.len() == orig_a && b_members.len() == orig_b {
        return false;
    }
    bipartite_perfect_match(&a_members, &b_members, |a, b| {
        a.matches_expected_memo(b, memo)
    })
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
            RealizedTy::List(elem) => {
                if matches!(elem.as_ref(), RealizedTy::Union(_)) {
                    write!(f, "({elem})[]")
                } else {
                    write!(f, "{elem}[]")
                }
            }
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
                    match (&p.name, p.mode) {
                        (Some(name), FunctionParamMode::Optional) => {
                            write!(f, "{name}?: {}", p.ty)?;
                        }
                        (Some(name), FunctionParamMode::Required) => {
                            write!(f, "{name}: {}", p.ty)?;
                        }
                        (None, _) => {
                            write!(f, "{}", p.ty)?;
                        }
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
    let mut raw = RawRealizedTy::default();
    raw.merge_from(bytes, 0)?;
    raw.finish()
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
        const MAX_PROTO_FIELD_NUM: u32 = (1 << 29) - 1; // 536_870_911
        let tag = self.read_varint()?;
        let field_num = u32::try_from(tag >> 3)
            .map_err(|_| format!("protobuf field number overflow: {tag}"))?;
        if field_num == 0 || field_num > MAX_PROTO_FIELD_NUM {
            return Err(format!("invalid protobuf field number {field_num}"));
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

#[derive(Default)]
struct RawNominalHead {
    type_tag: u64,
    describe_type_id: Option<u32>,
    qualified_name: String,
}

impl RawNominalHead {
    fn merge_from(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 0, "NominalHeadPb.type_tag")?;
                    self.type_tag = r.read_varint()?;
                }
                2 => {
                    expect_wire_type(wt, 0, "NominalHeadPb.describe_type_id")?;
                    let v = r.read_varint()?;
                    let id = u32::try_from(v)
                        .map_err(|_| format!("NominalHeadPb.describe_type_id overflow: {v}"))?;
                    self.describe_type_id = Some(id);
                }
                3 => {
                    expect_wire_type(wt, 2, "NominalHeadPb.qualified_name")?;
                    self.qualified_name = r.read_string()?;
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> WireHead {
        WireHead {
            type_tag: self.type_tag,
            describe_type_id: self.describe_type_id,
            qualified_name: self.qualified_name,
        }
    }
}

#[derive(Default)]
struct RawBigInt {
    negative: bool,
    magnitude_le: Vec<u8>,
}

impl RawBigInt {
    fn merge_from(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 0, "BigIntPb.negative")?;
                    self.negative = r.read_varint()? != 0;
                }
                2 => {
                    expect_wire_type(wt, 2, "BigIntPb.magnitude_le")?;
                    self.magnitude_le = r.read_bytes()?.to_vec();
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> BigInt {
        let sign = if self.negative {
            Sign::Minus
        } else {
            Sign::Plus
        };
        BigInt::from_bytes_le(sign, &self.magnitude_le)
    }
}

enum RawLiteralValueKind {
    Int(i64),
    Bigint(RawBigInt),
    Float(String),
    String(String),
    Bool(bool),
}

#[derive(Default)]
struct RawLiteralValue {
    value: Option<RawLiteralValueKind>,
}

impl RawLiteralValue {
    fn merge_from(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 0, "LiteralValuePb.int_val")?;
                    #[allow(clippy::cast_possible_wrap)]
                    let v = r.read_varint()? as i64;
                    self.value = Some(RawLiteralValueKind::Int(v));
                }
                2 => {
                    expect_wire_type(wt, 2, "LiteralValuePb.bigint_val")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.value, Some(RawLiteralValueKind::Bigint(_))) {
                        self.value = Some(RawLiteralValueKind::Bigint(RawBigInt::default()));
                    }
                    if let Some(RawLiteralValueKind::Bigint(bi)) = &mut self.value {
                        bi.merge_from(sub)?;
                    }
                }
                3 => {
                    expect_wire_type(wt, 2, "LiteralValuePb.float_val")?;
                    self.value = Some(RawLiteralValueKind::Float(r.read_string()?));
                }
                4 => {
                    expect_wire_type(wt, 2, "LiteralValuePb.string_val")?;
                    self.value = Some(RawLiteralValueKind::String(r.read_string()?));
                }
                5 => {
                    expect_wire_type(wt, 0, "LiteralValuePb.bool_val")?;
                    self.value = Some(RawLiteralValueKind::Bool(r.read_varint()? != 0));
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<Literal, String> {
        match self.value {
            Some(RawLiteralValueKind::Int(v)) => Ok(Literal::Int(v)),
            Some(RawLiteralValueKind::Bigint(bi)) => Ok(Literal::Bigint(bi.finish())),
            Some(RawLiteralValueKind::Float(s)) => Ok(Literal::Float(s)),
            Some(RawLiteralValueKind::String(s)) => Ok(Literal::String(s)),
            Some(RawLiteralValueKind::Bool(b)) => Ok(Literal::Bool(b)),
            None => Err("missing required oneof `value` in `LiteralValuePb`".to_string()),
        }
    }
}

#[derive(Default)]
struct RawLiteralTy {
    literal: Option<RawLiteralValue>,
    freshness: i32,
}

impl RawLiteralTy {
    fn merge_from(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "LiteralTyPb.literal")?;
                    self.literal
                        .get_or_insert_with(RawLiteralValue::default)
                        .merge_from(r.read_bytes()?)?;
                }
                2 => {
                    expect_wire_type(wt, 0, "LiteralTyPb.freshness")?;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                    {
                        self.freshness = r.read_varint()? as i32;
                    }
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(Literal, Freshness), String> {
        let literal = self
            .literal
            .ok_or_else(|| "missing required submessage `LiteralValuePb`".to_string())?
            .finish()?;
        let freshness = match self.freshness {
            0 => Freshness::Regular,
            1 => Freshness::Fresh,
            other => {
                return Err(format!(
                    "invalid protobuf enum discriminant {other} for `FreshnessPb`"
                ));
            }
        };
        Ok((literal, freshness))
    }
}

#[derive(Default)]
struct RawClassTy {
    head: Option<RawNominalHead>,
    type_args: Vec<RawRealizedTy>,
}

impl RawClassTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "ClassTyPb.head")?;
                    self.head
                        .get_or_insert_with(RawNominalHead::default)
                        .merge_from(r.read_bytes()?)?;
                }
                2 => {
                    expect_wire_type(wt, 2, "ClassTyPb.type_args")?;
                    let mut arg = RawRealizedTy::default();
                    arg.merge_from(r.read_bytes()?, depth + 1)?;
                    self.type_args.push(arg);
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(WireHead, Box<[RealizedTy]>), String> {
        let head = self
            .head
            .ok_or_else(|| "missing required submessage `NominalHeadPb`".to_string())?
            .finish();
        let type_args: Result<Vec<_>, _> = self
            .type_args
            .into_iter()
            .map(RawRealizedTy::finish)
            .collect();
        Ok((head, type_args?.into_boxed_slice()))
    }
}

#[derive(Default)]
struct RawAssocBinding {
    name: String,
    ty: Option<RawRealizedTy>,
}

impl RawAssocBinding {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "AssociatedTypeBindingPb.name")?;
                    self.name = r.read_string()?;
                }
                2 => {
                    expect_wire_type(wt, 2, "AssociatedTypeBindingPb.ty")?;
                    self.ty
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(String, RealizedTy), String> {
        let ty = self
            .ty
            .ok_or_else(|| "missing required submessage `RealizedTyPb`".to_string())?
            .finish()?;
        Ok((self.name, ty))
    }
}

#[derive(Default)]
struct RawInterfaceTy {
    head: Option<RawNominalHead>,
    generics: Vec<RawRealizedTy>,
    associated_types: Vec<RawAssocBinding>,
}

impl RawInterfaceTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "InterfaceTyPb.head")?;
                    self.head
                        .get_or_insert_with(RawNominalHead::default)
                        .merge_from(r.read_bytes()?)?;
                }
                2 => {
                    expect_wire_type(wt, 2, "InterfaceTyPb.generics")?;
                    let mut g = RawRealizedTy::default();
                    g.merge_from(r.read_bytes()?, depth + 1)?;
                    self.generics.push(g);
                }
                3 => {
                    expect_wire_type(wt, 2, "InterfaceTyPb.associated_types")?;
                    let mut binding = RawAssocBinding::default();
                    binding.merge_from(r.read_bytes()?, depth + 1)?;
                    self.associated_types.push(binding);
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn finish(self) -> Result<(WireHead, Box<[RealizedTy]>, Box<[(String, RealizedTy)]>), String> {
        let head = self
            .head
            .ok_or_else(|| "missing required submessage `NominalHeadPb`".to_string())?
            .finish();
        let generics: Result<Vec<_>, _> = self
            .generics
            .into_iter()
            .map(RawRealizedTy::finish)
            .collect();
        let assoc: Result<Vec<_>, _> = self
            .associated_types
            .into_iter()
            .map(RawAssocBinding::finish)
            .collect();
        Ok((
            head,
            generics?.into_boxed_slice(),
            assoc?.into_boxed_slice(),
        ))
    }
}

#[derive(Default)]
struct RawEnumVariantTy {
    head: Option<RawNominalHead>,
    variant: String,
}

impl RawEnumVariantTy {
    fn merge_from(&mut self, bytes: &[u8]) -> Result<(), String> {
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "EnumVariantTyPb.head")?;
                    self.head
                        .get_or_insert_with(RawNominalHead::default)
                        .merge_from(r.read_bytes()?)?;
                }
                2 => {
                    expect_wire_type(wt, 2, "EnumVariantTyPb.variant")?;
                    self.variant = r.read_string()?;
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(WireHead, String), String> {
        let head = self
            .head
            .ok_or_else(|| "missing required submessage `NominalHeadPb`".to_string())?
            .finish();
        Ok((head, self.variant))
    }
}

#[derive(Default)]
struct RawMapTy {
    key: Option<RawRealizedTy>,
    value: Option<RawRealizedTy>,
}

impl RawMapTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "MapTyPb.key")?;
                    self.key
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                2 => {
                    expect_wire_type(wt, 2, "MapTyPb.value")?;
                    self.value
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(RealizedTy, RealizedTy), String> {
        let key = self
            .key
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (key)".to_string())?
            .finish()?;
        let value = self
            .value
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (value)".to_string())?
            .finish()?;
        Ok((key, value))
    }
}

#[derive(Default)]
struct RawUnionTy {
    members: Vec<RawRealizedTy>,
}

impl RawUnionTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "UnionTyPb.members")?;
                    let mut member = RawRealizedTy::default();
                    member.merge_from(r.read_bytes()?, depth + 1)?;
                    self.members.push(member);
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<Box<[RealizedTy]>, String> {
        let members: Result<Vec<_>, _> = self
            .members
            .into_iter()
            .map(RawRealizedTy::finish)
            .collect();
        Ok(members?.into_boxed_slice())
    }
}

#[derive(Default)]
struct RawFunctionParam {
    name: Option<String>,
    ty: Option<RawRealizedTy>,
    mode: i32,
}

impl RawFunctionParam {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "FunctionParamTyPb.name")?;
                    self.name = Some(r.read_string()?);
                }
                2 => {
                    expect_wire_type(wt, 2, "FunctionParamTyPb.ty")?;
                    self.ty
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                3 => {
                    expect_wire_type(wt, 0, "FunctionParamTyPb.mode")?;
                    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                    {
                        self.mode = r.read_varint()? as i32;
                    }
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<FunctionParamTy, String> {
        let ty = self
            .ty
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (param)".to_string())?
            .finish()?;
        let mode = match self.mode {
            0 => FunctionParamMode::Required,
            1 => FunctionParamMode::Optional,
            other => {
                return Err(format!(
                    "invalid protobuf enum discriminant {other} for `FunctionParamModePb`"
                ));
            }
        };
        Ok(FunctionParamTy {
            name: self.name,
            ty,
            mode,
        })
    }
}

#[derive(Default)]
struct RawFunctionTy {
    params: Vec<RawFunctionParam>,
    ret: Option<RawRealizedTy>,
    throws: Option<RawRealizedTy>,
}

impl RawFunctionTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "FunctionTyPb.params")?;
                    let mut param = RawFunctionParam::default();
                    param.merge_from(r.read_bytes()?, depth + 1)?;
                    self.params.push(param);
                }
                2 => {
                    expect_wire_type(wt, 2, "FunctionTyPb.ret")?;
                    self.ret
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                3 => {
                    expect_wire_type(wt, 2, "FunctionTyPb.throws")?;
                    self.throws
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(Box<[FunctionParamTy]>, RealizedTy, RealizedTy), String> {
        let params: Result<Vec<_>, _> = self
            .params
            .into_iter()
            .map(RawFunctionParam::finish)
            .collect();
        let ret = self
            .ret
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (ret)".to_string())?
            .finish()?;
        let throws = self
            .throws
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (throws)".to_string())?
            .finish()?;
        Ok((params?.into_boxed_slice(), ret, throws))
    }
}

#[derive(Default)]
struct RawFutureTy {
    value: Option<RawRealizedTy>,
    throws: Option<RawRealizedTy>,
}

impl RawFutureTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "FutureTyPb.value")?;
                    self.value
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                2 => {
                    expect_wire_type(wt, 2, "FutureTyPb.throws")?;
                    self.throws
                        .get_or_insert_with(RawRealizedTy::default)
                        .merge_from(r.read_bytes()?, depth + 1)?;
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<(RealizedTy, RealizedTy), String> {
        let value = self
            .value
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (value)".to_string())?
            .finish()?;
        let throws = self
            .throws
            .ok_or_else(|| "missing required submessage `RealizedTyPb` (throws)".to_string())?
            .finish()?;
        Ok((value, throws))
    }
}

#[derive(Default)]
struct RawTupleTy {
    elements: Vec<RawRealizedTy>,
}

impl RawTupleTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "TupleTyPb.elements")?;
                    let mut elem = RawRealizedTy::default();
                    elem.merge_from(r.read_bytes()?, depth + 1)?;
                    self.elements.push(elem);
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<Box<[RealizedTy]>, String> {
        let elems: Result<Vec<_>, _> = self
            .elements
            .into_iter()
            .map(RawRealizedTy::finish)
            .collect();
        Ok(elems?.into_boxed_slice())
    }
}

enum RawRealizedTyKind {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Literal(RawLiteralTy),
    Class(RawClassTy),
    Interface(Box<RawInterfaceTy>),
    Enum(RawNominalHead),
    EnumVariant(RawEnumVariantTy),
    List(Box<RawRealizedTy>),
    Map(Box<RawMapTy>),
    Union(RawUnionTy),
    Function(Box<RawFunctionTy>),
    Future(Box<RawFutureTy>),
    Type,
    Resource,
    PromptAst,
    TypeAlias(RawNominalHead),
    Unknown,
    Never,
    Tuple(RawTupleTy),
}

#[derive(Default)]
struct RawRealizedTy {
    kind: Option<RawRealizedTyKind>,
}

impl RawRealizedTy {
    fn merge_from(&mut self, bytes: &[u8], depth: usize) -> Result<(), String> {
        check_depth(depth)?;
        let mut r = ProtoReader::new(bytes);
        while !r.is_empty() {
            let (field, wt) = r.read_tag()?;
            match field {
                1 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.int_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Int);
                }
                2 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.bigint_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Bigint);
                }
                3 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.float_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Float);
                }
                4 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.string_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::String);
                }
                5 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.bool_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Bool);
                }
                6 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.null_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Null);
                }
                7 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.uint8_array_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Uint8Array);
                }
                9 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.literal_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Literal(_))) {
                        self.kind = Some(RawRealizedTyKind::Literal(RawLiteralTy::default()));
                    }
                    if let Some(RawRealizedTyKind::Literal(v)) = &mut self.kind {
                        v.merge_from(sub)?;
                    }
                }
                10 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.class_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Class(_))) {
                        self.kind = Some(RawRealizedTyKind::Class(RawClassTy::default()));
                    }
                    if let Some(RawRealizedTyKind::Class(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                11 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.interface_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Interface(_))) {
                        self.kind = Some(RawRealizedTyKind::Interface(Box::default()));
                    }
                    if let Some(RawRealizedTyKind::Interface(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                12 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.enum_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Enum(_))) {
                        self.kind = Some(RawRealizedTyKind::Enum(RawNominalHead::default()));
                    }
                    if let Some(RawRealizedTyKind::Enum(v)) = &mut self.kind {
                        v.merge_from(sub)?;
                    }
                }
                13 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.enum_variant_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::EnumVariant(_))) {
                        self.kind =
                            Some(RawRealizedTyKind::EnumVariant(RawEnumVariantTy::default()));
                    }
                    if let Some(RawRealizedTyKind::EnumVariant(v)) = &mut self.kind {
                        v.merge_from(sub)?;
                    }
                }
                14 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.list_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::List(_))) {
                        self.kind = Some(RawRealizedTyKind::List(Box::default()));
                    }
                    if let Some(RawRealizedTyKind::List(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                15 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.map_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Map(_))) {
                        self.kind = Some(RawRealizedTyKind::Map(Box::default()));
                    }
                    if let Some(RawRealizedTyKind::Map(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                16 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.union_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Union(_))) {
                        self.kind = Some(RawRealizedTyKind::Union(RawUnionTy::default()));
                    }
                    if let Some(RawRealizedTyKind::Union(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                17 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.function_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Function(_))) {
                        self.kind = Some(RawRealizedTyKind::Function(Box::default()));
                    }
                    if let Some(RawRealizedTyKind::Function(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                18 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.future_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Future(_))) {
                        self.kind = Some(RawRealizedTyKind::Future(Box::default()));
                    }
                    if let Some(RawRealizedTyKind::Future(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                20 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.type_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Type);
                }
                21 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.resource_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Resource);
                }
                22 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.prompt_ast_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::PromptAst);
                }
                25 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.type_alias_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::TypeAlias(_))) {
                        self.kind = Some(RawRealizedTyKind::TypeAlias(RawNominalHead::default()));
                    }
                    if let Some(RawRealizedTyKind::TypeAlias(v)) = &mut self.kind {
                        v.merge_from(sub)?;
                    }
                }
                28 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.unknown_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Unknown);
                }
                29 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.never_ty")?;
                    decode_unit(r.read_bytes()?)?;
                    self.kind = Some(RawRealizedTyKind::Never);
                }
                39 => {
                    expect_wire_type(wt, 2, "RealizedTyPb.tuple_ty")?;
                    let sub = r.read_bytes()?;
                    if !matches!(self.kind, Some(RawRealizedTyKind::Tuple(_))) {
                        self.kind = Some(RawRealizedTyKind::Tuple(RawTupleTy::default()));
                    }
                    if let Some(RawRealizedTyKind::Tuple(v)) = &mut self.kind {
                        v.merge_from(sub, depth + 1)?;
                    }
                }
                _ => r.skip_field(wt)?,
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<RealizedTy, String> {
        match self.kind {
            Some(RawRealizedTyKind::Int) => Ok(RealizedTy::Int),
            Some(RawRealizedTyKind::Bigint) => Ok(RealizedTy::Bigint),
            Some(RawRealizedTyKind::Float) => Ok(RealizedTy::Float),
            Some(RawRealizedTyKind::String) => Ok(RealizedTy::String),
            Some(RawRealizedTyKind::Bool) => Ok(RealizedTy::Bool),
            Some(RawRealizedTyKind::Null) => Ok(RealizedTy::Null),
            Some(RawRealizedTyKind::Uint8Array) => Ok(RealizedTy::Uint8Array),
            Some(RawRealizedTyKind::Literal(v)) => {
                let (lit, freshness) = v.finish()?;
                Ok(RealizedTy::Literal(lit, freshness))
            }
            Some(RawRealizedTyKind::Class(v)) => {
                let (head, args) = v.finish()?;
                Ok(RealizedTy::Class(head, args))
            }
            Some(RawRealizedTyKind::Interface(v)) => {
                let (head, generics, assoc) = v.finish()?;
                Ok(RealizedTy::Interface(head, generics, assoc))
            }
            Some(RawRealizedTyKind::Enum(v)) => Ok(RealizedTy::Enum(v.finish())),
            Some(RawRealizedTyKind::EnumVariant(v)) => {
                let (head, variant) = v.finish()?;
                Ok(RealizedTy::EnumVariant(head, variant))
            }
            Some(RawRealizedTyKind::List(v)) => Ok(RealizedTy::List(Box::new(v.finish()?))),
            Some(RawRealizedTyKind::Map(v)) => {
                let (key, value) = v.finish()?;
                Ok(RealizedTy::Map {
                    key: Box::new(key),
                    value: Box::new(value),
                })
            }
            Some(RawRealizedTyKind::Union(v)) => Ok(RealizedTy::Union(v.finish()?)),
            Some(RawRealizedTyKind::Function(v)) => {
                let (params, ret, throws) = v.finish()?;
                Ok(RealizedTy::Function {
                    params,
                    ret: Box::new(ret),
                    throws: Box::new(throws),
                })
            }
            Some(RawRealizedTyKind::Future(v)) => {
                let (value, throws) = v.finish()?;
                Ok(RealizedTy::Future(Box::new(value), Box::new(throws)))
            }
            Some(RawRealizedTyKind::Type) => Ok(RealizedTy::Type),
            Some(RawRealizedTyKind::Resource) => Ok(RealizedTy::Resource),
            Some(RawRealizedTyKind::PromptAst) => Ok(RealizedTy::PromptAst),
            Some(RawRealizedTyKind::TypeAlias(v)) => Ok(RealizedTy::TypeAlias(v.finish())),
            Some(RawRealizedTyKind::Unknown) => Ok(RealizedTy::Unknown),
            Some(RawRealizedTyKind::Never) => Ok(RealizedTy::Never),
            Some(RawRealizedTyKind::Tuple(v)) => Ok(RealizedTy::Tuple(v.finish()?)),
            None => Err("missing required oneof `kind` in `RealizedTyPb`".to_string()),
        }
    }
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

    #[test]
    fn union_dedup_is_symmetric_and_bipartite_matching_is_order_independent() {
        let f_int_never =
            RealizedTy::Future(Box::new(RealizedTy::Int), Box::new(RealizedTy::Never));
        let f_int_string =
            RealizedTy::Future(Box::new(RealizedTy::Int), Box::new(RealizedTy::String));
        let f_int_unknown =
            RealizedTy::Future(Box::new(RealizedTy::Int), Box::new(RealizedTy::Unknown));

        // Exact equivalence must NOT treat `throws: Unknown` as a wildcard.
        assert!(!f_int_never.exact_eq(&f_int_unknown));
        assert!(!f_int_unknown.exact_eq(&f_int_never));
        assert!(f_int_never.exact_eq(&f_int_never));
        assert!(f_int_unknown.exact_eq(&f_int_unknown));

        // Union dedup symmetry: expected member order must not collapse
        // `Future<int, never> | Future<int, unknown>` into a single member.
        let actual_str_never =
            RealizedTy::Union(Box::new([f_int_string.clone(), f_int_never.clone()]));
        let actual_never_str =
            RealizedTy::Union(Box::new([f_int_never.clone(), f_int_string.clone()]));
        let expected_unk_never =
            RealizedTy::Union(Box::new([f_int_unknown.clone(), f_int_never.clone()]));
        let expected_never_unk = RealizedTy::Union(Box::new([f_int_never, f_int_unknown]));

        // All 4 order combinations must match via augmenting-path bipartite matching.
        assert!(actual_str_never.matches_expected(&expected_unk_never));
        assert!(actual_str_never.matches_expected(&expected_never_unk));
        assert!(actual_never_str.matches_expected(&expected_unk_never));
        assert!(actual_never_str.matches_expected(&expected_never_unk));

        // Negative case: two concrete non-never futures cannot match `[unknown, never]`.
        let f_int_bool = RealizedTy::Future(Box::new(RealizedTy::Int), Box::new(RealizedTy::Bool));
        let actual_str_bool = RealizedTy::Union(Box::new([f_int_string, f_int_bool]));
        assert!(!actual_str_bool.matches_expected(&expected_unk_never));
        assert!(!actual_str_bool.matches_expected(&expected_never_unk));

        // Function throws symmetry & bipartite matching too.
        let fn_never = RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::Int),
            throws: Box::new(RealizedTy::Never),
        };
        let fn_string = RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::Int),
            throws: Box::new(RealizedTy::String),
        };
        let fn_unknown = RealizedTy::Function {
            params: Box::new([]),
            ret: Box::new(RealizedTy::Int),
            throws: Box::new(RealizedTy::Unknown),
        };
        assert!(!fn_never.exact_eq(&fn_unknown));
        assert!(!fn_unknown.exact_eq(&fn_never));
        let actual_fns = RealizedTy::Union(Box::new([fn_never.clone(), fn_string]));
        let expected_fns_a = RealizedTy::Union(Box::new([fn_unknown.clone(), fn_never.clone()]));
        let expected_fns_b = RealizedTy::Union(Box::new([fn_never, fn_unknown]));
        assert!(actual_fns.matches_expected(&expected_fns_a));
        assert!(actual_fns.matches_expected(&expected_fns_b));
    }

    #[test]
    fn proto3_repeated_message_merging_and_oneof_replacement() {
        // Two `union_ty` occurrences merge their repeated `members`: [int] + [string].
        let merged_union_bytes: &[u8] = &[
            0x82, 0x01, 0x04, 0x0a, 0x02, 0x0a, 0x00, // union_ty { members: [int] }
            0x82, 0x01, 0x04, 0x0a, 0x02, 0x22, 0x00, // union_ty { members: [string] }
        ];
        assert_eq!(
            decode_realized_ty_pb(merged_union_bytes).unwrap(),
            RealizedTy::Union(Box::new([RealizedTy::Int, RealizedTy::String]))
        );

        // Split `map_ty`: first occurrence has only `key`, second has only `value`.
        // Required-submessage validation runs after merging all occurrences.
        let split_map_bytes: &[u8] = &[
            0x7a, 0x04, 0x0a, 0x02, 0x0a, 0x00, // map_ty { key: int }
            0x7a, 0x04, 0x12, 0x02, 0x22, 0x00, // map_ty { value: string }
        ];
        assert_eq!(
            decode_realized_ty_pb(split_map_bytes).unwrap(),
            RealizedTy::Map {
                key: Box::new(RealizedTy::Int),
                value: Box::new(RealizedTy::String),
            }
        );

        // Different oneof member replaces the previous one.
        let int_then_string: &[u8] = &[
            0x0a, 0x00, // int_ty {}
            0x22, 0x00, // string_ty {}
        ];
        assert_eq!(
            decode_realized_ty_pb(int_then_string).unwrap(),
            RealizedTy::String
        );

        // `union_ty([int])` -> `int_ty` -> `union_ty([string])` replaces rather than
        // preserving the earlier `union_ty([int])`.
        let union_int_union: &[u8] = &[
            0x82, 0x01, 0x04, 0x0a, 0x02, 0x0a, 0x00, // union_ty { members: [int] }
            0x0a, 0x00, // int_ty {}
            0x82, 0x01, 0x04, 0x0a, 0x02, 0x22, 0x00, // union_ty { members: [string] }
        ];
        assert_eq!(
            decode_realized_ty_pb(union_int_union).unwrap(),
            RealizedTy::Union(Box::new([RealizedTy::String]))
        );

        // Nested singular message merging: `enum_ty` (`NominalHeadPb`) split across two
        // occurrences (field 12 = tag 0x62): first sets `type_tag` + `describe_type_id`,
        // second sets `qualified_name`.
        let split_enum_bytes: &[u8] = &[
            // enum_ty { type_tag: 42, describe_type_id: 7 }
            0x62, 0x04, 0x08, 0x2a, 0x10, 0x07, // enum_ty { qualified_name: "Color" }
            0x62, 0x07, 0x1a, 0x05, b'C', b'o', b'l', b'o', b'r',
        ];
        assert_eq!(
            decode_realized_ty_pb(split_enum_bytes).unwrap(),
            RealizedTy::Enum(WireHead::new(42, Some(7), "Color"))
        );

        // Nested `list_ty` (field 14 = tag 0x72) merging an inner split `map_ty`.
        let split_list_map_bytes: &[u8] = &[
            // list_ty { map_ty { key: int } }
            0x72, 0x06, 0x7a, 0x04, 0x0a, 0x02, 0x0a, 0x00,
            // list_ty { map_ty { value: string } }
            0x72, 0x06, 0x7a, 0x04, 0x12, 0x02, 0x22, 0x00,
        ];
        assert_eq!(
            decode_realized_ty_pb(split_list_map_bytes).unwrap(),
            RealizedTy::List(Box::new(RealizedTy::Map {
                key: Box::new(RealizedTy::Int),
                value: Box::new(RealizedTy::String),
            }))
        );

        // Split `LiteralTyPb` (field 9 = tag 0x4a) with split `BigIntPb` inside
        // `LiteralValuePb.bigint_val` (field 2 = tag 0x12).
        let split_bigint_literal_bytes: &[u8] = &[
            // literal_ty { literal { bigint_val { negative: true } }, freshness: Fresh }
            0x4a, 0x08, 0x0a, 0x04, 0x12, 0x02, 0x08, 0x01, 0x10, 0x01,
            // literal_ty { literal { bigint_val { magnitude_le: [0x2a] } } }
            0x4a, 0x07, 0x0a, 0x05, 0x12, 0x03, 0x12, 0x01, 0x2a,
        ];
        assert_eq!(
            decode_realized_ty_pb(split_bigint_literal_bytes).unwrap(),
            RealizedTy::Literal(Literal::Bigint(BigInt::from(-42)), Freshness::Fresh)
        );
    }

    #[test]
    fn canonicalize_empty_union_is_never_and_dedups_by_exact_eq() {
        // Empty union canonicalizes to Never (matching Go and core).
        let empty_union = decode_realized_ty_pb(&[0x82, 0x01, 0x00]).unwrap();
        assert_eq!(empty_union.canonicalize(), RealizedTy::Never);
        assert!(empty_union.canonicalize().exact_eq(&RealizedTy::Never));

        // Two functions differing only in required parameter names deduplicate in canonicalize.
        let fn_a = RealizedTy::Function {
            params: Box::new([FunctionParamTy {
                name: Some("x".to_string()),
                ty: RealizedTy::Int,
                mode: FunctionParamMode::Required,
            }]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        let fn_b = RealizedTy::Function {
            params: Box::new([FunctionParamTy {
                name: Some("y".to_string()),
                ty: RealizedTy::Int,
                mode: FunctionParamMode::Required,
            }]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        let u = RealizedTy::Union(Box::new([fn_a.clone(), fn_b]));
        assert!(u.canonicalize().exact_eq(&fn_a));
        assert!(matches!(u.canonicalize(), RealizedTy::Function { .. }));
    }

    #[test]
    fn function_optional_params_check_names_order_independently() {
        let opt = |name: Option<&str>, ty: RealizedTy| FunctionParamTy {
            name: name.map(str::to_string),
            ty,
            mode: FunctionParamMode::Optional,
        };
        let fn_limit = RealizedTy::Function {
            params: Box::new([opt(Some("limit"), RealizedTy::Int)]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        let fn_offset = RealizedTy::Function {
            params: Box::new([opt(Some("offset"), RealizedTy::Int)]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        let fn_erased = RealizedTy::Function {
            params: Box::new([opt(None, RealizedTy::Int)]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        assert!(!fn_limit.exact_eq(&fn_offset));
        assert!(!fn_limit.matches_expected(&fn_offset));
        // Erased optional name matches directionally only, not symmetrically.
        assert!(!fn_limit.exact_eq(&fn_erased));
        assert!(fn_limit.matches_expected(&fn_erased));
        assert!(!fn_erased.matches_expected(&fn_limit));

        // Optional params with same names in swapped order are equivalent.
        let fn_ab = RealizedTy::Function {
            params: Box::new([
                opt(Some("limit"), RealizedTy::Int),
                opt(Some("label"), RealizedTy::String),
            ]),
            ret: Box::new(RealizedTy::Null),
            throws: Box::new(RealizedTy::Never),
        };
        let fn_ba = RealizedTy::Function {
            params: Box::new([
                opt(Some("label"), RealizedTy::String),
                opt(Some("limit"), RealizedTy::Int),
            ]),
            ret: Box::new(RealizedTy::Null),
            throws: Box::new(RealizedTy::Never),
        };
        assert!(fn_ab.exact_eq(&fn_ba));
        assert!(fn_ba.exact_eq(&fn_ab));
        assert!(fn_ab.matches_expected(&fn_ba));
        assert!(fn_ba.matches_expected(&fn_ab));
    }

    #[test]
    fn list_of_union_display_parenthesizes_and_field_num_limit_enforced() {
        let list_of_union = RealizedTy::List(Box::new(RealizedTy::Union(Box::new([
            RealizedTy::Int,
            RealizedTy::String,
        ]))));
        assert_eq!(list_of_union.to_string(), "(int | string)[]");
        assert_eq!(
            RealizedTy::List(Box::new(RealizedTy::Int)).to_string(),
            "int[]"
        );

        // Field number 536_870_912 (`(536870912 << 3) | 0` = varint `80 80 80 80 10`)
        // exceeds the protobuf upper limit (536_870_911) and must be rejected.
        let invalid_field_num: &[u8] = &[0x0a, 0x00, 0x80, 0x80, 0x80, 0x80, 0x10, 0x00];
        assert!(decode_realized_ty_pb(invalid_field_num).is_err());

        // Adjacent valid max field number 536_870_911 (`(536870911 << 3) | 0` = varint `f8 ff ff ff 0f`)
        // is skipped cleanly as an unknown varint field.
        let valid_max_field_num: &[u8] = &[0x0a, 0x00, 0xf8, 0xff, 0xff, 0xff, 0x0f, 0x00];
        assert_eq!(
            decode_realized_ty_pb(valid_max_field_num).unwrap(),
            RealizedTy::Int
        );

        // Order- and grouping-independent union dedup when a tagless head collides with two tagged heads.
        let tagless = RealizedTy::Class(WireHead::new(0, None, "Foo"), Box::new([]));
        let tag1 = RealizedTy::Class(WireHead::new(1, None, "Foo"), Box::new([]));
        let tag2 = RealizedTy::Class(WireHead::new(2, None, "Foo"), Box::new([]));
        let u_a = RealizedTy::Union(Box::new([tagless.clone(), tag1.clone(), tag2.clone()]))
            .canonicalize();
        let u_b = RealizedTy::Union(Box::new([tag1.clone(), tag2.clone(), tagless.clone()]))
            .canonicalize();
        let u_c = RealizedTy::Union(Box::new([tag2.clone(), tagless.clone(), tag1.clone()]))
            .canonicalize();
        let u_nested = RealizedTy::Union(Box::new([
            RealizedTy::Union(Box::new([tagless, tag1])),
            tag2,
        ]))
        .canonicalize();
        assert_eq!(u_a, u_b);
        assert_eq!(u_b, u_c);
        assert_eq!(u_a, u_nested);
        assert!(matches!(&u_a, RealizedTy::Union(ms) if ms.len() == 3));

        // Deterministic representative for equivalent functions in opposite union orders.
        let opt = |name: &str, ty: RealizedTy| FunctionParamTy {
            name: Some(name.to_string()),
            ty,
            mode: FunctionParamMode::Optional,
        };
        let fn_f = RealizedTy::Function {
            params: Box::new([opt("a", RealizedTy::Int), opt("b", RealizedTy::String)]),
            ret: Box::new(RealizedTy::Null),
            throws: Box::new(RealizedTy::Never),
        };
        let fn_g = RealizedTy::Function {
            params: Box::new([opt("b", RealizedTy::String), opt("a", RealizedTy::Int)]),
            ret: Box::new(RealizedTy::Null),
            throws: Box::new(RealizedTy::Never),
        };
        assert_eq!(
            RealizedTy::Union(Box::new([fn_f.clone(), fn_g.clone(), RealizedTy::Null]))
                .canonicalize(),
            RealizedTy::Union(Box::new([fn_g, fn_f, RealizedTy::Null])).canonicalize(),
        );

        // Redundant unambiguous host/runtime union still compares equal to the single type.
        let by_id = RealizedTy::Class(WireHead::new(0, Some(1), "Foo"), Box::new([]));
        let by_id2 = RealizedTy::Class(WireHead::new(0, Some(2), "Foo"), Box::new([]));
        let by_name = RealizedTy::Class(WireHead::new(0, None, "Foo"), Box::new([]));
        let u_redundant = RealizedTy::Union(Box::new([by_id.clone(), by_name])).canonicalize();
        assert!(u_redundant.exact_eq(&by_id));
        assert!(by_id.exact_eq(&u_redundant));
        assert!(
            RealizedTy::List(Box::new(u_redundant.clone()))
                .matches_expected(&RealizedTy::List(Box::new(by_id.clone())))
        );

        // Valid 1:1 assignment across both unions (`A -> A`, `B -> H`) is preserved.
        let u_ab = RealizedTy::Union(Box::new([by_id, by_id2])).canonicalize();
        assert!(u_ab.exact_eq(&u_redundant));
        assert!(u_redundant.exact_eq(&u_ab));
        assert!(
            RealizedTy::List(Box::new(u_ab))
                .matches_expected(&RealizedTy::List(Box::new(u_redundant)))
        );

        // Named optional parameter formats as `limit?: int` (matching core `baml_type`).
        let fn_opt = RealizedTy::Function {
            params: Box::new([FunctionParamTy {
                name: Some("limit".to_string()),
                ty: RealizedTy::Int,
                mode: FunctionParamMode::Optional,
            }]),
            ret: Box::new(RealizedTy::String),
            throws: Box::new(RealizedTy::Never),
        };
        assert_eq!(fn_opt.to_string(), "(limit?: int) -> string throws never");

        // `Unknown`, `List(Unknown)`, and empty `Union([])` do not inhabit `json` (matching Go).
        assert!(!RealizedTy::Unknown.inhabits_json());
        assert!(!RealizedTy::List(Box::new(RealizedTy::Unknown)).inhabits_json());
        assert!(!RealizedTy::List(Box::new(RealizedTy::Unknown)).handle_inhabits_json());
        let empty_union = decode_realized_ty_pb(&[0x82, 0x01, 0x00]).unwrap();
        assert!(!empty_union.inhabits_json());
    }
}
