//! The typed form and the `describe` type of the Rust types every SDK uses
//! (primitives, `Option`, `Vec`, `Map`, tuples, [`Value`], [`Json`]), for
//! generic code: a type parameter `T` of a generic function or class reads
//! and writes through these impls, and `T`'s type, given to the library to
//! instantiate the function, comes from [`BamlType`]. Generated classes,
//! enums and unions implement the same traits in generated code.

use num_bigint::BigInt;
use serde_json::{Value as Json, json};

use crate::{
    DecodeError, HostValue, Map, Reader, Writer,
    codec::{BamlType, Decode, Encode},
    json::{decode_json, encode_json},
    value::{Value, decode_dynamic, encode_dynamic},
};

macro_rules! scalar {
    ($ty:ty, $kind:literal, $write:ident, $read:ident, $write_slice:ident, $read_vec:ident) => {
        impl Encode for $ty {
            #[inline]
            fn encode(&self, w: &mut Writer<'_>) {
                w.$write(*self);
            }
            #[inline]
            fn encode_slice(slice: &[Self], w: &mut Writer<'_>) {
                w.$write_slice(slice);
            }
        }
        impl Decode for $ty {
            #[inline]
            fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                r.$read()
            }
            #[inline]
            fn decode_vec(r: &mut Reader<'_>) -> Result<Vec<Self>, DecodeError> {
                r.$read_vec()
            }
        }
        impl BamlType for $ty {
            fn baml_type() -> Json {
                json!({ "kind": $kind })
            }
        }
    };
}

scalar!(i64, "int", i64, i64, i64_slice, i64_vec);
scalar!(f64, "float", f64, f64, f64_slice, f64_vec);
scalar!(bool, "bool", bool, bool, bool_slice, bool_vec);

impl Encode for String {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        w.str(self);
    }
}

impl Decode for String {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.string()
    }
}

impl BamlType for String {
    fn baml_type() -> Json {
        json!({ "kind": "string" })
    }
}

// `uint8array` is `Vec<u8>`; `u8` has no BAML type, so this does not overlap
// the `Vec<T>` impls.
impl Encode for Vec<u8> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.bytes(self);
    }
}

impl Decode for Vec<u8> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bytes()
    }
}

impl BamlType for Vec<u8> {
    fn baml_type() -> Json {
        json!({ "kind": "bytes" })
    }
}

impl Encode for BigInt {
    fn encode(&self, w: &mut Writer<'_>) {
        w.bigint(self);
    }
}

impl Decode for BigInt {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        r.bigint()
    }
}

impl BamlType for BigInt {
    fn baml_type() -> Json {
        json!({ "kind": "bigint" })
    }
}

/// `null`.
impl Encode for () {
    fn encode(&self, _w: &mut Writer<'_>) {}
}

impl Decode for () {
    fn decode(_r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        Ok(())
    }
}

impl BamlType for () {
    fn baml_type() -> Json {
        json!({ "kind": "null" })
    }
}

/// `unknown`: self-describing in the typed form too.
impl Encode for Value {
    fn encode(&self, w: &mut Writer<'_>) {
        encode_dynamic(self, w);
    }
}

impl Decode for Value {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        decode_dynamic(r)
    }
}

impl BamlType for Value {
    fn baml_type() -> Json {
        json!({ "kind": "unknown" })
    }
}

impl Encode for Json {
    const NULLABLE: bool = true;
    fn encode(&self, w: &mut Writer<'_>) {
        encode_json(self, w);
    }
}

impl Decode for Json {
    const NULLABLE: bool = true;
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        decode_json(r)
    }
}

/// `json` as the library describes it: one level unrolled, `unknown` at
/// the self-references (the library takes the same type back).
impl BamlType for Json {
    fn baml_type() -> Json {
        json!({
            "kind": "optional",
            "of": {
                "kind": "union",
                "members": [
                    { "kind": "bool" },
                    { "kind": "int" },
                    { "kind": "float" },
                    { "kind": "string" },
                    { "kind": "bigint" },
                    { "kind": "list", "of": { "kind": "unknown" } },
                    { "kind": "map", "key": { "kind": "string" }, "value": { "kind": "unknown" } },
                ],
            },
        })
    }
}

impl BamlType for HostValue {
    fn baml_type() -> Json {
        json!({ "kind": "host_value" })
    }
}

/// `T?`: a presence byte, then `T`. (A `T` that is itself nullable, `json`
/// or a nullable union, is one optional: the library folds the two.)
/// A `T` that writes its own presence byte (`T::NULLABLE`) is the same one
/// optional: `Some(v)` is `v`'s bytes, and a null `v` reads back as `None`.
impl<T: Encode> Encode for Option<T> {
    const NULLABLE: bool = true;
    fn encode(&self, w: &mut Writer<'_>) {
        match self {
            Some(value) if T::NULLABLE => value.encode(w),
            Some(value) => {
                w.bool(true);
                value.encode(w);
            }
            None => w.bool(false),
        }
    }
}

impl<T: Decode> Decode for Option<T> {
    const NULLABLE: bool = true;
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let start = r.position();
        if !r.bool()? {
            return Ok(None);
        }
        if T::NULLABLE {
            // The presence byte is `T`'s own.
            r.seek(start);
        }
        T::decode(r).map(Some)
    }
}

impl<T: BamlType> BamlType for Option<T> {
    fn baml_type() -> Json {
        json!({ "kind": "optional", "of": T::baml_type() })
    }
}

impl<T: Encode> Encode for Vec<T> {
    #[inline]
    fn encode(&self, w: &mut Writer<'_>) {
        T::encode_slice(self, w);
    }
}

impl<T: Decode> Decode for Vec<T> {
    #[inline]
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        T::decode_vec(r)
    }
}

impl<T: BamlType> BamlType for Vec<T> {
    fn baml_type() -> Json {
        json!({ "kind": "list", "of": T::baml_type() })
    }
}

impl<V: Encode> Encode for Map<String, V> {
    fn encode(&self, w: &mut Writer<'_>) {
        w.count(self.len());
        for (key, value) in self {
            w.str(key);
            value.encode(w);
        }
    }
}

impl<V: Decode> Decode for Map<String, V> {
    fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
        let n = r.count()?;
        let mut map = Map::with_capacity(r.capacity(n));
        for _ in 0..n {
            let key = r.string()?;
            let value = V::decode(r)?;
            map.insert(key, value);
        }
        Ok(map)
    }
}

impl<V: BamlType> BamlType for Map<String, V> {
    fn baml_type() -> Json {
        json!({ "kind": "map", "key": { "kind": "string" }, "value": V::baml_type() })
    }
}

impl<T: BamlType> BamlType for Box<T> {
    fn baml_type() -> Json {
        T::baml_type()
    }
}

macro_rules! tuple {
    ($($t:ident $i:tt),+) => {
        impl<$($t: Encode),+> Encode for ($($t,)+) {
            fn encode(&self, w: &mut Writer<'_>) {
                $(self.$i.encode(w);)+
            }
        }
        impl<$($t: Decode),+> Decode for ($($t,)+) {
            fn decode(r: &mut Reader<'_>) -> Result<Self, DecodeError> {
                Ok(($($t::decode(r)?,)+))
            }
        }
        impl<$($t: BamlType),+> BamlType for ($($t,)+) {
            fn baml_type() -> Json {
                json!({ "kind": "tuple", "items": [$($t::baml_type()),+] })
            }
        }
    };
}

macro_rules! tuples {
    (@step [$($acc_t:ident $acc_i:tt),*]) => {};
    (@step [$($acc_t:ident $acc_i:tt),*] $head_t:ident $head_i:tt $(, $rest_t:ident $rest_i:tt)*) => {
        tuple!($($acc_t $acc_i,)* $head_t $head_i);
        tuples!(@step [$($acc_t $acc_i,)* $head_t $head_i] $($rest_t $rest_i),*);
    };
    ($($t:ident $i:tt),+ $(,)?) => {
        tuples!(@step [] $($t $i),+);
    };
}

tuples!(
    T0 0, T1 1, T2 2, T3 3, T4 4, T5 5, T6 6, T7 7,
    T8 8, T9 9, T10 10, T11 11, T12 12, T13 13, T14 14, T15 15,
    T16 16, T17 17, T18 18, T19 19, T20 20, T21 21, T22 22, T23 23,
    T24 24, T25 25, T26 26, T27 27, T28 28, T29 29, T30 30, T31 31,
);

/// A union type from its members' types (the library flattens nested unions
/// and optionals itself).
#[doc(hidden)]
pub fn union_type(members: Vec<Json>) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from("union"));
    out.insert("members".into(), Json::Array(members));
    Json::Object(out)
}

/// A class or enum of the program, by qualified name, with its type
/// arguments when it is generic.
#[doc(hidden)]
pub fn named_type(kind: &str, qualified: &str, args: Vec<Json>) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from(kind));
    out.insert("qualified_name".into(), Json::from(qualified));
    if !args.is_empty() {
        out.insert("args".into(), Json::Array(args));
    }
    Json::Object(out)
}

/// A literal type.
#[doc(hidden)]
pub fn literal_type(value: Json) -> Json {
    let mut out = serde_json::Map::new();
    out.insert("kind".into(), Json::from("literal"));
    out.insert("value".into(), value);
    Json::Object(out)
}

/// Why a generic union of the SDK cannot be sent or read with these arm
/// types, if it cannot. Its member indexes were fixed when it was generated,
/// one per arm; they stay right while every arm is one member of the
/// library's flat list. An arm instantiated as a union, an optional, `null`
/// or `unknown` (which the library flattens or merges), or two arms of the
/// same type (the library keeps one), would shift them: such a value is
/// refused instead of being read with the wrong index.
#[doc(hidden)]
pub fn generic_union_refusal(union: &str, members: &[Json]) -> Option<String> {
    for (i, member) in members.iter().enumerate() {
        let kind = member["kind"].as_str().unwrap_or("");
        if matches!(kind, "union" | "optional" | "null" | "unknown") {
            return Some(format!(
                "the generic union `{union}` cannot carry this instantiation: its arm {i} is \
                 `{member}`, which is not one member of the union"
            ));
        }
        if members[..i].contains(member) {
            return Some(format!(
                "the generic union `{union}` cannot carry this instantiation: two of its arms \
                 are `{member}`"
            ));
        }
    }
    None
}

/// How a generic union's arms are members of the union the library sees,
/// for one instantiation, laid out as the library lays out every union: an
/// arm instantiated as an optional (`T = Option<i64>`) makes the union
/// nullable and is a member by its inner type; a member two arms have is
/// one member, the first arm's in the order the union is written; members
/// are numbered in the canonical order; with one member left, no member
/// number is written. An arm instantiated as a union, `null`, a nested
/// optional or `unknown` would stand for several members or none: the
/// instantiation is refused.
#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct UnionLayout {
    nullable: bool,
    members: usize,
    /// Per arm (the generated enum's variant order): its member number and
    /// whether it is an optional arm.
    arms: Vec<(u32, bool)>,
    /// Per member number: the arm a value read with it goes to (the first
    /// in written order that has the member).
    by_number: Vec<usize>,
    /// The arm a null goes to: the first optional arm in written order.
    null_arm: Option<usize>,
}

impl UnionLayout {
    /// `arms` are the arms' types as `describe` writes them, in the enum's
    /// variant order; `written` lists the arms' indexes in the order the
    /// union is written.
    pub fn of(union: &str, arms: &[Json], written: &[usize]) -> Result<Self, String> {
        let refuse = |i: usize, ty: &Json| {
            format!(
                "the generic union `{union}` cannot carry this instantiation: its arm {i} is \
                 `{ty}`, which is not one member of the union"
            )
        };
        let mut members: Vec<&Json> = Vec::new();
        let mut slot = vec![usize::MAX; arms.len()];
        let mut optional = vec![false; arms.len()];
        let mut null_arm = None;
        for &k in written {
            let mut ty = &arms[k];
            if ty["kind"] == "optional" {
                optional[k] = true;
                null_arm.get_or_insert(k);
                ty = &ty["of"];
            }
            if matches!(
                ty["kind"].as_str().unwrap_or(""),
                "union" | "optional" | "null" | "unknown"
            ) {
                return Err(refuse(k, &arms[k]));
            }
            slot[k] = match members.iter().position(|m| *m == ty) {
                Some(i) => i,
                None => {
                    members.push(ty);
                    members.len() - 1
                }
            };
        }
        let owned: Vec<Json> = members.iter().map(|m| (*m).clone()).collect();
        let order = canonical_member_order(&owned);
        let mut number_of = vec![0u32; owned.len()];
        for (n, &i) in order.iter().enumerate() {
            number_of[i] = u32::try_from(n).unwrap_or(u32::MAX);
        }
        let by_number = order
            .iter()
            .map(|&i| {
                written
                    .iter()
                    .copied()
                    .find(|&k| slot[k] == i)
                    .unwrap_or_default()
            })
            .collect();
        Ok(Self {
            nullable: null_arm.is_some(),
            members: owned.len(),
            arms: slot
                .iter()
                .zip(&optional)
                .map(|(&s, &o)| (number_of.get(s).copied().unwrap_or(0), o))
                .collect(),
            by_number,
            null_arm,
        })
    }

    /// The union writes a presence byte.
    pub fn nullable(&self) -> bool {
        self.nullable
    }

    /// One member is left: no member number on the wire.
    pub fn single(&self) -> bool {
        self.members == 1
    }

    /// Arm `arm`'s member number.
    pub fn number(&self, arm: usize) -> u32 {
        self.arms.get(arm).map_or(0, |a| a.0)
    }

    /// Arm `arm` was instantiated as an optional: it writes and reads its
    /// own presence byte, which is the union's.
    pub fn optional(&self, arm: usize) -> bool {
        self.arms.get(arm).is_some_and(|a| a.1)
    }

    /// The arm a value with member number `number` goes to.
    pub fn arm(&self, union: &'static str, number: u32) -> Result<usize, DecodeError> {
        self.by_number
            .get(number as usize)
            .copied()
            .ok_or(DecodeError::InvalidUnionOptionIndex {
                union,
                index: number,
                arm_count: self.members,
            })
    }

    /// The arm a null goes to (an optional arm's own null).
    pub fn null_arm(&self) -> usize {
        self.null_arm.unwrap_or_default()
    }

    /// Before arm `arm`'s typed value, host → library: the presence byte
    /// and the member number (tag 16), unless the arm writes its own
    /// presence byte (see [`Self::after_value`]).
    pub fn before_value(&self, w: &mut Writer<'_>, arm: usize) {
        if self.optional(arm) {
            return;
        }
        if self.nullable {
            w.bool(true);
        }
        if !self.single() {
            w.u8(crate::tag::MEMBER);
            w.u32(self.number(arm));
        }
    }

    /// After an optional arm's typed value written from `start`: a present
    /// value gets its member number after its presence byte.
    pub fn after_value(&self, w: &mut Writer<'_>, arm: usize, start: usize) {
        if self.optional(arm) && !self.single() && w.byte_at(start) == Some(1) {
            let [b0, b1, b2, b3] = self.number(arm).to_le_bytes();
            w.splice(start + 1, 0, &[crate::tag::MEMBER, b0, b1, b2, b3]);
        }
    }

    /// After arm `arm`'s typed value written from `start`, as a member's
    /// value (no presence byte): an optional arm's presence byte goes, and
    /// its null is no member's value.
    pub fn member_value_end(&self, w: &mut Writer<'_>, arm: usize, start: usize) {
        if self.optional(arm) {
            if w.byte_at(start) == Some(1) {
                w.splice(start, 1, &[]);
            } else {
                w.invalid("a present value");
            }
        }
    }

    /// After an optional arm's typed value written from `start`, in the
    /// self-describing form: its null is tag 0, a present value the member
    /// form (tag 16, the number, the typed value).
    pub fn dynamic_end(&self, w: &mut Writer<'_>, arm: usize, start: usize) {
        if self.optional(arm) {
            if w.byte_at(start) == Some(1) {
                let [b0, b1, b2, b3] = self.number(arm).to_le_bytes();
                w.splice(start, 1, &[crate::tag::MEMBER, b0, b1, b2, b3]);
            } else {
                w.splice(start, 1, &[crate::tag::NULL]);
            }
        }
    }
}

/// The canonical order of a union's members (rule 9), from their types as
/// `describe` writes them: `order[n]` is the index in `members` of the
/// member the library numbers `n`. A generic union's members move with the
/// instantiation (`T | Marker` numbers `T = string` first, `T = Other`
/// after), so its codecs number them at run time.
fn canonical_member_order(members: &[Json]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by(|&a, &b| describe_cmp(&members[a], &members[b]));
    order
}

/// The wire number of the member at `index` of a generic union whose
/// members' types are `members` (in the order its codecs list them).
#[doc(hidden)]
pub fn union_member_number(members: &[Json], index: u32) -> u32 {
    let order = canonical_member_order(members);
    order
        .iter()
        .position(|&i| i == index as usize)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(index)
}

/// The index in `members` of the member a generic union's wire number
/// `number` names.
#[doc(hidden)]
pub fn union_member_index(members: &[Json], number: u32) -> u32 {
    canonical_member_order(members)
        .get(number as usize)
        .and_then(|&i| u32::try_from(i).ok())
        .unwrap_or(number)
}

/// The library's canonical comparison of two member types in `describe`'s
/// form (`bex2_boundary` README, "Union member numbers"): by kind, then by
/// parts.
fn describe_cmp(a: &Json, b: &Json) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    const KINDS: &[&str] = &[
        "null",
        "bool",
        "int",
        "float",
        "string",
        "bytes",
        "bigint",
        "literal",
        "enum",
        "class",
        "interface",
        "host_value",
        "list",
        "map",
        "tuple",
        "optional",
        "union",
        "function",
        "future",
        "unknown",
        "never",
        "type",
        "erased",
    ];
    let kind = |t: &Json| {
        let k = t["kind"].as_str().unwrap_or("unknown");
        KINDS
            .iter()
            .position(|known| *known == k)
            .unwrap_or(KINDS.len())
    };
    let name = |t: &Json| {
        t["qualified_name"]
            .as_str()
            .unwrap_or("")
            .as_bytes()
            .to_vec()
    };
    let list = |t: &Json, key: &str| t[key].as_array().cloned().unwrap_or_default();
    let lists = |x: &[Json], y: &[Json]| {
        x.len().cmp(&y.len()).then_with(|| {
            x.iter()
                .zip(y)
                .map(|(p, q)| describe_cmp(p, q))
                .find(|o| *o != Ordering::Equal)
                .unwrap_or(Ordering::Equal)
        })
    };
    let (ka, kb) = (kind(a), kind(b));
    if ka != kb {
        return ka.cmp(&kb);
    }
    match a["kind"].as_str().unwrap_or("") {
        "literal" => literal_cmp(a, b),
        "enum" => name(a).cmp(&name(b)).then_with(|| {
            // The whole enum before its variants, variants by index.
            let variant = |t: &Json| t["variant"].as_u64();
            variant(a).cmp(&variant(b))
        }),
        "class" => name(a)
            .cmp(&name(b))
            .then_with(|| lists(&list(a, "args"), &list(b, "args"))),
        "interface" => name(a).cmp(&name(b)),
        "list" | "optional" => describe_cmp(&a["of"], &b["of"]),
        "map" => {
            describe_cmp(&a["key"], &b["key"]).then_with(|| describe_cmp(&a["value"], &b["value"]))
        }
        "tuple" => lists(&list(a, "items"), &list(b, "items")),
        "union" => {
            let sorted = |t: &Json| {
                let mut members = list(t, "members");
                members.sort_by(describe_cmp);
                members
            };
            lists(&sorted(a), &sorted(b))
        }
        "function" => {
            let (sa, sb) = (&a["signature"], &b["signature"]);
            lists(&list(sa, "params"), &list(sb, "params"))
                .then_with(|| describe_cmp(&sa["returns"], &sb["returns"]))
                .then_with(|| describe_cmp(&sa["throws"], &sb["throws"]))
        }
        "future" => {
            describe_cmp(&a["of"], &b["of"]).then_with(|| describe_cmp(&a["throws"], &b["throws"]))
        }
        "erased" => a["type_param"].as_u64().cmp(&b["type_param"].as_u64()),
        _ => Ordering::Equal,
    }
}

/// Two literal types: by sort (bool, int, float, string, bigint), then value.
fn literal_cmp(a: &Json, b: &Json) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let sort = |t: &Json| {
        let v = &t["value"];
        if t["bigint"].as_bool() == Some(true) {
            4
        } else if v.is_boolean() {
            0
        } else if v.is_i64() || v.is_u64() {
            1
        } else if v.is_number() {
            2
        } else {
            3
        }
    };
    let (sa, sb) = (sort(a), sort(b));
    if sa != sb {
        return sa.cmp(&sb);
    }
    let (va, vb) = (&a["value"], &b["value"]);
    match sa {
        0 => va.as_bool().cmp(&vb.as_bool()),
        1 => va.as_i64().cmp(&vb.as_i64()),
        2 => va
            .as_f64()
            .unwrap_or(f64::NAN)
            .total_cmp(&vb.as_f64().unwrap_or(f64::NAN)),
        3 => va
            .as_str()
            .unwrap_or("")
            .as_bytes()
            .cmp(vb.as_str().unwrap_or("").as_bytes()),
        _ => {
            let big = |v: &Json| v.as_str().and_then(|s| s.parse::<BigInt>().ok());
            big(va).cmp(&big(vb))
        }
    }
    .then(Ordering::Equal)
}

#[cfg(test)]
mod union_order_tests {
    use serde_json::Value as Json;

    use super::canonical_member_order;

    const CASES: &str =
        include_str!("../../../../crates/bex2_boundary/tests/fixtures/union_order.json");

    /// The library's own cases, each written in reverse, come back in its
    /// order.
    #[test]
    fn the_libraries_cases_come_back_in_its_order() {
        let cases: Json = serde_json::from_str(CASES).unwrap();
        for case in cases["cases"].as_array().unwrap() {
            let mut members = case["members"].as_array().unwrap().clone();
            let want = members.clone();
            members.reverse();
            let order = canonical_member_order(&members);
            let got: Vec<Json> = order.iter().map(|&i| members[i].clone()).collect();
            assert_eq!(got, want, "{}", case["name"]);
        }
    }
}
