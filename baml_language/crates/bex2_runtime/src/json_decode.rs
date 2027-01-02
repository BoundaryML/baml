//! JSON to typed BAML values: the decoding rules of `baml.json`.
//!
//! Every target and every caller (`json.decode`, `json.to`, host arguments)
//! decodes through [`Decoder`], so a document means the same thing everywhere.
//! What only some programs need is reached through [`DecodeExtras`]: a small
//! wasm32 program that has no `FromJson` override links none of it.
//!
//! An override is BAML code, which the runtime can only call from a resumable
//! step. The decoder therefore never calls one: it decodes the whole document,
//! leaves a hole where an overridden type stands, and lists the calls that fill
//! the holes in document order ([`Deferred`]). `resumable` then makes the calls.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    ffi::c_void,
    fmt,
    ptr::NonNull,
};

use baml_type::{HeadDisplay, Literal, MAX_BIGINT_DECIMAL_DIGITS, RealizedTy, TyTemplate};
use bex2_abi::{
    OSWorker, TAG_OBJ_TYPE, enum_variant_to_value, instance_slots_ptr, tuple_data_ptr,
    value_as_raw_ptr,
};
use bex2_heap_types::{
    ClassField, ClassKind, ClassObject, EnumObject, EnumVariantObject, Object, ThinPtr,
    TypeAliasObject, TypeHead, TypeObject, Value,
};
use num_bigint::{BigInt, Sign};

use crate::{
    json::{
        JsonNode, JsonReadOpts, MAX_NESTING_MSG, drop_partial_array_elems,
        drop_partial_class_fields, drop_partial_map_entries, enum_variant_json_key, field_json_key,
        json_alias_head, object_to_baml_json, realized_ty_to_type_ptr, write_json_key,
    },
    json_encode::write_twos_comp_decimal,
    json_text::{Num, Scanner, decimal_limbs},
    ops::{MAX_RECURSION_DEPTH, array_push, map_set_decoded, substitute_field_ty},
    owned_value::{OwnedValue, worker_drop_sink},
};

pub(crate) type Ty = RealizedTy<TypeHead>;

/// Aliases that may follow one another without a JSON container in between.
const MAX_ALIAS_STEPS: usize = 64;

// ============================================================================
// Errors
// ============================================================================

/// Why a JSON value does not decode, and where (a jq-style path: `.field`,
/// `[0]`, `["key"]`, or `""` for the root).
pub(crate) struct DecodeErr {
    pub(crate) message: String,
    pub(crate) path: String,
    /// Cycles and excess nesting end the decode: no other union member is tried.
    pub(crate) fatal: bool,
}

impl DecodeErr {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            path: String::new(),
            fatal: false,
        }
    }

    pub(crate) fn fatal(message: impl Into<String>) -> Self {
        Self {
            fatal: true,
            ..Self::new(message)
        }
    }

    pub(crate) fn into_display_string(self) -> String {
        if self.path.is_empty() {
            self.message
        } else {
            format!("{}: {}", self.path, self.message)
        }
    }
}

/// A failed decode. `None` while probing a union member, whose reasons nobody reads.
type Failure = Option<Box<DecodeErr>>;
type Decode<T> = Result<T, Failure>;

/// One step from a JSON container to a value in it.
#[derive(Clone, Copy)]
pub(crate) enum Step<'n> {
    Field(&'n str),
    Index(usize),
    Key(&'n str),
}

/// The path of a value for which only the JSON steps are known, as decoding it
/// as `ty` would write it: a key that a class has a field for is that field.
#[cold]
pub(crate) fn typed_path(w: &OSWorker, ty: &Ty, steps: &[Step<'_>], aliased: bool) -> String {
    /// The type one step inside `ty`, and whether the step is to a field.
    fn enter(
        w: &OSWorker,
        ty: &Ty,
        step: Step<'_>,
        aliased: bool,
        budget: u8,
    ) -> Option<(Ty, bool)> {
        let budget = budget.checked_sub(1)?;
        match (ty, step) {
            (Ty::TypeAlias(head), _) => enter(w, alias_definition(w, head)?, step, aliased, budget),
            (Ty::Union(members), _) => members
                .iter()
                .find_map(|member| enter(w, member, step, aliased, budget)),
            (Ty::List(element), Step::Index(_)) => Some((Ty::clone(element), false)),
            (Ty::Tuple(elements), Step::Index(i)) => Some((elements.get(i)?.clone(), false)),
            (Ty::Map { value, .. }, Step::Key(_)) => Some((Ty::clone(value), false)),
            (Ty::Class(head, type_args), Step::Key(key)) => {
                let (_, class) = class_of(head);
                let field = class
                    .fields()
                    .iter()
                    .find(|f| has_json_key(f, aliased) && field_json_key(f, aliased) == key)?;
                Some((field_type(w, &field.ty, type_args).into_owned(), true))
            }
            _ => None,
        }
    }
    let mut ty = ty.clone();
    let mut typed = Vec::with_capacity(steps.len());
    for &step in steps {
        let (inner, is_field) = enter(w, &ty, step, aliased, 64).unwrap_or((Ty::Unknown, false));
        typed.push(match step {
            Step::Key(key) if is_field => Step::Field(key),
            step => step,
        });
        ty = inner;
    }
    render_path(&typed)
}

fn render_path(steps: &[Step<'_>]) -> String {
    use fmt::Write as _;
    let mut out = String::new();
    for step in steps {
        match step {
            Step::Field(name) => {
                let _ = write!(out, ".{name}");
            }
            Step::Index(i) => {
                let _ = write!(out, "[{i}]");
            }
            Step::Key(key) => write_json_key(&mut out, key),
        }
    }
    out
}

// ============================================================================
// Optional parts
// ============================================================================

/// A `FromJson` override: its compiled function and the type arguments of its frame.
pub(crate) struct Override {
    pub(crate) fn_ptr: *const c_void,
    pub(crate) frame: Vec<Ty>,
}

// SAFETY: `fn_ptr` is the address of compiled code, which any thread can call.
unsafe impl Send for Override {}

/// The parts of decoding that need type algebra, a call into BAML code, or
/// another library. `resumable` provides them; a wasm32 program links them only
/// when `baml_wasm` finds it needs them (`needs_full_embed_codec`).
pub(crate) struct DecodeExtras {
    pub(crate) class_override: fn(&OSWorker, ThinPtr<ClassObject>, &[Ty]) -> Option<Override>,
    pub(crate) enum_override: fn(&OSWorker, ThinPtr<EnumObject>) -> Option<Override>,
    /// Records the call that decodes `node` with an override.
    pub(crate) defer: fn(&mut Deferred, &mut OSWorker, &JsonNode, Override, String),
    /// Says where the result of deferred call `index` belongs.
    pub(crate) place: fn(&mut Deferred, &mut OSWorker, usize, usize, Hole),
    /// Drops the holes of the map in one root whose key equals the one in the
    /// other: a later JSON key made the same map key.
    pub(crate) replaced: fn(&mut Deferred, &mut OSWorker, usize, usize),
    /// The member a `@json.fallback` union selects by tag, if it is one.
    pub(crate) tagged_member: fn(&OSWorker, &JsonNode, &[Ty], bool) -> Option<TaggedMember>,
    /// The members no JSON can hold, by index, each with a sentence saying so.
    pub(crate) impossible_members: fn(&OSWorker, &[Ty], bool) -> ImpossibleMembers,
    /// Whether BAML code decides the hash of a map key.
    pub(crate) has_custom_hash: fn(&OSWorker, Value) -> bool,
    /// What a field JSON leaves out holds, if its type has an empty value.
    pub(crate) empty_value: fn(&mut OSWorker, &Ty) -> Option<Value>,
}

/// The member a tag selects, or why it selects none.
pub(crate) type TaggedMember = Result<Ty, DecodeErr>;

/// Union members by index, each with why no JSON decodes as it.
pub(crate) type ImpossibleMembers = Vec<(usize, String)>;

/// Where the result of a deferred override call goes.
#[derive(Clone, Copy)]
pub(crate) enum Hole {
    Slot(usize),
    Element(usize),
    TupleElement(usize),
    /// The map entry whose key is in this root.
    Entry(usize),
}

/// The override calls a decode still needs, in document order.
#[derive(Default)]
pub(crate) struct Deferred {
    pub(crate) calls: Vec<DeferredCall>,
    /// The calls whose results are map entries, by the root slot of the map and
    /// the hash of the key. May name calls of an earlier map in the same slot.
    pub(crate) keyed: BTreeMap<(usize, u32), Vec<usize>>,
    /// The root slot of the pool that keeps `calls`' values alive, reserved
    /// before the decode starts.
    pub(crate) r_pool: usize,
}

pub(crate) struct DeferredCall {
    pub(crate) target: Override,
    /// The `json` argument, in the pool.
    pub(crate) r_json: usize,
    pub(crate) path: String,
    /// The container in the pool and the place in it, or `None` at the root.
    pub(crate) hole: Option<(usize, PooledHole)>,
}

pub(crate) enum PooledHole {
    Slot(usize),
    Element(usize),
    TupleElement(usize),
    Entry(usize),
    /// A later JSON key made the same map key: the result is not kept.
    Replaced,
}

// ============================================================================
// Types
// ============================================================================

fn class_of<'a>(head: &TypeHead) -> (ThinPtr<ClassObject>, bex2_heap_types::Ref<'a, ClassObject>) {
    // SAFETY: a class head points at its declaration, which never moves.
    unsafe {
        let class = head.declaration().cast::<ClassObject>();
        (class, class.as_ref())
    }
}

/// The definition of the alias `head`, or `None` for `baml.json.json`, which
/// decodes as any value rather than as its members.
fn alias_definition<'a>(w: &OSWorker, head: &TypeHead) -> Option<&'a Ty> {
    if json_alias_head(w).is_some_and(|json| json == *head) {
        return None;
    }
    // SAFETY: an alias head points at its declaration, which never moves.
    let alias: &'a TypeAliasObject =
        unsafe { &*head.declaration().addr().as_ptr().cast::<TypeAliasObject>() };
    Some(&alias.definition)
}

/// Runs `f` on the definition of `head` unless `within` shows it is already
/// being looked at. `json` is the answer for `baml.json.json`.
fn through_alias<T>(
    w: &OSWorker,
    head: &TypeHead,
    within: &mut Vec<usize>,
    json: T,
    cyclic: T,
    f: impl FnOnce(&Ty, &mut Vec<usize>) -> T,
) -> T {
    let Some(definition) = alias_definition(w, head) else {
        return json;
    };
    let addr = head.declaration().addr().as_ptr() as usize;
    if within.contains(&addr) {
        return cyclic;
    }
    within.push(addr);
    let out = f(definition, within);
    within.pop();
    out
}

/// The type of a field declared as `template` in a class with these arguments.
pub(crate) fn field_type<'a>(
    w: &OSWorker,
    template: &'a TyTemplate<TypeHead>,
    type_args: &'a [Ty],
) -> Cow<'a, Ty> {
    if let TyTemplate::TypeArgRef(index) = template {
        return type_args
            .get(*index as usize)
            .map_or(Cow::Owned(Ty::Unknown), Cow::Borrowed);
    }
    match <&Ty>::try_from(template) {
        Ok(closed) => Cow::Borrowed(closed),
        Err(_) => Cow::Owned(substitute_field_ty(w, template, type_args)),
    }
}

/// Whether a missing field or a JSON `null` decodes to `null` for `ty`.
pub(crate) fn accepts_null(w: &OSWorker, ty: &Ty) -> bool {
    fn go(w: &OSWorker, ty: &Ty, within: &mut Vec<usize>) -> bool {
        match ty {
            Ty::Null | Ty::Unknown => true,
            Ty::TypeAlias(head) => through_alias(w, head, within, true, false, |def, within| {
                go(w, def, within)
            }),
            Ty::Union(members) => members.iter().any(|m| go(w, m, within)),
            _ => false,
        }
    }
    go(w, ty, &mut Vec::new())
}

/// Whether JSON object keys can decode to `ty`.
pub(crate) fn is_key_type(w: &OSWorker, ty: &Ty) -> bool {
    fn go(w: &OSWorker, ty: &Ty, within: &mut Vec<usize>) -> bool {
        match ty {
            Ty::String
            | Ty::Unknown
            | Ty::Never
            | Ty::Int
            | Ty::Bigint
            | Ty::Bool
            | Ty::Enum(_)
            | Ty::EnumVariant(..) => true,
            Ty::Literal(lit, _) => !matches!(lit, Literal::Float(_)),
            Ty::TypeAlias(head) => through_alias(w, head, within, false, false, |def, within| {
                go(w, def, within)
            }),
            Ty::Union(members) => !members.is_empty() && members.iter().all(|m| go(w, m, within)),
            _ => false,
        }
    }
    go(w, ty, &mut Vec::new())
}

// ============================================================================
// Scalars
// ============================================================================

/// A JSON value with nothing in it, or `Other` for an array or object.
#[derive(Clone, Copy)]
enum Scalar<'n> {
    Null,
    Bool(bool),
    Int(i64),
    Big(&'n [u64]),
    Float(f64),
    Str(&'n str),
    Array,
    Object,
}

impl<'n> Scalar<'n> {
    fn of(node: &'n JsonNode) -> Self {
        match node {
            JsonNode::Null => Self::Null,
            JsonNode::Bool(b) => Self::Bool(*b),
            JsonNode::Int(i) => Self::Int(*i),
            JsonNode::BigInt(limbs) => Self::Big(limbs),
            JsonNode::Float(f) => Self::Float(*f),
            JsonNode::String(s) => Self::Str(s),
            JsonNode::Array(_) => Self::Array,
            JsonNode::Object(_) => Self::Object,
        }
    }

    fn as_int(self) -> Option<i64> {
        match self {
            Self::Int(i) => Some(i),
            Self::Big([limb]) => Some(limb.cast_signed()),
            _ => None,
        }
    }

    fn as_float(self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(f),
            #[allow(clippy::cast_precision_loss)]
            Self::Int(i) => Some(i as f64),
            // Decimal text rounds once, to the nearest `float`.
            // A `float` has at most 1024 bits.
            Self::Big(limbs) if limbs.len() > 17 => None,
            Self::Big(_) => self
                .to_string()
                .parse()
                .ok()
                .filter(|f: &f64| f.is_finite()),
            _ => None,
        }
    }

    /// The limbs of a `bigint`, which JSON writes as an integer or as a string
    /// of decimal digits.
    fn as_bigint(self) -> Option<Cow<'n, [u64]>> {
        match self {
            Self::Int(i) => Some(Cow::Owned(vec![i.cast_unsigned()])),
            Self::Big(limbs) => Some(Cow::Borrowed(limbs)),
            Self::Str(s) => decimal_limbs(s).map(Cow::Owned),
            _ => None,
        }
    }

    fn is(self, lit: &Literal) -> bool {
        match lit {
            Literal::Int(n) => self.as_int() == Some(*n),
            Literal::Bool(b) => matches!(self, Self::Bool(got) if got == *b),
            Literal::Float(text) => text
                .parse()
                .is_ok_and(|want: f64| self.as_float() == Some(want)),
            Literal::String(s) => matches!(self, Self::Str(got) if got == s),
            Literal::Bigint(n) => self.as_bigint().is_some_and(|limbs| limbs_are(&limbs, n)),
        }
    }
}

/// What an error calls the value it found.
impl fmt::Display for Scalar<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Bool(b) => fmt::Display::fmt(b, f),
            Self::Int(i) => fmt::Display::fmt(i, f),
            Self::Big(limbs) => {
                let mut text = String::new();
                write_twos_comp_decimal(limbs, &mut text);
                f.write_str(&text)
            }
            Self::Float(x) => fmt::Display::fmt(x, f),
            Self::Str(s) => fmt::Debug::fmt(s, f),
            Self::Array => f.write_str("array"),
            Self::Object => f.write_str("object"),
        }
    }
}

/// Whether canonical two's-complement `limbs` hold `n`.
fn limbs_are(limbs: &[u64], n: &BigInt) -> bool {
    let sign = if n.sign() == Sign::Minus { 0xff } else { 0 };
    let bytes = n.to_signed_bytes_le();
    let mut got = limbs.iter().flat_map(|limb| limb.to_le_bytes());
    bytes.iter().all(|b| got.next() == Some(*b)) && got.all(|b| b == sign)
}

pub(crate) fn literal_matches(node: &JsonNode, lit: &Literal) -> bool {
    Scalar::of(node).is(lit)
}

/// Whether `node` is of the JSON kind `lit` is written in, and that kind.
pub(crate) fn fits_literal_kind(node: &JsonNode, lit: &Literal) -> (bool, &'static str) {
    let scalar = Scalar::of(node);
    match lit {
        Literal::String(_) => (matches!(scalar, Scalar::Str(_)), "string"),
        Literal::Bool(_) => (matches!(scalar, Scalar::Bool(_)), "boolean"),
        Literal::Int(_) => (scalar.as_int().is_some(), "integer"),
        Literal::Float(_) => (scalar.as_float().is_some(), "number"),
        Literal::Bigint(_) => (scalar.as_bigint().is_some(), "bigint"),
    }
}

/// The variant of `en` that JSON names `text`.
pub(crate) fn enum_variant(en: ThinPtr<EnumObject>, text: &str, aliased: bool) -> Option<Value> {
    // SAFETY: enum declarations and their variants never move.
    unsafe {
        en.as_ref().variants().iter().find_map(|&variant| {
            let v = &*variant.as_ref();
            (!(aliased && v.attrs.skip) && enum_variant_json_key(v, aliased) == text)
                .then(|| enum_variant_to_value(variant))
        })
    }
}

/// The value of scalar type `ty` that `scalar` stands for. Errors go through
/// `fail`, so a caller that ignores them pays for none.
fn decode_scalar(
    w: &mut OSWorker,
    scalar: Scalar<'_>,
    ty: &Ty,
    aliased: bool,
    fail: &dyn Fn(fmt::Arguments<'_>) -> Failure,
) -> Decode<Value> {
    let expected = match ty {
        Ty::Null => match scalar {
            Scalar::Null => return Ok(Value::NULL),
            _ => "null",
        },
        Ty::Bool => match scalar {
            Scalar::Bool(b) => return Ok(Value::boolean(b)),
            _ => "boolean",
        },
        Ty::Int => match scalar.as_int() {
            Some(i) => return Ok(Value::int(i)),
            None => "integer",
        },
        Ty::Bigint => match scalar.as_bigint() {
            Some(limbs) => return Ok(w.alloc_bigint_val(&limbs)),
            None => match scalar {
                Scalar::Str(s) if s.len() > MAX_BIGINT_DECIMAL_DIGITS => {
                    return Err(fail(format_args!("integer exceeds bigint limit")));
                }
                _ => "bigint",
            },
        },
        Ty::Float => match scalar.as_float() {
            Some(f) => return Ok(Value::float(f)),
            None => "number",
        },
        Ty::String => match scalar {
            Scalar::Str(s) => return Ok(w.alloc_string_val(s)),
            _ => "string",
        },
        Ty::Literal(lit, _) => {
            if scalar.is(lit) {
                return Ok(literal_value(w, lit));
            }
            let (kind, quote, text): (_, _, &dyn fmt::Display) = match lit {
                Literal::Int(n) => ("int", '`', n),
                Literal::Bool(b) => ("bool", '`', b),
                Literal::Float(x) => ("float", '`', x),
                Literal::String(s) => ("string", '"', s),
                Literal::Bigint(n) => ("bigint", '`', n),
            };
            return Err(fail(format_args!(
                "expected literal {kind} {quote}{text}{quote}, got {scalar}"
            )));
        }
        Ty::Enum(head) | Ty::EnumVariant(head, _) => {
            let Scalar::Str(s) = scalar else {
                return Err(fail(format_args!("expected string")));
            };
            // SAFETY: an enum head points at its declaration, which never moves.
            let en = unsafe { head.declaration().cast::<EnumObject>() };
            let Some(value) = enum_variant(en, s, aliased) else {
                return Err(fail(format_args!(
                    "unknown variant `{s}` for enum `{}`",
                    // SAFETY: as above.
                    &**unsafe { en.as_ref() }.name()
                )));
            };
            if let Ty::EnumVariant(_, name) = ty
                // SAFETY: `enum_variant` returns an enum variant.
                && unsafe { &*(*value_as_raw_ptr(value).cast::<EnumVariantObject>()).name }
                    != name.as_str()
            {
                return Err(fail(format_args!(
                    "expected enum variant `{name}`, got {scalar}"
                )));
            }
            return Ok(value);
        }
        Ty::Never => return Err(fail(format_args!("cannot parse value of type `never`"))),
        _ => return Err(fail(format_args!("cannot parse JSON into type `{ty}`"))),
    };
    Err(fail(format_args!("expected {expected}")))
}

pub(crate) fn literal_value(w: &mut OSWorker, lit: &Literal) -> Value {
    match lit {
        Literal::Int(n) => Value::int(*n),
        Literal::Bool(b) => Value::boolean(*b),
        Literal::Float(text) => Value::float(text.parse().unwrap_or(f64::NAN)),
        Literal::String(s) => w.alloc_string_val(s),
        Literal::Bigint(n) => crate::ops::alloc_num_bigint(w, n),
    }
}

/// The map key of type `ty` that the JSON object key `key` spells.
fn decode_key(w: &mut OSWorker, key: &str, ty: &Ty, aliased: bool) -> Result<Value, String> {
    // A key of any type but `string` spells the scalar without quotes.
    let quoted = Scalar::Str(key);
    let limbs;
    let scalar = match ty {
        Ty::Unknown => return Ok(w.alloc_string_val(key)),
        Ty::Int | Ty::Literal(Literal::Int(_), _) => key.parse().map_or(quoted, Scalar::Int),
        Ty::Bool | Ty::Literal(Literal::Bool(_), _) => key.parse().map_or(quoted, Scalar::Bool),
        Ty::Bigint | Ty::Literal(Literal::Bigint(_), _) => match decimal_limbs(key) {
            Some(parsed) => {
                limbs = parsed;
                Scalar::Big(&limbs)
            }
            None => quoted,
        },
        Ty::TypeAlias(head) => {
            // `is_key_type` refused aliases that contain themselves.
            let Some(definition) = alias_definition(w, head) else {
                return Err("unsupported JSON map key type `json`".to_owned());
            };
            return decode_key(w, key, definition, aliased);
        }
        Ty::Union(members) => {
            let mut last = String::new();
            for member in members {
                match decode_key(w, key, member, aliased) {
                    Ok(value) => return Ok(value),
                    Err(e) => last = e,
                }
            }
            return Err(format!("key `{key}` did not match union key type ({last})"));
        }
        _ => quoted,
    };
    let kind = match ty {
        Ty::Int => "integer",
        Ty::Bool => "boolean",
        Ty::Bigint => "bigint",
        _ => "",
    };
    if !kind.is_empty() && matches!(scalar, Scalar::Str(_)) {
        return Err(format!("expected {kind} map key, got `{key}`"));
    }
    decode_scalar(w, scalar, ty, aliased, &|message| {
        Some(Box::new(DecodeErr::new(message.to_string())))
    })
    .map_err(|e| e.map_or_else(String::new, |e| e.message))
}

/// The key of a `map<ty, _>` that the JSON object key `key` spells. Refuses a
/// key that hashes itself: [`map_set_decoded`] cannot call the hook, and no
/// lookup would find the key without it.
fn decode_map_key(
    w: &mut OSWorker,
    key: &str,
    ty: &Ty,
    aliased: bool,
    extras: Option<&DecodeExtras>,
) -> Result<Value, String> {
    let value = decode_key(w, key, ty, aliased)?;
    if extras.is_some_and(|extras| (extras.has_custom_hash)(w, value)) {
        return Err("a map key with its own `baml.ops.Equals` cannot be read from JSON".to_owned());
    }
    Ok(value)
}

// ============================================================================
// Containers
// ============================================================================

pub(crate) fn type_value(w: &mut OSWorker, ty: &Ty) -> Value {
    let ptr = realized_ty_to_type_ptr(w, ty);
    // SAFETY: `ptr` is a live `TypeObject`.
    unsafe { Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>()) }
}

fn type_ptr_at(w: &OSWorker, root: usize) -> ThinPtr<TypeObject> {
    // SAFETY: `root` holds a value `type_value` made, whose pointer is not null.
    unsafe {
        ThinPtr::from_addr(NonNull::new_unchecked(
            value_as_raw_ptr(w.get_root(root)).cast(),
        ))
    }
}

/// An empty `map<key, value>` with room for `cap` entries.
pub(crate) fn new_map(w: &mut OSWorker, cap: usize, key: &Ty, value: &Ty) -> Value {
    let mark = w.root_mark();
    let key = type_value(w, key);
    let r_key = w.push_root(key);
    let value = realized_ty_to_type_ptr(w, value);
    let map = w.alloc_map_val(cap, type_ptr_at(w, r_key), value);
    w.pop_roots_to(mark);
    map
}

/// A tuple of the values in the roots from `first` on, one per type.
pub(crate) fn new_tuple(w: &mut OSWorker, first: usize, tys: &[Ty]) -> Value {
    let mark = w.root_mark();
    for ty in tys {
        let ty = type_value(w, ty);
        w.push_root(ty);
    }
    let pairs: Vec<_> = (0..tys.len())
        .map(|i| (type_ptr_at(w, mark + i), w.get_root(first + i)))
        .collect();
    let tuple = w.alloc_tuple_val(&pairs);
    w.pop_roots_to(mark);
    tuple
}

/// A new instance of `class` with its type arguments set, in a new root slot.
pub(crate) fn new_instance(
    w: &mut OSWorker,
    class: ThinPtr<ClassObject>,
    type_args: &[Ty],
) -> usize {
    // SAFETY: class declarations never move.
    let instance = unsafe { w.alloc_instance_val(class) };
    let root = w.push_root(instance);
    // SAFETY: as above.
    for i in 0..usize::from(unsafe { *class.as_ref().type_args() }) {
        let arg = type_value(w, type_args.get(i).unwrap_or(&Ty::Unknown));
        store_slot(w, root, i, arg);
    }
    root
}

/// Stores `value` in slot `slot` (type arguments first) of a rooted instance.
pub(crate) fn store_slot(w: &OSWorker, r_instance: usize, slot: usize, value: Value) {
    let instance = value_as_raw_ptr(w.get_root(r_instance));
    // SAFETY: the root holds an instance with at least `slot + 1` slots.
    let slot = unsafe { &*instance_slots_ptr(instance).add(slot) };
    w.heap().store_slot(w.no_gc(), slot, value);
}

pub(crate) fn store_tuple_element(w: &OSWorker, tuple: Value, index: usize, value: Value) {
    // SAFETY: `tuple` is a tuple with more than `index` elements that no BAML
    // code has seen yet.
    let slot = unsafe { &mut *tuple_data_ptr(value_as_raw_ptr(tuple)).add(index) };
    let ty = slot.ty;
    w.heap().store_tuple_slot(w.no_gc(), slot, ty, value);
}

/// Whether a class decode reads `field` from a JSON key of its own.
pub(crate) fn has_json_key(field: &ClassField, aliased: bool) -> bool {
    !(field.attrs.json_flatten || (aliased && field.attrs.skip))
}

/// The value under `key`, which usually stands at `hint`.
fn entry<'n>(entries: &'n [(String, JsonNode)], key: &str, hint: usize) -> Option<&'n JsonNode> {
    match entries.get(hint) {
        Some((k, value)) if k == key => Some(value),
        _ => JsonNode::object_get(entries, key),
    }
}

// ============================================================================
// Decoder
// ============================================================================

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Decode, leaving holes for overrides.
    Decode,
    /// See whether a union member fits by shape alone. Errors carry no reason.
    Probe,
    /// Repeat a failed probe for its reason.
    Explain,
}

/// Each member of a union gives its own reason, which can hold those of unions
/// inside: twice as many at each level if two members share a recursive type.
const MAX_EXPLAINED_UNIONS: usize = 200;

/// One decode of a [`JsonNode`] tree.
#[allow(clippy::struct_excessive_bools)]
struct Decoder<'n> {
    aliased: bool,
    /// The next class or enum decodes by shape even if it has an override.
    skip_override: bool,
    /// When `true` (used by speculative [`TextDecoder::through_node`]), refuse to
    /// allocate any `baml.Drop` class so the caller falls back to the non-speculative
    /// decoder without creating phantom droppable instances.
    forbid_drop_hook: bool,
    extras: Option<&'static DecodeExtras>,
    mode: Mode,
    /// From the root to the current value.
    path: Vec<Step<'n>>,
    /// How much of `path` an error leaves out: the way to the union being explained.
    path_base: usize,
    alias_steps: usize,
    /// A probe passed a type with an override.
    saw_override: bool,
    /// Where the outermost union being probed is in `path`.
    probe_base: usize,
    /// Values inside that union that do not decode as a class or an alias,
    /// one of which every recursive type goes through. Union members that share
    /// one would each try the same value again, and so on at every level below.
    misfits: BTreeSet<(*const JsonNode, usize)>,
    /// Generic classes in `misfits`, which goes by their index here.
    instantiations: Vec<Ty>,
    /// How many unions were explained.
    explained: usize,
    /// The value just decoded is a hole for the last deferred call.
    hole: bool,
    deferred: Deferred,
}

impl<'n> Decoder<'n> {
    #[cold]
    fn fail(&self, message: fmt::Arguments<'_>) -> Failure {
        (self.mode != Mode::Probe).then(|| {
            Box::new(DecodeErr {
                message: message.to_string(),
                path: render_path(&self.path[self.path_base..]),
                fatal: false,
            })
        })
    }

    #[cold]
    fn too_deep<T>(&self) -> Decode<T> {
        self.fatal(MAX_NESTING_MSG.to_owned())
    }

    #[cold]
    fn missing_extras<T>(&self, what: &str) -> Decode<T> {
        self.fatal(format!(
            "{what} needs a part of the JSON decoder this program leaves out"
        ))
    }

    /// An error that no union member hides.
    fn fatal<T>(&self, message: String) -> Decode<T> {
        Err(Some(Box::new(DecodeErr {
            message,
            path: render_path(&self.path),
            fatal: true,
        })))
    }

    /// Decodes a value one `step` inside the current one.
    fn child(
        &mut self,
        w: &mut OSWorker,
        step: Step<'n>,
        node: &'n JsonNode,
        ty: &Ty,
    ) -> Decode<Value> {
        self.path.push(step);
        let steps = std::mem::take(&mut self.alias_steps);
        let value = self.decode(w, node, ty)?;
        self.alias_steps = steps;
        self.path.pop();
        Ok(value)
    }

    /// Decodes `node` as `ty`. On an error the roots and `path` are left as
    /// they are: whoever handles it restores them.
    fn decode(&mut self, w: &mut OSWorker, node: &'n JsonNode, ty: &Ty) -> Decode<Value> {
        if self.path.len() > MAX_RECURSION_DEPTH {
            return self.too_deep();
        }
        if self.mode != Mode::Probe || self.path.len() == self.probe_base {
            return self.decode_unseen(w, node, ty);
        }
        let id = match ty {
            Ty::TypeAlias(head) => head.declaration().addr().addr().get(),
            Ty::Class(head, type_args) if type_args.is_empty() => {
                head.declaration().addr().addr().get()
            }
            Ty::Class(..) => match self.instantiations.iter().position(|known| known == ty) {
                Some(id) => id,
                None => {
                    self.instantiations.push(ty.clone());
                    self.instantiations.len() - 1
                }
            },
            _ => return self.decode_unseen(w, node, ty),
        };
        let misfit = (std::ptr::from_ref(node), id);
        if self.misfits.contains(&misfit) {
            return Err(None);
        }
        let result = self.decode_unseen(w, node, ty);
        if matches!(result, Err(None)) {
            self.misfits.insert(misfit);
        }
        result
    }

    /// [`Self::decode`] without a look at `misfits`.
    fn decode_unseen(&mut self, w: &mut OSWorker, node: &'n JsonNode, ty: &Ty) -> Decode<Value> {
        match ty {
            Ty::Unknown => Ok(node.to_baml_json(w)),
            Ty::TypeAlias(head) => {
                let Some(definition) = alias_definition(w, head) else {
                    return Ok(node.to_baml_json(w));
                };
                self.alias_steps += 1;
                if self.alias_steps > MAX_ALIAS_STEPS {
                    return self.too_deep();
                }
                let value = self.decode(w, node, definition)?;
                self.alias_steps -= 1;
                Ok(value)
            }
            Ty::Class(head, type_args) => self.class(w, node, head, type_args),
            Ty::Union(members) => self.union(w, node, members),
            Ty::List(element) => self.list(w, node, element),
            Ty::Map { key, value } => self.map(w, node, key, value),
            Ty::Tuple(elements) => self.tuple(w, node, elements),
            _ => {
                let skip = std::mem::take(&mut self.skip_override);
                if let Ty::Enum(head) = ty
                    && !skip
                    && let Some(extras) = self.extras
                    // SAFETY: an enum head points at its declaration.
                    && let Some(target) = (extras.enum_override)(w, unsafe {
                        head.declaration().cast::<EnumObject>()
                    })
                    && self.defer(w, node, extras, target)
                {
                    return Ok(Value::NULL);
                }
                decode_scalar(w, Scalar::of(node), ty, self.aliased, &|m| self.fail(m))
            }
        }
    }

    /// Leaves the current value to an override. Returns `false` while looking
    /// for the union member that fits, which goes by shape.
    fn defer(
        &mut self,
        w: &mut OSWorker,
        node: &JsonNode,
        extras: &DecodeExtras,
        target: Override,
    ) -> bool {
        if self.mode != Mode::Decode {
            self.saw_override = true;
            return false;
        }
        (extras.defer)(&mut self.deferred, w, node, target, render_path(&self.path));
        self.hole = true;
        true
    }

    /// If the value just decoded is a hole, says that it is `hole` of the
    /// container in `root`.
    #[inline]
    fn place(&mut self, w: &mut OSWorker, root: usize, hole: impl FnOnce() -> Hole) {
        if std::mem::take(&mut self.hole)
            && let Some(extras) = self.extras
        {
            let last = self.deferred.calls.len() - 1;
            (extras.place)(&mut self.deferred, w, last, root, hole());
        }
    }

    fn list(&mut self, w: &mut OSWorker, node: &'n JsonNode, element: &Ty) -> Decode<Value> {
        self.skip_override = false;
        let JsonNode::Array(items) = node else {
            return Err(self.fail(format_args!(
                "expected JSON array, got {}",
                Scalar::of(node)
            )));
        };
        let ty = realized_ty_to_type_ptr(w, element);
        let array = w.alloc_array_val(items.len(), ty);
        let root = w.push_root(array);
        for (i, item) in items.iter().enumerate() {
            let value = match self.child(w, Step::Index(i), item, element) {
                Ok(v) => v,
                Err(e) => {
                    let partial = w.get_root(root);
                    unsafe { drop_partial_array_elems(w, partial) };
                    w.pop_roots_to(root);
                    return Err(e);
                }
            };
            // SAFETY: `root` holds the array.
            unsafe { array_push(w, w.get_root(root), value) };
            self.place(w, root, || Hole::Element(i));
        }
        let array = w.get_root(root);
        w.pop_roots_to(root);
        Ok(array)
    }

    fn tuple(&mut self, w: &mut OSWorker, node: &'n JsonNode, elements: &[Ty]) -> Decode<Value> {
        self.skip_override = false;
        let JsonNode::Array(items) = node else {
            return Err(self.fail(format_args!(
                "expected JSON array for tuple, got {}",
                Scalar::of(node)
            )));
        };
        if items.len() != elements.len() {
            return Err(self.fail(format_args!(
                "tuple length mismatch: expected {}, got {}",
                elements.len(),
                items.len()
            )));
        }
        let mark = w.root_mark();
        let mut holes = Vec::new();
        for (i, (item, ty)) in items.iter().zip(elements).enumerate() {
            let value = match self.child(w, Step::Index(i), item, ty) {
                Ok(v) => v,
                Err(e) => {
                    let count = w.root_mark() - mark;
                    for j in (0..count).rev() {
                        let elem = w.get_root(mark + j);
                        OwnedValue::new(elem).drop_with(&mut worker_drop_sink(w));
                    }
                    w.pop_roots_to(mark);
                    return Err(e);
                }
            };
            w.push_root(value);
            if std::mem::take(&mut self.hole) {
                holes.push((self.deferred.calls.len() - 1, i));
            }
        }
        let tuple = new_tuple(w, mark, elements);
        w.pop_roots_to(mark);
        if let Some(extras) = self.extras
            && !holes.is_empty()
        {
            let root = w.push_root(tuple);
            for (call, i) in holes {
                (extras.place)(&mut self.deferred, w, call, root, Hole::TupleElement(i));
            }
            let tuple = w.get_root(root);
            w.pop_roots_to(mark);
            return Ok(tuple);
        }
        Ok(tuple)
    }

    fn map(&mut self, w: &mut OSWorker, node: &'n JsonNode, key: &Ty, value: &Ty) -> Decode<Value> {
        self.skip_override = false;
        if !is_key_type(w, key) {
            return Err(self.fail(format_args!(
                "JSON object keys must be string, int, bigint, bool, or enum"
            )));
        }
        let JsonNode::Object(entries) = node else {
            return Err(self.fail(format_args!(
                "expected JSON object for map, got {}",
                Scalar::of(node)
            )));
        };
        let map = new_map(w, entries.len(), key, value);
        let root = w.push_root(map);
        for (name, item) in entries {
            let decoded = match decode_map_key(w, name, key, self.aliased, self.extras) {
                Ok(decoded) => decoded,
                Err(message) => {
                    unsafe { drop_partial_map_entries(w, root) };
                    w.pop_roots_to(root);
                    self.path.push(Step::Key(name));
                    return Err(self.fail(format_args!("{message}")));
                }
            };
            let r_key = w.push_root(decoded);
            let decoded = match self.child(w, Step::Key(name), item, value) {
                Ok(v) => v,
                Err(e) => {
                    let cur_key = w.get_root(r_key);
                    OwnedValue::new(cur_key).drop_with(&mut worker_drop_sink(w));
                    unsafe { drop_partial_map_entries(w, root) };
                    w.pop_roots_to(root);
                    return Err(e);
                }
            };
            // SAFETY: `root` holds the map.
            let replaced = unsafe { map_set_decoded(w, root, w.get_root(r_key), decoded) };
            if replaced && !self.deferred.calls.is_empty() {
                if let Some(extras) = self.extras {
                    (extras.replaced)(&mut self.deferred, w, root, r_key);
                }
            }
            self.place(w, root, || Hole::Entry(r_key));
            w.pop_roots_to(root + 1);
        }
        let map = w.get_root(root);
        w.pop_roots_to(root);
        Ok(map)
    }

    fn class(
        &mut self,
        w: &mut OSWorker,
        node: &'n JsonNode,
        head: &TypeHead,
        type_args: &[Ty],
    ) -> Decode<Value> {
        let (class, cls) = class_of(head);
        if !std::mem::take(&mut self.skip_override)
            && let Some(extras) = self.extras
            && let Some(target) = (extras.class_override)(w, class, type_args)
            && self.defer(w, node, extras, target)
        {
            return Ok(Value::NULL);
        }
        if cls.kind().contains(ClassKind::RUST) {
            return Err(self.fail(format_args!(
                "cannot decode JSON into native class `{}`",
                &**cls.name()
            )));
        }
        let JsonNode::Object(entries) = node else {
            return Err(self.fail(format_args!(
                "expected JSON object for class `{}`, got {}",
                &**cls.name(),
                Scalar::of(node)
            )));
        };
        if self.forbid_drop_hook && cls.drop_hook().get().is_some() {
            return self.fatal("drop class uses non-speculative decoder".to_owned());
        }
        let fields = cls.fields();
        let first_slot = usize::from(*cls.type_args());
        let is_fallback = fields.iter().any(|f| f.attrs.json_fallback);
        let root = new_instance(w, class, type_args);
        let fill_result: Decode<()> = (|| {
            for (i, field) in fields.iter().enumerate() {
                let slot = first_slot + i;
                let value = if is_fallback {
                    if field.attrs.json_fallback {
                        node.to_baml_json(w)
                    } else {
                        let ty = field_type(w, &field.ty, type_args);
                        match self.empty_value(w, &ty)? {
                            Some(empty) => empty,
                            None => {
                                return Err(self.fail(format_args!(
                                    "fallback class `{}` field `{}` has no default value",
                                    &**cls.name(),
                                    &*field.name
                                )));
                            }
                        }
                    }
                } else if field.attrs.json_flatten {
                    let claimed = |key: &str| {
                        fields.iter().any(|f| {
                            has_json_key(f, self.aliased) && field_json_key(f, self.aliased) == key
                        })
                    };
                    object_to_baml_json(w, entries.iter().filter(|(key, _)| !claimed(key)))
                } else if self.aliased && field.attrs.skip {
                    let ty = field_type(w, &field.ty, type_args);
                    match self.empty_value(w, &ty)? {
                        Some(empty) => empty,
                        None => {
                            self.path.push(Step::Field(&field.name));
                            return Err(self.fail(format_args!(
                                "field `{}.{}` is `@sap.Skip`, so JSON leaves it out, and its type has no empty value to hold",
                                head.head_display_name(),
                                &*field.name
                            )));
                        }
                    }
                } else {
                    let key = field_json_key(field, self.aliased);
                    let ty = field_type(w, &field.ty, type_args);
                    match entry(entries, key, i) {
                        Some(value) => self.child(w, Step::Field(key), value, &ty)?,
                        None if accepts_null(w, &ty) => Value::NULL,
                        None => {
                            return Err(self.fail(format_args!("missing required field `{key}`")));
                        }
                    }
                };
                store_slot(w, root, slot, value);
                self.place(w, root, || Hole::Slot(slot));
            }
            Ok(())
        })();
        if let Err(e) = fill_result {
            let partial = w.get_root(root);
            unsafe { drop_partial_class_fields(w, class, partial) };
            w.pop_roots_to(root);
            return Err(e);
        }
        let instance = w.get_root(root);
        w.pop_roots_to(root);
        Ok(instance)
    }

    fn empty_value(&self, w: &mut OSWorker, ty: &Ty) -> Decode<Option<Value>> {
        match self.extras {
            Some(extras) => Ok((extras.empty_value)(w, ty)),
            None => self.missing_extras("a field JSON leaves out"),
        }
    }

    /// `null` if a member takes it, the member a tag selects, or else the first
    /// member by rank that decodes. An override does not run until its member
    /// is chosen by shape.
    fn union(&mut self, w: &mut OSWorker, node: &'n JsonNode, members: &[Ty]) -> Decode<Value> {
        self.skip_override = false;
        if members.is_empty() {
            return Err(self.fail(format_args!("empty union type")));
        }
        if matches!(node, JsonNode::Null) && members.iter().any(|m| accepts_null(w, m)) {
            return Ok(Value::NULL);
        }
        let mut non_null = members.iter().filter(|m| !m.is_null());
        if let (Some(only), None) = (non_null.next(), non_null.next())
            && members.len() > 1
        {
            return self.decode(w, node, only);
        }
        if let Some(extras) = self.extras
            && let Some(chosen) = (extras.tagged_member)(w, node, members, self.aliased)
        {
            return match chosen {
                Ok(member) => self.decode(w, node, &member),
                Err(e) => Err(self.located(e)),
            };
        }
        let mode = std::mem::replace(&mut self.mode, Mode::Probe);
        if mode != Mode::Probe {
            self.probe_base = self.path.len();
            self.misfits.clear();
        }
        let saw_override = std::mem::take(&mut self.saw_override);
        for index in rank_members(w, node, members, self.aliased) {
            let member = &members[index];
            if let Some(value) = self.attempt(w, node, member)? {
                self.mode = mode;
                let has_override = std::mem::replace(&mut self.saw_override, saw_override);
                if mode == Mode::Decode && has_override {
                    OwnedValue::new(value).drop_with(&mut worker_drop_sink(w));
                    return self.decode(w, node, member);
                }
                self.saw_override |= has_override;
                return Ok(value);
            }
            self.saw_override = false;
        }
        self.mode = mode;
        self.saw_override = saw_override;
        if mode == Mode::Probe {
            return Err(None);
        }
        Err(self.explain(w, node, members)?)
    }

    /// Decodes `node` as a union member, undoing everything if it does not fit.
    fn attempt(
        &mut self,
        w: &mut OSWorker,
        node: &'n JsonNode,
        member: &Ty,
    ) -> Decode<Option<Value>> {
        let (roots, path, alias_steps) = (w.root_mark(), self.path.len(), self.alias_steps);
        match self.decode(w, node, member) {
            Ok(value) => Ok(Some(value)),
            Err(Some(e)) if e.fatal => Err(Some(e)),
            Err(_) => {
                w.pop_roots_to(roots);
                self.path.truncate(path);
                self.alias_steps = alias_steps;
                Ok(None)
            }
        }
    }

    /// Puts the current path before the one in `e`.
    #[cold]
    fn located(&self, mut e: DecodeErr) -> Failure {
        (self.mode != Mode::Probe).then(|| {
            if !e.fatal {
                e.path = render_path(&self.path[self.path_base..]) + &e.path;
            }
            Box::new(e)
        })
    }

    /// Why no member of a union took `node`: each member's own reason.
    #[cold]
    fn explain(&mut self, w: &mut OSWorker, node: &'n JsonNode, members: &[Ty]) -> Decode<Failure> {
        self.explained += 1;
        if self.explained > MAX_EXPLAINED_UNIONS {
            return Ok(self.fail(format_args!("no union member matched")));
        }
        let impossible = self.extras.map_or_else(Vec::new, |extras| {
            (extras.impossible_members)(w, members, self.aliased)
        });
        let mode = std::mem::replace(&mut self.mode, Mode::Explain);
        let (roots, path, base) = (w.root_mark(), self.path.len(), self.path_base);
        let (alias_steps, saw_override) = (self.alias_steps, self.saw_override);
        let mut misfits = Vec::new();
        for (index, member) in members.iter().enumerate() {
            if impossible.iter().any(|(i, _)| *i == index) {
                continue;
            }
            self.path_base = path;
            let result = self.decode(w, node, member);
            match result {
                Ok(val) => {
                    OwnedValue::new(val).drop_with(&mut worker_drop_sink(w));
                }
                Err(Some(e)) => {
                    if e.fatal {
                        return Err(Some(e));
                    }
                    misfits.push((member, *e));
                }
                Err(None) => {}
            }
            w.pop_roots_to(roots);
            self.path.truncate(path);
            self.path_base = base;
            self.alias_steps = alias_steps;
        }
        self.mode = mode;
        self.saw_override = saw_override;

        let note = if impossible.is_empty() {
            String::new()
        } else {
            let reasons: Vec<_> = impossible.into_iter().map(|(_, reason)| reason).collect();
            format!(" ({})", reasons.join("; "))
        };
        let e = match misfits.len() {
            0 => DecodeErr::new(format!("no union member can come from JSON{note}")),
            1 => {
                let (_, mut e) = misfits.remove(0);
                e.message += &note;
                e
            }
            _ => {
                let mut message = String::from("no union member matched: ");
                for (i, (member, e)) in misfits.iter().enumerate() {
                    use fmt::Write as _;
                    let separator = if i == 0 { "" } else { "; " };
                    let _ = write!(message, "{separator}`{member}`: {}", e.message);
                    if !e.path.is_empty() {
                        let _ = write!(message, " at `{}`", e.path);
                    }
                }
                DecodeErr::new(message + &note)
            }
        };
        Ok(self.located(e))
    }
}

// ============================================================================
// Union ranking
// ============================================================================

/// How well a union member suits the kind of a JSON value. The order is the
/// preference: a member more specific than another comes later.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Fit {
    /// Takes any JSON.
    Any,
    Rank(u8),
    /// An object: by how many of its keys the member reads.
    Keys,
}

fn is_any_member(w: &OSWorker, ty: &Ty) -> bool {
    let is_any = |ty: &Ty| match ty {
        Ty::Unknown => true,
        Ty::TypeAlias(head) => alias_definition(w, head).is_none(),
        _ => false,
    };
    is_any(ty) || matches!(ty, Ty::Map { value, .. } if is_any(value))
}

/// How `ty` suits the kind of `node`, or `None` if it cannot hold that kind.
pub(crate) fn member_fit(
    w: &OSWorker,
    ty: &Ty,
    node: &JsonNode,
    within: &mut Vec<usize>,
) -> Option<Fit> {
    if is_any_member(w, ty) {
        return Some(Fit::Any);
    }
    let scalar = Scalar::of(node);
    let number = matches!(scalar, Scalar::Int(_) | Scalar::Big(_) | Scalar::Float(_));
    let string = matches!(scalar, Scalar::Str(_));
    let (fits, rank) = match ty {
        Ty::Null => (matches!(scalar, Scalar::Null), 0),
        Ty::Bool => (matches!(scalar, Scalar::Bool(_)), 0),
        Ty::Float => (number, 0),
        Ty::Bigint => (number || string, u8::from(number)),
        Ty::Int => (number, 2),
        Ty::String => (string, 0),
        Ty::Enum(_) => (string, 1),
        Ty::EnumVariant(..) => (string, 2),
        Ty::Literal(lit, _) => match lit {
            Literal::Bool(_) => (matches!(scalar, Scalar::Bool(_)), 1),
            Literal::Int(_) | Literal::Float(_) => (number, 3),
            Literal::Bigint(_) => (number || string, 3),
            Literal::String(_) => (string, 2),
        },
        Ty::List(_) => (matches!(scalar, Scalar::Array), 0),
        Ty::Tuple(_) => (matches!(scalar, Scalar::Array), 1),
        Ty::Class(..) | Ty::Map { .. } | Ty::Interface(..) => {
            return matches!(scalar, Scalar::Object).then_some(Fit::Keys);
        }
        Ty::Union(members) => {
            return members
                .iter()
                .filter_map(|m| member_fit(w, m, node, within))
                .max();
        }
        Ty::TypeAlias(head) => {
            return through_alias(w, head, within, None, None, |def, within| {
                member_fit(w, def, node, within)
            });
        }
        _ => return None,
    };
    fits.then_some(Fit::Rank(rank))
}

/// How many of the keys in `entries` a decode as `ty` would read.
fn keys_read(
    w: &OSWorker,
    ty: &Ty,
    entries: &[(String, JsonNode)],
    aliased: bool,
    within: &mut Vec<usize>,
) -> usize {
    if is_any_member(w, ty) {
        return 0;
    }
    match ty {
        Ty::Map { .. } => entries.len(),
        Ty::Class(head, _) => {
            let (_, cls) = class_of(head);
            let fields = cls.fields();
            if fields.iter().any(|f| f.attrs.json_fallback) {
                return 0;
            }
            let reads = |f: &ClassField, key: &str| {
                has_json_key(f, aliased) && field_json_key(f, aliased) == key
            };
            (0..fields.len())
                .filter(|&i| {
                    let key = field_json_key(&fields[i], aliased);
                    reads(&fields[i], key)
                        && !fields[..i].iter().any(|f| reads(f, key))
                        && entry(entries, key, i).is_some()
                })
                .count()
        }
        Ty::Union(members) => members
            .iter()
            .map(|m| keys_read(w, m, entries, aliased, within))
            .max()
            .unwrap_or(0),
        Ty::TypeAlias(head) => through_alias(w, head, within, 0, 0, |def, within| {
            keys_read(w, def, entries, aliased, within)
        }),
        _ => 0,
    }
}

/// The indices of the members that can hold the kind of `node`, best first and
/// in declaration order where they tie.
fn rank_members(w: &OSWorker, node: &JsonNode, members: &[Ty], aliased: bool) -> Vec<usize> {
    let mut within = Vec::new();
    let mut ranked: Vec<(usize, usize)> = Vec::with_capacity(members.len());
    for (index, member) in members.iter().enumerate() {
        let score = match (member_fit(w, member, node, &mut within), node) {
            (None, _) => continue,
            (Some(Fit::Any), _) => 0,
            (Some(Fit::Rank(rank)), _) => 1 + usize::from(rank),
            (Some(Fit::Keys), JsonNode::Object(entries)) => {
                1 + keys_read(w, member, entries, aliased, &mut within)
            }
            (Some(Fit::Keys), _) => 1,
        };
        // Insertion keeps ties in order, and unions are short.
        let at = ranked
            .iter()
            .take_while(|(_, other)| *other >= score)
            .count();
        ranked.insert(at, (index, score));
    }
    ranked.into_iter().map(|(index, _)| index).collect()
}

// ============================================================================
// Entry points
// ============================================================================

/// The type a null-able type pointer stands for: no type means any JSON.
///
/// # Safety
/// `ty` is null or points to a `TypeObject` that does not move while borrowed.
pub(crate) unsafe fn ty_at<'a>(ty: *const TypeObject) -> &'a Ty {
    // SAFETY: the caller's contract.
    unsafe { ty.as_ref() }.map_or(&Ty::Unknown, |ty| &ty.ty)
}

/// Decodes `node` as `ty`. Where the value has holes, the second result lists
/// the calls that fill them; the caller pops the root they use.
///
/// An error can come with calls too: they are of values before the one that
/// does not decode, and an override that throws there is reported first.
pub(crate) fn decode_node(
    w: &mut OSWorker,
    node: &JsonNode,
    ty: &Ty,
    opts: JsonReadOpts,
    extras: Option<&'static DecodeExtras>,
) -> (Result<Value, DecodeErr>, Deferred) {
    decode_node_inner(w, node, ty, opts, extras, false)
}

fn decode_node_inner(
    w: &mut OSWorker,
    node: &JsonNode,
    ty: &Ty,
    opts: JsonReadOpts,
    extras: Option<&'static DecodeExtras>,
    forbid_drop_hook: bool,
) -> (Result<Value, DecodeErr>, Deferred) {
    let r_pool = w.push_root(Value::NULL);
    let mut decoder = Decoder {
        aliased: opts.aliased,
        skip_override: opts.skip_top_custom_hook,
        forbid_drop_hook,
        extras,
        mode: Mode::Decode,
        path: Vec::new(),
        path_base: 0,
        alias_steps: 0,
        saw_override: false,
        probe_base: 0,
        misfits: BTreeSet::new(),
        instantiations: Vec::new(),
        explained: 0,
        hole: false,
        deferred: Deferred {
            keyed: BTreeMap::new(),
            calls: Vec::new(),
            r_pool,
        },
    };
    let result = decoder.decode(w, node, ty).map_err(|e| {
        w.pop_roots_to(r_pool + 1);
        e.map_or_else(|| DecodeErr::new("value does not decode"), |e| *e)
    });
    (result, decoder.deferred)
}

// ============================================================================
// Straight from text
// ============================================================================

/// Decodes JSON text without building its tree, or returns `None` if that takes
/// more than reading it once: a union, an override, or any error. [`decode_node`]
/// then has the answer. What this does return is what `decode_node` would.
pub(crate) fn decode_text(
    w: &mut OSWorker,
    text: &str,
    ty: &Ty,
    opts: JsonReadOpts,
    extras: &'static DecodeExtras,
) -> Option<Value> {
    let mark = w.root_mark();
    let mut decoder = TextDecoder {
        scan: Scanner::new(text),
        aliased: opts.aliased,
        extras,
        distinct: Vec::new(),
    };
    let value = (!opts.skip_top_custom_hook)
        .then(|| decoder.value(w, ty, 0))
        .flatten()
        .filter(|_| decoder.scan.end().is_ok());
    w.pop_roots_to(mark);
    value
}

struct TextDecoder<'t> {
    scan: Scanner<'t>,
    aliased: bool,
    extras: &'static DecodeExtras,
    /// Classes met so far whose fields all read different keys.
    distinct: Vec<NonNull<()>>,
}

impl TextDecoder<'_> {
    fn value(&mut self, w: &mut OSWorker, ty: &Ty, alias_steps: usize) -> Option<Value> {
        let first = self.scan.peek()?;
        match ty {
            Ty::Unknown => Some(self.scan.whole_node()?.to_baml_json(w)),
            Ty::TypeAlias(head) => match alias_definition(w, head) {
                Some(definition) if alias_steps < MAX_ALIAS_STEPS => {
                    self.value(w, definition, alias_steps + 1)
                }
                Some(_) => None,
                None => Some(self.scan.whole_node()?.to_baml_json(w)),
            },
            Ty::Union(members) => {
                let mut non_null = members.iter().filter(|m| !m.is_null());
                match (non_null.next(), non_null.next()) {
                    (Some(_), None) if members.len() > 1 && first == b'n' => {
                        self.scan.word("null").ok()?;
                        Some(Value::NULL)
                    }
                    (Some(only), None) if members.len() > 1 => self.value(w, only, alias_steps),
                    _ => self.through_node(w, ty),
                }
            }
            Ty::List(element) if first == b'[' => {
                let ty = realized_ty_to_type_ptr(w, element);
                let array = w.alloc_array_val(0, ty);
                let root = w.push_root(array);
                self.scan.open().ok()?;
                let mut first = true;
                while self.scan.next_element(first).ok()? {
                    first = false;
                    let value = self.value(w, element, 0)?;
                    // SAFETY: `root` holds the array.
                    unsafe { array_push(w, w.get_root(root), value) };
                }
                let array = w.get_root(root);
                w.pop_roots_to(root);
                Some(array)
            }
            Ty::Map { key, value } if first == b'{' && is_key_type(w, key) => {
                let map = new_map(w, 0, key, value);
                let root = w.push_root(map);
                self.scan.open().ok()?;
                let mut first = true;
                while let Some(name) = self.scan.next_key(first).ok()? {
                    first = false;
                    let name =
                        decode_map_key(w, &name, key, self.aliased, Some(self.extras)).ok()?;
                    let r_key = w.push_root(name);
                    let decoded = self.value(w, value, 0)?;
                    // SAFETY: `root` holds the map.
                    let replaced = unsafe { map_set_decoded(w, root, w.get_root(r_key), decoded) };
                    // `1` and `01` are one key but two in a tree, which keeps
                    // the place of the first of each.
                    if replaced && !matches!(key.as_ref(), Ty::String) {
                        return None;
                    }
                    w.pop_roots_to(r_key);
                }
                let map = w.get_root(root);
                w.pop_roots_to(root);
                Some(map)
            }
            Ty::Class(head, type_args) if first == b'{' => self.class(w, ty, head, type_args),
            Ty::Tuple(_) => self.through_node(w, ty),
            _ => {
                if let Ty::Enum(head) = ty
                    // SAFETY: an enum head points at its declaration.
                    && (self.extras.enum_override)(w, unsafe {
                        head.declaration().cast::<EnumObject>()
                    })
                    .is_some()
                {
                    return None;
                }
                let (text, limbs);
                let scalar = match first {
                    b'n' => {
                        self.scan.word("null").ok()?;
                        Scalar::Null
                    }
                    b't' => {
                        self.scan.word("true").ok()?;
                        Scalar::Bool(true)
                    }
                    b'f' => {
                        self.scan.word("false").ok()?;
                        Scalar::Bool(false)
                    }
                    b'"' => {
                        text = self.scan.string().ok()?;
                        Scalar::Str(&text)
                    }
                    b'-' | b'0'..=b'9' => match self.scan.number().ok()? {
                        Num::Int(i) => Scalar::Int(i),
                        Num::Float(f) => Scalar::Float(f),
                        Num::Big(digits) => {
                            limbs = decimal_limbs(digits)?;
                            Scalar::Big(&limbs)
                        }
                        Num::Overflow => return None,
                    },
                    _ => return None,
                };
                decode_scalar(w, scalar, ty, self.aliased, &|_| None).ok()
            }
        }
    }

    /// Reads a value as a tree and decodes that.
    fn through_node(&mut self, w: &mut OSWorker, ty: &Ty) -> Option<Value> {
        let node = self.scan.whole_node()?;
        let opts = JsonReadOpts {
            aliased: self.aliased,
            skip_top_custom_hook: false,
        };
        let (value, deferred) = decode_node_inner(w, &node, ty, opts, Some(self.extras), true);
        w.pop_roots_to(deferred.r_pool);
        value.ok().filter(|_| deferred.calls.is_empty())
    }

    fn class(
        &mut self,
        w: &mut OSWorker,
        ty: &Ty,
        head: &TypeHead,
        type_args: &[Ty],
    ) -> Option<Value> {
        let (class, cls) = class_of(head);
        let fields = cls.fields();
        if (self.extras.class_override)(w, class, type_args).is_some()
            || cls.kind().contains(ClassKind::RUST)
            || cls.drop_hook().get().is_some()
        {
            return None;
        }
        if fields.len() > 64
            || fields
                .iter()
                .any(|f| f.attrs.json_fallback || !has_json_key(f, self.aliased))
        {
            return self.through_node(w, ty);
        }
        let aliased = self.aliased;
        let reads = |i: usize, key: &str| field_json_key(&fields[i], aliased) == key;
        if !self.distinct.contains(&class.addr()) {
            // Only a tree can give one value to two fields.
            if (1..fields.len())
                .any(|i| (0..i).any(|j| reads(j, field_json_key(&fields[i], aliased))))
            {
                return self.through_node(w, ty);
            }
            self.distinct.push(class.addr());
        }
        let first_slot = usize::from(*cls.type_args());
        let root = new_instance(w, class, type_args);
        self.scan.open().ok()?;
        let mut seen = 0_u64;
        let mut position = 0;
        while let Some(key) = self.scan.next_key(position == 0).ok()? {
            let at = if position < fields.len() && reads(position, &key) {
                Some(position)
            } else {
                (0..fields.len()).find(|&i| reads(i, &key))
            };
            position += 1;
            let Some(i) = at else {
                self.scan.whole_node()?;
                continue;
            };
            seen |= 1 << i;
            let ty = field_type(w, &fields[i].ty, type_args);
            let value = self.value(w, &ty, 0)?;
            store_slot(w, root, first_slot + i, value);
        }
        for (i, field) in fields
            .iter()
            .enumerate()
            .filter(|(i, _)| seen >> i & 1 == 0)
        {
            if !accepts_null(w, &field_type(w, &field.ty, type_args)) {
                return None;
            }
            store_slot(w, root, first_slot + i, Value::NULL);
        }
        let instance = w.get_root(root);
        w.pop_roots_to(root);
        Some(instance)
    }
}
