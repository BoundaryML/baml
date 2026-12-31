//! Zero-dependency pure-Rust representation and Borsh binary wire decoder
//! for `baml_type::RealizedTy<WireHead>` (`crates/baml_type/src/realized_wire.rs`).
//!
//! Because `bridge_native` is embedded directly into generated Rust SDK crates
//! without a `borsh` dependency, this module decodes Borsh `RealizedTy` wire bytes
//! directly, canonicalizes types for deterministic matching, and implements
//! structural equality matching (`RealizedTy::matches_expected`) for handle
//! validation and zero-rewind union dispatch.

use std::fmt;

use num_bigint::BigInt;

const MAX_WIRE_DEPTH: usize = 100;

/// Owned nominal type head carried across the FFI boundary.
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

/// Lossless host-side representation of `baml_type::RealizedTy<WireHead>` (all 24 variants).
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
// Zero-dependency Borsh binary wire decoder
// ============================================================================

/// Decodes a `baml_type::RealizedTy<WireHead>` from Borsh binary wire bytes.
pub fn decode_realized_ty(bytes: &[u8]) -> Result<RealizedTy, String> {
    let mut r = BorshReader::new(bytes);
    let ty = r.read_realized_ty(1)?;
    if !r.is_empty() {
        return Err(format!("trailing {} bytes after RealizedTy", r.remaining()));
    }
    Ok(ty)
}

struct BorshReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BorshReader<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.buf.len()
    }

    fn read_u8(&mut self) -> Result<u8, String> {
        let b = *self
            .buf
            .get(self.pos)
            .ok_or_else(|| "truncated borsh RealizedTy".to_string())?;
        self.pos += 1;
        Ok(b)
    }

    fn read_bool(&mut self) -> Result<bool, String> {
        match self.read_u8()? {
            0 => Ok(false),
            1 => Ok(true),
            b => Err(format!("invalid borsh bool byte {b}")),
        }
    }

    fn read_exact<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let end = self
            .pos
            .checked_add(N)
            .ok_or_else(|| "borsh offset overflow".to_string())?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| "truncated borsh RealizedTy".to_string())?;
        self.pos = end;
        let mut out = [0u8; N];
        out.copy_from_slice(slice);
        Ok(out)
    }

    fn read_u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.read_exact::<4>()?))
    }

    fn read_u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.read_exact::<8>()?))
    }

    fn read_i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.read_exact::<8>()?))
    }

    fn read_len(&mut self) -> Result<usize, String> {
        let len = self.read_u32()? as usize;
        if len > self.remaining() {
            return Err("truncated borsh length-prefixed field".to_string());
        }
        Ok(len)
    }

    fn read_bytes(&mut self) -> Result<&'a [u8], String> {
        let len = self.read_len()?;
        let start = self.pos;
        self.pos += len;
        Ok(&self.buf[start..self.pos])
    }

    fn read_string(&mut self) -> Result<String, String> {
        let bytes = self.read_bytes()?;
        std::str::from_utf8(bytes)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8 in borsh string".to_string())
    }

    fn read_option_u32(&mut self) -> Result<Option<u32>, String> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_u32()?)),
            tag => Err(format!("invalid borsh Option tag {tag}")),
        }
    }

    fn read_option_string(&mut self) -> Result<Option<String>, String> {
        match self.read_u8()? {
            0 => Ok(None),
            1 => Ok(Some(self.read_string()?)),
            tag => Err(format!("invalid borsh Option tag {tag}")),
        }
    }

    fn read_head(&mut self) -> Result<WireHead, String> {
        let type_tag = self.read_u64()?;
        let describe_type_id = self.read_option_u32()?;
        let qualified_name = self.read_string()?;
        Ok(WireHead {
            type_tag,
            describe_type_id,
            qualified_name,
        })
    }

    fn read_literal(&mut self) -> Result<Literal, String> {
        match self.read_u8()? {
            0 => Ok(Literal::Int(self.read_i64()?)),
            1 => Ok(Literal::Bigint(BigInt::from_signed_bytes_le(
                self.read_bytes()?,
            ))),
            2 => Ok(Literal::Float(self.read_string()?)),
            3 => Ok(Literal::String(self.read_string()?)),
            4 => Ok(Literal::Bool(self.read_bool()?)),
            tag => Err(format!("invalid borsh Literal discriminant {tag}")),
        }
    }

    fn read_realized_ty_vec(&mut self, depth: usize) -> Result<Box<[RealizedTy]>, String> {
        let len = self.read_len()?;
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.read_realized_ty(depth)?);
        }
        Ok(out.into_boxed_slice())
    }

    fn read_realized_ty(&mut self, depth: usize) -> Result<RealizedTy, String> {
        if depth > MAX_WIRE_DEPTH {
            return Err(format!(
                "RealizedTy nesting exceeded maximum depth {MAX_WIRE_DEPTH}"
            ));
        }
        match self.read_u8()? {
            0 => Ok(RealizedTy::Int),
            1 => Ok(RealizedTy::Bigint),
            2 => Ok(RealizedTy::Float),
            3 => Ok(RealizedTy::String),
            4 => Ok(RealizedTy::Bool),
            5 => Ok(RealizedTy::Null),
            6 => Ok(RealizedTy::Uint8Array),
            8 => {
                let lit = self.read_literal()?;
                let freshness = match self.read_u8()? {
                    0 => Freshness::Fresh,
                    1 => Freshness::Regular,
                    tag => return Err(format!("invalid borsh Freshness discriminant {tag}")),
                };
                Ok(RealizedTy::Literal(lit, freshness))
            }
            9 => {
                let head = self.read_head()?;
                let type_args = self.read_realized_ty_vec(depth + 1)?;
                Ok(RealizedTy::Class(head, type_args))
            }
            10 => {
                let head = self.read_head()?;
                let generics = self.read_realized_ty_vec(depth + 1)?;
                let n_assoc = self.read_len()?;
                let mut assoc = Vec::with_capacity(n_assoc);
                for _ in 0..n_assoc {
                    let name = self.read_string()?;
                    let ty = self.read_realized_ty(depth + 1)?;
                    assoc.push((name, ty));
                }
                Ok(RealizedTy::Interface(
                    head,
                    generics,
                    assoc.into_boxed_slice(),
                ))
            }
            11 => Ok(RealizedTy::Enum(self.read_head()?)),
            12 => {
                let head = self.read_head()?;
                let variant = self.read_string()?;
                Ok(RealizedTy::EnumVariant(head, variant))
            }
            13 => Ok(RealizedTy::List(Box::new(
                self.read_realized_ty(depth + 1)?,
            ))),
            14 => {
                let key = Box::new(self.read_realized_ty(depth + 1)?);
                let value = Box::new(self.read_realized_ty(depth + 1)?);
                Ok(RealizedTy::Map { key, value })
            }
            15 => Ok(RealizedTy::Union(self.read_realized_ty_vec(depth + 1)?)),
            16 => {
                let n_params = self.read_len()?;
                let mut params = Vec::with_capacity(n_params);
                for _ in 0..n_params {
                    let name = self.read_option_string()?;
                    let ty = self.read_realized_ty(depth + 1)?;
                    let mode = match self.read_u8()? {
                        0 => FunctionParamMode::Required,
                        1 => FunctionParamMode::Optional,
                        tag => {
                            return Err(format!(
                                "invalid borsh FunctionParamMode discriminant {tag}"
                            ));
                        }
                    };
                    params.push(FunctionParamTy { name, ty, mode });
                }
                let ret = Box::new(self.read_realized_ty(depth + 1)?);
                let throws = Box::new(self.read_realized_ty(depth + 1)?);
                Ok(RealizedTy::Function {
                    params: params.into_boxed_slice(),
                    ret,
                    throws,
                })
            }
            17 => {
                let val = Box::new(self.read_realized_ty(depth + 1)?);
                let throws = Box::new(self.read_realized_ty(depth + 1)?);
                Ok(RealizedTy::Future(val, throws))
            }
            19 => Ok(RealizedTy::Type),
            20 => Ok(RealizedTy::Resource),
            21 => Ok(RealizedTy::PromptAst),
            24 => Ok(RealizedTy::TypeAlias(self.read_head()?)),
            27 => Ok(RealizedTy::Unknown),
            28 => Ok(RealizedTy::Never),
            38 => Ok(RealizedTy::Tuple(self.read_realized_ty_vec(depth + 1)?)),
            tag => Err(format!("unknown borsh RealizedTy discriminant {tag}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert_head(h: &baml_type::realized_wire::WireHead) -> WireHead {
        WireHead {
            type_tag: h.type_tag,
            describe_type_id: h.describe_type_id,
            qualified_name: h.qualified_name.clone(),
        }
    }

    fn convert_ty(ty: &baml_type::RealizedTy<baml_type::realized_wire::WireHead>) -> RealizedTy {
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
        let fixtures = baml_type::realized_wire::golden_fixtures();
        assert!(fixtures.len() >= 24);
        for (label, pb_ty) in &fixtures {
            let bytes = baml_type::realized_wire::encode_realized_ty(pb_ty);
            let decoded = decode_realized_ty(&bytes)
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
        assert!(decode_realized_ty(&[]).is_err());
        assert!(decode_realized_ty(&[0xFF, 0xFF]).is_err());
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
    fn borsh_wire_validation_and_depth_limit() {
        // Empty input & unknown discriminant & trailing bytes & truncated list.
        assert!(decode_realized_ty(&[]).is_err());
        assert!(decode_realized_ty(&[7]).is_err());
        assert!(decode_realized_ty(&[0, 0]).is_err());
        assert!(decode_realized_ty(&[13]).is_err());
        // Huge length prefix does not OOM.
        assert!(decode_realized_ty(&[15, 0xFF, 0xFF, 0xFF, 0xFF]).is_err());
        // Invalid Freshness discriminant (99).
        let mut bad_fresh = vec![8, 0];
        bad_fresh.extend_from_slice(&1i64.to_le_bytes());
        bad_fresh.push(99);
        assert!(decode_realized_ty(&bad_fresh).is_err());
        // Invalid bool byte (2).
        assert!(decode_realized_ty(&[8, 4, 2, 1]).is_err());
        // Invalid UTF-8 in Enum head.
        assert!(
            decode_realized_ty(&[11, 1, 0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0xFF, 0xFE]).is_err()
        );
        // Depth boundary: MAX_WIRE_DEPTH - 1 List wrappers around Int succeeds; one more fails.
        let mut at_limit = vec![13u8; MAX_WIRE_DEPTH - 1];
        at_limit.push(0);
        assert!(decode_realized_ty(&at_limit).is_ok());
        let mut over_limit = vec![13u8; MAX_WIRE_DEPTH];
        over_limit.push(0);
        assert!(decode_realized_ty(&over_limit).is_err());
    }

    #[test]
    fn canonicalize_empty_union_is_never_and_dedups_by_exact_eq() {
        // Empty union (Borsh: tag 15, len 0) canonicalizes to Never (matching Go and core).
        let empty_union = decode_realized_ty(&[15, 0, 0, 0, 0]).unwrap();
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
    fn list_of_union_display_parenthesizes_and_union_dedup_invariants() {
        let list_of_union = RealizedTy::List(Box::new(RealizedTy::Union(Box::new([
            RealizedTy::Int,
            RealizedTy::String,
        ]))));
        assert_eq!(list_of_union.to_string(), "(int | string)[]");
        assert_eq!(
            RealizedTy::List(Box::new(RealizedTy::Int)).to_string(),
            "int[]"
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
        let empty_union = decode_realized_ty(&[15, 0, 0, 0, 0]).unwrap();
        assert!(!empty_union.inhabits_json());
    }
}
