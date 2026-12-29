//! Hydration: a host value is built on the heap as the value it is, then
//! checked against the slot it was bound for.
//!
//! A host value arrives as a [`BexExternalValue`] whose every node carries the
//! concrete type it has: a scalar, `null`, enum variant, media value, rendered
//! prompt, reflected type or handle implies its own; a list carries its
//! element type, a map its key and value types, an instance its class and type
//! arguments, a callable its function type. [`BexEngine::hydrate`] builds that
//! value on the heap exactly as it says, and refuses it where it says
//! something the program cannot hold: a class or variant the program does not
//! declare, a type that is not realized, a child that is not a member of the
//! component type its parent states (the same check the VM makes when a value
//! is pushed into a list or written to a field, so the heap never holds an
//! `int[]` with a string in it). The slot is not consulted.
//!
//! [`BexEngine::hydrate_into`] then asks the one question the type system asks
//! of any value (`TYPE_SYSTEM.md`, "Values and membership"): is the concrete type
//! of the finished value a subtype of the slot? The canonical algebra answers
//! over the live program, so interfaces, aliases (the recursive `json`
//! included), literals, `unknown` and bound type variables all fall out of
//! `is_subtype`, and nothing here reads a slot into a value. What a host means
//! by a value that is not a BAML value is the host's bridge to say, before the
//! value is sent.

use std::collections::HashMap;

use baml_type::{ClassCrossing, normalize};
use bex_external_types::{
    BexExternalAdt, BexExternalValue, Bounded, Handle, HostValueKind, WireHead,
};
use bex_heap::{HeapPermit, TlabHolder};
use bex_vm::BexVm;
use bex_vm_types::{HeapPtr, Object, RealizedTy, RuntimeTy, Ty, TypeHead, Value};

use crate::{
    BexEngine, EngineError,
    conversion::{InboundDeclarationKind, Peer},
    thread::BexThread,
};

/// A type as a host states it: compiled declarations by name, runtime
/// declarations by handle.
pub(crate) type WireTy = bex_external_types::WireTy;

/// How deep a value may nest before it is given up. A host value is a finite
/// tree, so this bounds the stack a hostile or runaway producer can ask for.
const MAX_DEPTH: usize = 512;

/// Why a host value was not taken: it could not be built as it was sent, or
/// the value it builds is not a member of its slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    /// Where in the value, from the root.
    path: Vec<Segment>,
    kind: RefusalKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Segment {
    Item(usize),
    Entry(Bounded),
    Field(Bounded),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RefusalKind {
    /// A value of type `found` (`None` for a value with no BAML type of its
    /// own) where `expected` is declared.
    NotAMember {
        found: Option<Bounded>,
        expected: Bounded,
    },
    /// The value says something the program cannot hold.
    Malformed(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.path.is_empty() {
            f.write_str("at `")?;
            for segment in &self.path {
                match segment {
                    Segment::Item(index) => write!(f, "[{index}]")?,
                    Segment::Entry(key) => write!(f, "[{:?}]", key.as_str())?,
                    Segment::Field(name) => write!(f, ".{name}")?,
                }
            }
            f.write_str("`: ")?;
        }
        match &self.kind {
            RefusalKind::NotAMember {
                found: Some(found),
                expected,
            } => write!(
                f,
                "Value of type '{found}' does not match the declared type `{expected}`"
            ),
            RefusalKind::NotAMember {
                found: None,
                expected,
            } => write!(
                f,
                "A value with no BAML type does not match the declared type `{expected}`"
            ),
            RefusalKind::Malformed(message) => f.write_str(message),
        }
    }
}

impl From<Refusal> for EngineError {
    fn from(refusal: Refusal) -> Self {
        EngineError::TypeMismatch {
            message: refusal.to_string(),
        }
    }
}

/// Whether `value` is a member of `ty`. A value with no BAML type of its own
/// (a compile-time definition object, see `BexVm::value_concrete_ty`) is a
/// member only of a type that takes every value.
fn is_member(vm: &BexVm, value: Value, ty: &Ty) -> bool {
    bex_vm::value_is_member(vm, value, ty)
        .unwrap_or_else(|| normalize::is_subtype(&Ty::Unknown, ty, vm))
}

/// The concrete type of a value on the heap, rendered for a message. Bounded:
/// a host-stated element type is part of the value's type.
fn concrete_ty_name(vm: &BexVm, value: Value) -> Option<Bounded> {
    BexEngine::landed_ty(vm, value).map(|ty| Bounded::ty(ty.to_string()))
}

/// One hydration: the heap it builds on, the program it reads, who built the
/// value, and where in the value it is. A host's value and the runtime's own
/// (a sys-op's result) are built and checked the same way; what differs is
/// what each may hand over: a host builds plain data only, and hands back
/// references to values it received.
struct Hydrator<'a, H: HeapPermit<BexThread>> {
    engine: &'a BexEngine,
    holder: &'a mut H,
    peer: Peer,
    path: Vec<Segment>,
    /// Membership answers for primitive values under slots the algebra has to
    /// decide (a union, a recursive alias): a list of a thousand ints under
    /// `json` asks the same question a thousand times. The algebra's answer
    /// for a primitive depends on nothing but the primitive and the slot
    /// unless the slot mentions a literal type, where it depends on the value
    /// (`"circle"` is a `string` but not a `"square"`); such a slot is asked
    /// per value. A primitive or `unknown` slot is answered without the
    /// algebra by [`bex_vm::value_is_member`] itself and is not recorded.
    members: HashMap<RealizedTy, SlotMembership>,
}

/// What a hydration remembers about one slot's membership of primitives.
enum SlotMembership {
    /// The slot mentions a literal type, so the answer depends on the value:
    /// per primitive, the part of the slot a value of that primitive can
    /// inhabit, worked out once (`1 | 2 | "a" | Foo` asks an int only
    /// `1 | 2`).
    PerValue(Box<[Option<Restricted>; bex_vm::Primitive::COUNT]>),
    /// The answer per primitive, filled in the first time each is asked.
    ByPrimitive([Option<bool>; bex_vm::Primitive::COUNT]),
}

/// The part of a slot's type a value of one primitive can inhabit.
#[derive(Clone)]
enum Restricted {
    /// The slot names the primitive itself: every value of it is a member.
    Always,
    /// Nothing in the slot can hold a value of the primitive.
    Never,
    /// The slot's literal types of the primitive: the value decides.
    Literals(Ty),
    /// The slot has a member the primitive may inhabit in a way only the
    /// algebra can tell (an interface, an alias): ask it of the whole slot.
    Whole(Ty),
}

impl Restricted {
    /// `ty`, normalized, restricted to what a value of `primitive` can
    /// inhabit.
    fn of(vm: &BexVm, ty: &Ty, primitive: bex_vm::Primitive) -> Self {
        let normal = normalize::normalize(ty, vm);
        let members: Vec<Ty> = match &normal {
            Ty::Union(members) => members.to_vec(),
            other => vec![other.clone()],
        };
        let mut literals = Vec::new();
        for member in &members {
            match member {
                Ty::Unknown => return Self::Always,
                Ty::Int
                | Ty::Bigint
                | Ty::Float
                | Ty::String
                | Ty::Bool
                | Ty::Null
                | Ty::Uint8Array
                    if Self::primitive_of(member) == Some(primitive) =>
                {
                    return Self::Always;
                }
                Ty::Literal(literal, _) => {
                    // A float literal is a value, never a type (TYPE_SYSTEM.md
                    // "Literal Types"); one here admits nothing.
                    let of = match literal {
                        baml_type::Literal::Int(_) => Some(bex_vm::Primitive::Int),
                        baml_type::Literal::Bigint(_) => Some(bex_vm::Primitive::Bigint),
                        baml_type::Literal::String(_) => Some(bex_vm::Primitive::String),
                        baml_type::Literal::Bool(_) => Some(bex_vm::Primitive::Bool),
                        baml_type::Literal::Float(_) => None,
                    };
                    if of == Some(primitive) {
                        literals.push(member.clone());
                    }
                }
                // A member the algebra alone can relate a primitive to.
                Ty::Interface(..) | Ty::TypeAlias(_) | Ty::TypeVar(_) => {
                    return Self::Whole(normal);
                }
                Ty::Int
                | Ty::Bigint
                | Ty::Float
                | Ty::String
                | Ty::Bool
                | Ty::Null
                | Ty::Uint8Array
                | Ty::Class(..)
                | Ty::Enum(_)
                | Ty::EnumVariant(..)
                | Ty::List(_)
                | Ty::Tuple(_)
                | Ty::Map { .. }
                | Ty::Union(_)
                | Ty::Function { .. }
                | Ty::Future(..)
                | Ty::Type
                | Ty::Resource
                | Ty::PromptAst
                | Ty::GenericTypeAlias(..)
                | Ty::AssociatedTypeProjection { .. }
                | Ty::ReadOnly(_)
                | Ty::Never
                | Ty::Error => {}
            }
        }
        match literals.len() {
            0 => Self::Never,
            1 => Self::Literals(literals.pop().expect("one literal")),
            _ => Self::Literals(Ty::Union(literals.into())),
        }
    }

    fn primitive_of(ty: &Ty) -> Option<bex_vm::Primitive> {
        Some(match ty {
            Ty::Int => bex_vm::Primitive::Int,
            Ty::Bigint => bex_vm::Primitive::Bigint,
            Ty::Float => bex_vm::Primitive::Float,
            Ty::String => bex_vm::Primitive::String,
            Ty::Bool => bex_vm::Primitive::Bool,
            Ty::Null => bex_vm::Primitive::Null,
            Ty::Uint8Array => bex_vm::Primitive::Uint8Array,
            _ => return None,
        })
    }

    fn admits(&self, vm: &BexVm, value: Value) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Literals(ty) | Self::Whole(ty) => is_member(vm, value, ty),
        }
    }
}

/// Does `ty` mention a literal type anywhere, with recursive aliases
/// unfolded through their definitions? Membership of a primitive value in
/// such a type depends on the value itself.
fn mentions_literal(vm: &BexVm, ty: &Ty, seen: &mut Vec<HeapPtr>) -> bool {
    match ty {
        Ty::Literal(..) | Ty::EnumVariant(..) | Ty::Error => true,
        Ty::TypeAlias(head) => {
            if seen.contains(&head.ptr()) {
                return false;
            }
            seen.push(head.ptr());
            match vm.type_alias_definition(head.ptr()) {
                Some(body) => mentions_literal(vm, body.as_ty(), seen),
                // An alias with no definition is refused elsewhere; treat it
                // as value-dependent so nothing is memoized about it.
                None => true,
            }
        }
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Class(..)
        | Ty::Interface(..)
        | Ty::Enum(_)
        | Ty::List(_)
        | Ty::Tuple(_)
        | Ty::Map { .. }
        | Ty::Union(_)
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::TypeVar(_)
        | Ty::GenericTypeAlias(..)
        | Ty::AssociatedTypeProjection { .. }
        | Ty::ReadOnly(_)
        | Ty::Unknown
        | Ty::Never => {
            let mut found = false;
            ty.visit_children(&mut |child| found = found || mentions_literal(vm, child, seen));
            found
        }
    }
}

impl<H: HeapPermit<BexThread>> Hydrator<'_, H> {
    fn vm(&self) -> &BexVm {
        &self.holder.holder().vm
    }

    fn refuse(&self, kind: RefusalKind) -> Refusal {
        Refusal {
            path: self.path.clone(),
            kind,
        }
    }

    fn malformed(&self, message: impl Into<String>) -> Refusal {
        self.refuse(RefusalKind::Malformed(message.into()))
    }

    /// A type the host stated for a value, over the program's declarations.
    fn realized(&self, ty: &WireTy) -> Result<RealizedTy, Refusal> {
        self.engine
            .anchor_wire_ty(self.holder.proof(), self.vm(), ty)
            .map_err(|error| self.malformed(error.to_string()))
    }

    /// `value`, built, is a member of `ty`: the check a list makes on a push
    /// and a class on a field write.
    fn member(&mut self, value: Value, ty: &RealizedTy) -> Result<(), Refusal> {
        let answered_by_slot = matches!(
            ty.as_ty(),
            Ty::Unknown
                | Ty::Int
                | Ty::Bigint
                | Ty::Float
                | Ty::String
                | Ty::Bool
                | Ty::Null
                | Ty::Uint8Array
        );
        let is = match bex_vm::value_primitive(self.vm(), value) {
            Some(primitive) if !answered_by_slot => {
                let vm = &self.holder.holder().vm;
                let slot = self.members.entry(ty.clone()).or_insert_with(|| {
                    if mentions_literal(vm, ty.as_ty(), &mut Vec::new()) {
                        SlotMembership::PerValue(Box::new(
                            [const { None }; bex_vm::Primitive::COUNT],
                        ))
                    } else {
                        SlotMembership::ByPrimitive([None; bex_vm::Primitive::COUNT])
                    }
                });
                match slot {
                    SlotMembership::PerValue(restricted) => restricted[primitive.index()]
                        .get_or_insert_with(|| Restricted::of(vm, ty.as_ty(), primitive))
                        .admits(vm, value),
                    SlotMembership::ByPrimitive(answers) => match answers[primitive.index()] {
                        Some(is) => is,
                        None => {
                            let is = is_member(vm, value, ty.as_ty());
                            answers[primitive.index()] = Some(is);
                            is
                        }
                    },
                }
            }
            Some(_) | None => is_member(self.vm(), value, ty.as_ty()),
        };
        if is {
            Ok(())
        } else {
            Err(self.refuse(RefusalKind::NotAMember {
                found: concrete_ty_name(self.vm(), value),
                expected: Bounded::ty(ty.to_string()),
            }))
        }
    }

    /// Build a child at `segment` of the current node.
    fn within<T>(
        &mut self,
        segment: Segment,
        build: impl FnOnce(&mut Self) -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        if self.path.len() >= MAX_DEPTH {
            return Err(self.malformed("the value is nested too deeply to build"));
        }
        self.path.push(segment);
        let built = build(self);
        self.path.pop();
        built
    }

    fn alloc(&mut self, object: Object) -> Value {
        Value::object(self.holder.holder_mut().tlab_mut().alloc(object))
    }

    /// Build `value` as the value it says it is.
    fn value(&mut self, value: &BexExternalValue) -> Result<Value, Refusal> {
        Ok(match value {
            BexExternalValue::Null => Value::NULL,
            BexExternalValue::Int(int) => self.holder.holder_mut().tlab_mut().int_value(*int),
            BexExternalValue::Bigint(big) => {
                let bits = big.bits();
                if bits > baml_type::MAX_BIGINT_BITS {
                    return Err(self.malformed(format!(
                        "bigint value requires {bits} bits (limit: {})",
                        baml_type::MAX_BIGINT_BITS
                    )));
                }
                Value::object(
                    self.holder
                        .holder_mut()
                        .tlab_mut()
                        .alloc_bigint(big.clone()),
                )
            }
            BexExternalValue::Float(float) => {
                self.holder.holder_mut().tlab_mut().float_value(*float)
            }
            BexExternalValue::Bool(b) => Value::bool(*b),
            BexExternalValue::String(s) => {
                Value::object(self.holder.holder_mut().tlab_mut().alloc_string(s.clone()))
            }
            BexExternalValue::Uint8Array(bytes) => Value::object(
                self.holder
                    .holder_mut()
                    .tlab_mut()
                    .alloc_uint8array(bytes.clone()),
            ),
            BexExternalValue::Array {
                element_type,
                items,
            } => {
                let element = self.realized(element_type)?;
                let mut values = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    values.push(self.within(Segment::Item(index), |this| {
                        let built = this.value(item)?;
                        this.member(built, &element)?;
                        Ok(built)
                    })?);
                }
                Value::object(
                    self.holder
                        .holder_mut()
                        .tlab_mut()
                        .alloc_array(element, values),
                )
            }
            BexExternalValue::Tuple {
                element_types,
                items,
            } => {
                if element_types.len() != items.len() {
                    return Err(self.malformed(format!(
                        "a tuple of {} slot types holds {} items",
                        element_types.len(),
                        items.len()
                    )));
                }
                let slots = element_types
                    .iter()
                    .map(|ty| self.realized(ty))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut values = Vec::with_capacity(items.len());
                for (index, (item, slot)) in items.iter().zip(&slots).enumerate() {
                    values.push(self.within(Segment::Item(index), |this| {
                        let built = this.value(item)?;
                        this.member(built, slot)?;
                        Ok(built)
                    })?);
                }
                let tuple = bex_vm_types::Tuple::new(slots, values)
                    .unwrap_or_else(|_| unreachable!("slot and item counts checked above"));
                Value::object(self.holder.holder_mut().tlab_mut().alloc_tuple(tuple))
            }
            BexExternalValue::Map {
                key_type,
                value_type,
                entries,
            } => {
                let key = self.realized(key_type)?;
                let value_ty = self.realized(value_type)?;
                // Keys cross the boundary as strings, so the stated key type
                // has to be one strings inhabit, and each key a member of it.
                if !normalize::is_string_key(key.as_ty(), self.vm()) {
                    return Err(self.malformed(format!(
                        "map keys cross the boundary as strings, which the stated key type `{}` \
                         does not hold",
                        Bounded::ty(key.to_string())
                    )));
                }
                let mut values = indexmap::IndexMap::with_capacity(entries.len());
                for (name, entry) in entries {
                    let literal = Ty::Literal(
                        baml_type::Literal::String(name.clone()),
                        baml_type::Freshness::Regular,
                    );
                    if !normalize::is_subtype(&literal, key.as_ty(), self.vm()) {
                        return Err(self.malformed(format!(
                            "map key {:?} is not a member of the stated key type `{}`",
                            Bounded::text(name).as_str(),
                            Bounded::ty(key.to_string())
                        )));
                    }
                    let built = self.within(Segment::Entry(Bounded::text(name)), |this| {
                        let built = this.value(entry)?;
                        this.member(built, &value_ty)?;
                        Ok(built)
                    })?;
                    values.insert(bex_vm_types::BexStr::from(name.as_str()), built);
                }
                Value::object(
                    self.holder
                        .holder_mut()
                        .tlab_mut()
                        .alloc_map(key, value_ty, values),
                )
            }
            BexExternalValue::Instance {
                class_name,
                type_args,
                fields,
            } => self.instance(class_name, type_args, fields)?,
            BexExternalValue::Variant {
                enum_name,
                variant_name,
            } => {
                let ptr = self
                    .engine
                    .resolve_static_declaration(self.vm(), enum_name, InboundDeclarationKind::Enum)
                    .ok_or_else(|| {
                        self.malformed(format!("unknown enum `{}`", Bounded::text(enum_name)))
                    })?;
                let Object::Enum(declared) = self.vm().get_object(ptr) else {
                    return Err(
                        self.malformed(format!("`{}` is not an enum", Bounded::text(enum_name)))
                    );
                };
                let index = declared
                    .variants
                    .iter()
                    .position(|variant| variant.name == *variant_name)
                    .ok_or_else(|| {
                        self.malformed(format!(
                            "enum `{}` has no variant `{}`",
                            declared.name(),
                            Bounded::text(variant_name)
                        ))
                    })?;
                Value::object(
                    self.holder
                        .holder_mut()
                        .tlab_mut()
                        .alloc_variant(ptr, index),
                )
            }
            // A node states its own type; the engine's union envelope is for
            // values leaving it.
            BexExternalValue::Union { .. } => {
                return Err(self.malformed(
                    "a union envelope is not a host value; a node states the type it has",
                ));
            }
            BexExternalValue::Handle(handle)
            | BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle {
                heap_handle: handle,
                ..
            }) => self.live(handle)?,
            // The engine's own media values are instances of the standard
            // library's media classes; its prompts are values of a wrapper
            // class.
            BexExternalValue::Adt(BexExternalAdt::Media(media)) => {
                let class = self
                    .vm()
                    .stdlib_heads()
                    .media_wrapper(media.kind)
                    .ok_or_else(|| {
                        self.malformed(
                            "a media value of no particular kind cannot be built; state image, \
                             audio, video or pdf",
                        )
                    })?
                    .ptr();
                let names = {
                    let Object::Class(declared) = self.vm().get_object(class) else {
                        return Err(self.malformed("a media class is not a class"));
                    };
                    bex_vm::package_baml::media::field_names(declared)
                };
                let fields = bex_vm::package_baml::media::media_fields(
                    &names,
                    media,
                    self.holder.holder_mut(),
                );
                Value::object(
                    self.holder
                        .holder_mut()
                        .tlab_mut()
                        .alloc_instance_with_type_args(class, Box::new([]), fields),
                )
            }
            // A token this runtime issued to a host body becomes the
            // instance it stands for; one from another runtime died with it.
            BexExternalValue::Adt(BexExternalAdt::CancelToken(token)) => {
                if !self.engine.issued(token) {
                    return Err(self.malformed(
                        "a cancel token is stale or belongs to a different BAML runtime",
                    ));
                }
                let class = self
                    .vm()
                    .lang_head(bex_vm::lang_items::BAML_SPAWN_CANCEL_TOKEN)
                    .ok_or_else(|| {
                        self.malformed("the program declares no `baml.spawn.CancelToken`")
                    })?
                    .ptr();
                self.rust_instance(
                    class,
                    bex_vm_types::RustPayload::CancelToken(std::sync::Arc::clone(&token.state)),
                )
            }
            BexExternalValue::Adt(BexExternalAdt::PromptAst(prompt)) => {
                if self.vm().lang_head(bex_vm::lang_items::AI_PROMPT).is_none() {
                    return Err(self.malformed("the program declares no `ai.Prompt`"));
                }
                if self
                    .vm()
                    .lang_head(bex_vm::lang_items::AI_PROMPT_MESSAGE)
                    .is_none()
                {
                    return Err(self.malformed("the program declares no `ai.PromptMessage`"));
                }
                if let Err(reason) = validate_prompt_json_numbers(prompt, self.path.len()) {
                    return Err(self.malformed(reason));
                }
                self.holder.holder_mut().vm.alloc_prompt(prompt)
            }
            BexExternalValue::Adt(BexExternalAdt::Type(reflected)) => {
                // A reflected type names its declarations; an anonymous one has
                // no spelling to anchor against and should have crossed as a
                // handle, which lands as the declaration itself.
                // A type value is realized; the lane's wider family is the
                // sys-op boundary's, not the value's.
                let reflected = baml_type::RealizedTy::try_from(reflected).map_err(|error| {
                    self.malformed(format!("a reflected type is not realized: {error}"))
                })?;
                let named: WireTy =
                    reflected.try_map_heads(&mut |head: &baml_type::TaggedTypeName| {
                        head.declared()
                            .cloned()
                            .map(WireHead::Static)
                            .ok_or_else(|| {
                                self.malformed(format!(
                                "host-supplied type names the anonymous declaration `{}`, which \
                                 has no resolvable spelling; reference it by the handle it was \
                                 received as",
                                head.display_name()
                            ))
                            })
                    })?;
                let realized = self.realized(&named)?;
                Value::object(
                    self.holder
                        .holder_mut()
                        .vm
                        .alloc_type(bex_vm_types::types::TypeValue::new(realized)),
                )
            }
            BexExternalValue::Adt(BexExternalAdt::WireType(stated)) => {
                // A type the host states lands as a fresh `type` value over
                // the declarations it references: compiled ones by name,
                // runtime ones through the host's handles, which keep them
                // the same declarations they were when they left.
                let realized = self.realized(stated)?;
                Value::object(
                    self.holder
                        .holder_mut()
                        .vm
                        .alloc_type(bex_vm_types::types::TypeValue::new(realized)),
                )
            }
            BexExternalValue::HostValue(host) => {
                match host.kind {
                    // A host's own value is a `baml.host.Value` around the host's
                    // reference to it.
                    HostValueKind::Opaque => {
                        let class = self
                            .holder
                            .holder()
                            .vm
                            .lang_object(bex_vm::lang_items::BAML_HOST_VALUE);
                        Value::object(self.holder.holder_mut().tlab_mut().alloc(
                            Object::RustInstance(bex_vm_types::RustInstance::new(
                                class,
                                bex_vm_types::ThinVec::new(),
                                bex_vm_types::RustPayload::HostValue(host.clone()),
                            )),
                        ))
                    }
                    HostValueKind::Callable => {
                        return Err(self.malformed(
                            "a host callable arrives with the function type it inhabits; this one \
                         states none",
                        ));
                    }
                }
            }
            BexExternalValue::HostCallable {
                handle,
                params,
                ret,
                throws,
            } => {
                // Dispatch addresses an optional parameter by name, so a
                // function type that leaves one unnamed has no slot the host
                // could fill.
                if params.iter().any(|param| {
                    matches!(param.mode, baml_type::FunctionParamMode::Optional)
                        && param.name.is_none()
                }) {
                    return Err(self.malformed(
                        "a host callable's function type has an optional parameter without a name",
                    ));
                }
                let params = params
                    .iter()
                    .map(|param| {
                        Ok(bex_vm_types::RealizedFunctionParamTy {
                            name: param.name.clone(),
                            ty: self.realized(&param.ty)?,
                            mode: param.mode,
                            pass_mode: param.pass_mode,
                        })
                    })
                    .collect::<Result<Vec<_>, Refusal>>()?;
                let closure = bex_vm_types::HostClosure {
                    handle: handle.clone(),
                    ret_ty: Box::new(self.realized(ret)?),
                    throws_ty: Box::new(self.realized(throws)?),
                    arity: params.len(),
                    params: Box::new(params),
                };
                self.alloc(Object::HostClosure(closure))
            }
        })
    }

    /// An instance of `class_name` at `type_args`, with one value per field.
    fn instance(
        &mut self,
        class_name: &str,
        type_args: &[WireTy],
        fields: &indexmap::IndexMap<String, BexExternalValue>,
    ) -> Result<Value, Refusal> {
        let class_ptr = self
            .engine
            .resolve_static_declaration(self.vm(), class_name, InboundDeclarationKind::Class)
            .ok_or_else(|| {
                self.malformed(format!("unknown class `{}`", Bounded::text(class_name)))
            })?;
        let type_args = type_args
            .iter()
            .map(|arg| self.realized(arg))
            .collect::<Result<Box<[_]>, _>>()?;
        // The declared fields at these arguments, read before any child is
        // built: building borrows the heap mutably.
        let (declared_name, declared) = {
            let vm = self.vm();
            let Object::Class(class) = vm.get_object(class_ptr) else {
                return Err(
                    self.malformed(format!("`{}` is not a class", Bounded::text(class_name)))
                );
            };
            if type_args.len() != class.generic_param_count {
                return Err(self.malformed(format!(
                    "class `{}` takes {} type argument(s), {} were stated",
                    class.name(),
                    class.generic_param_count,
                    type_args.len()
                )));
            }
            // A class that crosses as its own kind of thing is built by the
            // runtime alone: a host sends that thing, or passes back the
            // instance it received.
            let crossing = class.crossing();
            if self.peer == Peer::Host && !crossing.host_builds() {
                return Err(self.malformed(match crossing {
                    ClassCrossing::Media(_) => {
                        format!("`{}` is a media value; send the media itself", class.name())
                    }
                    ClassCrossing::Prompt => format!(
                        "`{}` is a rendered prompt; send the prompt itself",
                        class.name()
                    ),
                    ClassCrossing::HostValue => {
                        format!(
                            "`{}` is a host's own value; send the value itself",
                            class.name()
                        )
                    }
                    ClassCrossing::Opaque | ClassCrossing::Stream | ClassCrossing::FunctionSpec => {
                        format!(
                            "`{}` is the runtime's own; pass the instance you received",
                            class.name()
                        )
                    }
                    ClassCrossing::Fields => unreachable!("a host builds a `Fields` class"),
                }));
            }
            // The runtime's own peer reaches here too: it never sends a class
            // only the runtime builds by its fields either.
            let class_fields = class.buildable_fields().map_err(|_| {
                self.malformed(format!(
                    "`{}` is built only by the runtime, never from fields",
                    class.name()
                ))
            })?;
            let declared = class_fields
                .iter()
                .map(|field| {
                    let ty = field
                        .field_template
                        .substitute(&type_args, vm)
                        .map_err(|error| {
                            self.malformed(format!(
                                "field `{}` of class `{}` has no type at these arguments: {error}",
                                field.name,
                                class.name()
                            ))
                        })?;
                    Ok((field.name.clone(), ty))
                })
                .collect::<Result<Vec<(String, RealizedTy)>, Refusal>>()?;
            (class.name().to_string(), declared)
        };
        // A key the class does not declare is refused once the declared
        // fields are read: beside an omitted nullable field it is likely that
        // field misspelled or under its `@alias` name, and the refusal names
        // it rather than reading the field as `null`.
        let undeclared = fields
            .keys()
            .find(|key| !declared.iter().any(|(field, _)| field == *key));
        let mut values = Vec::with_capacity(declared.len());
        for (field, field_ty) in &declared {
            let built = match fields.get(field) {
                Some(sent) => self.within(Segment::Field(Bounded::text(field)), |this| {
                    let built = this.value(sent)?;
                    this.member(built, field_ty)?;
                    Ok(built)
                })?,
                // A plain host object leaves optional keys out: an omitted
                // field whose type admits `null` reads as `null`, exactly as
                // if the host had sent one.
                None if undeclared.is_none() && self.member(Value::NULL, field_ty).is_ok() => {
                    Value::NULL
                }
                None => {
                    let hint = undeclared
                        .map(|key| {
                            format!(" (the value has undeclared key `{}`)", Bounded::text(key))
                        })
                        .unwrap_or_default();
                    return Err(self.malformed(format!(
                        "Missing field `{field}` in external Instance for class `{declared_name}`{hint}"
                    )));
                }
            };
            values.push(built);
        }
        if let Some(unknown) = undeclared {
            return Err(self.malformed(format!(
                "class `{declared_name}` has no field `{}`",
                Bounded::text(unknown)
            )));
        }
        Ok(Value::object(
            self.holder
                .holder_mut()
                .tlab_mut()
                .alloc_instance_with_type_args(class_ptr, type_args, values),
        ))
    }

    /// The object `handle` refers to on this engine's heap, if it reaches one.
    fn resolve(&self, handle: &Handle) -> Option<HeapPtr> {
        self.engine.resolve_handle(self.holder.proof(), handle)
    }

    /// The object a live reference refers to. A host hands back values it
    /// received, never the runtime's internals (a declaration, a package);
    /// the runtime's own results may hold either.
    fn live(&self, handle: &Handle) -> Result<Value, Refusal> {
        let ptr = self.resolve(handle).ok_or_else(|| {
            self.malformed("a handle is stale or belongs to a different BAML runtime")
        })?;
        if self.peer == Peer::Host && !self.vm().get_object(ptr).is_first_class_value() {
            return Err(self.malformed("a handle refers to runtime internals, not a value"));
        }
        Ok(Value::object(ptr))
    }

    /// An instance of the standard library's `rust class` `class`
    /// around `payload`.
    fn rust_instance(&mut self, class: HeapPtr, payload: bex_vm_types::RustPayload) -> Value {
        Value::object(
            self.holder
                .holder_mut()
                .tlab_mut()
                .alloc(Object::RustInstance(bex_vm_types::RustInstance::new(
                    class,
                    bex_vm_types::ThinVec::new(),
                    payload,
                ))),
        )
    }
}

impl BexEngine {
    /// Build a value a host sent on the heap as the value it says it is: an
    /// argument, a callback's outcome, a cancel token. A host builds plain
    /// data only and hands back references to values it received. The slot
    /// the value is bound for plays no part; see [`Self::check_member`].
    pub(crate) fn hydrate_host_value(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: &BexExternalValue,
    ) -> Result<Value, Refusal> {
        self.hydrate_from(Peer::Host, holder, value)
    }

    /// Build a runtime operation's result on the heap as the value it says it
    /// is: the runtime builds instances that hold its own data by their
    /// fields.
    pub(crate) fn land_op_result(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: &BexExternalValue,
    ) -> Result<Value, Refusal> {
        self.hydrate_from(Peer::Runtime, holder, value)
    }

    /// The entry point for values `peer` sent: a host's, or the runtime's.
    pub(crate) fn hydrate_from(
        &self,
        peer: Peer,
        holder: &mut impl HeapPermit<BexThread>,
        value: &BexExternalValue,
    ) -> Result<Value, Refusal> {
        let mut hydrator = Hydrator {
            engine: self,
            holder,
            peer,
            path: Vec::new(),
            members: HashMap::new(),
        };
        hydrator.value(value)
    }

    /// Whether a value on the heap is a member of `slot`; the refusal names
    /// the value's own type.
    pub(crate) fn check_member(
        holder: &impl HeapPermit<BexThread>,
        value: Value,
        slot: &RealizedTy,
    ) -> Result<(), Refusal> {
        let vm = &holder.holder().vm;
        if is_member(vm, value, slot.as_ty()) {
            Ok(())
        } else {
            Err(Refusal {
                path: Vec::new(),
                kind: RefusalKind::NotAMember {
                    found: concrete_ty_name(vm, value),
                    expected: Bounded::ty(slot.to_string()),
                },
            })
        }
    }

    /// [`Self::hydrate_host_value`], then [`Self::check_member`] against
    /// `slot`.
    pub(crate) fn hydrate_host_value_into(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: &BexExternalValue,
        slot: &RealizedTy,
    ) -> Result<Value, Refusal> {
        let built = self.hydrate_host_value(holder, value)?;
        Self::check_member(holder, built, slot)?;
        Ok(built)
    }

    /// Build each argument of a call on the heap as the value it is, before
    /// any question of its slot: as its sender's value, a host's or the
    /// runtime's. `None` stands for an argument omitted for its default; a
    /// refusal names the index of the argument it refused.
    pub(crate) fn land_args(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        args: crate::SentArgs,
    ) -> Result<Vec<Option<Value>>, (usize, Refusal)> {
        match args {
            crate::SentArgs::Host(args) => args
                .iter()
                .enumerate()
                .map(|(idx, arg)| match arg {
                    crate::BexCallArg::Provided(value) => self
                        .hydrate_from(Peer::Host, holder, value)
                        .map(Some)
                        .map_err(|refusal| (idx, refusal)),
                    crate::BexCallArg::OmittedDefault => Ok(None),
                })
                .collect(),
            crate::SentArgs::Runtime(args) => args
                .into_iter()
                .enumerate()
                .map(|(idx, arg)| {
                    self.land_op_value(holder, arg)
                        .map(Some)
                        .map_err(|refusal| (idx, refusal))
                })
                .collect(),
        }
    }

    /// [`Self::land_op_value`], then [`Self::check_member`] against `slot`.
    pub(crate) fn land_op_result_into(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: sys_types::OpValue,
        slot: &RealizedTy,
    ) -> Result<Value, Refusal> {
        let built = self.land_op_value(holder, value)?;
        Self::check_member(holder, built, slot)?;
        Ok(built)
    }

    /// Build a value the runtime sent on the heap as the value it is: an
    /// external one as [`Self::land_op_result`] does, and the runtime's own
    /// instances bottom-up, each field checked against its declared type.
    /// The value itself is not judged against any slot.
    pub(crate) fn land_op_value(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: sys_types::OpValue,
    ) -> Result<Value, Refusal> {
        Ok(match value {
            sys_types::OpValue::External(value) => self.land_op_result(holder, &value)?,
            // The runtime's own instance, built around the state the op
            // returned: no external form says what it is, so it is judged
            // only as the instance it is.
            sys_types::OpValue::RustInstance { class, payload } => {
                let thread = holder.holder_mut();
                let class = thread.vm.lang_object(class);
                debug_assert!(
                    matches!(
                        thread.vm.get_object(class),
                        Object::Class(class) if class.generic_param_count == 0
                    ),
                    "an op builds a tagged instance of a non-generic class"
                );
                Value::object(thread.tlab_mut().alloc(Object::RustInstance(
                    bex_vm_types::RustInstance::new(class, bex_vm_types::ThinVec::new(), payload),
                )))
            }
            // An instance holding the runtime's own instances: each field
            // lands against its declared type, and the instance is built
            // from them.
            sys_types::OpValue::Instance { class, fields } => {
                let class = holder.holder().vm.lang_object(class);
                let slots: Vec<RealizedTy> = {
                    let vm = &holder.holder().vm;
                    let Object::Class(def) = vm.get_object(class) else {
                        unreachable!("a lang item class is an `Object::Class`")
                    };
                    debug_assert_eq!(
                        def.generic_param_count, 0,
                        "an op builds an instance of a non-generic class"
                    );
                    // An op states every field of the instance it builds.
                    if def.instance_fields().len() != fields.len() {
                        return Err(Refusal {
                            path: Vec::new(),
                            kind: RefusalKind::Malformed(format!(
                                "an op built `{}` from {} fields, but it declares {}",
                                def.name(),
                                fields.len(),
                                def.instance_fields().len()
                            )),
                        });
                    }
                    def.instance_fields()
                        .iter()
                        .map(|field| {
                            field
                                .field_template
                                .substitute(&[], vm)
                                .unwrap_or_else(|error| {
                                    unreachable!(
                                        "a non-generic class's field type realizes: {error}"
                                    )
                                })
                        })
                        .collect()
                };
                let values = fields
                    .into_iter()
                    .zip(&slots)
                    .map(|(field, slot)| self.land_op_result_into(holder, field, slot))
                    .collect::<Result<Vec<_>, _>>()?;
                Value::object(holder.holder_mut().tlab_mut().alloc_instance(class, values))
            }
        })
    }

    /// The concrete type of a value on the heap, as the type system reads it
    /// for inference and membership: `int` for `1`, never the literal `1`.
    /// `None` for a value with no BAML type of its own (a compile-time
    /// definition object).
    pub(crate) fn landed_ty(vm: &BexVm, value: Value) -> Option<RuntimeTy> {
        vm.value_concrete_ty(value)
            .map(|concrete| RuntimeTy::from(&RealizedTy::from(concrete)))
    }
}

/// A declaration head of a type held across a sys-op's await. The collector
/// may move a runtime declaration while the heap permit is released, so such
/// a head is rooted by a handle and found again through it; a compile-time
/// declaration never moves and is kept as it is.
#[derive(Clone, Debug)]
pub(crate) enum RootedHead {
    Static(TypeHead),
    Runtime {
        handle: Handle,
        tag: baml_type::typetag::TypeTag,
    },
}

/// A declared type held across a sys-op's await.
#[derive(Clone)]
pub(crate) enum HeldTy {
    /// Every declaration it names was compiled with the program, and none
    /// moves: the type is held as it is.
    Pinned(RealizedTy),
    /// It names a runtime declaration, rooted for the span of the await.
    Rooted(baml_type::RealizedTy<RootedHead>),
}

impl BexEngine {
    /// Hold `ty` across an await, rooting every runtime declaration it names.
    pub(crate) fn hold_ty(&self, ty: RealizedTy) -> HeldTy {
        let mut names_runtime_declaration = false;
        ty.visit_heads(&mut |head: &TypeHead| {
            names_runtime_declaration |= !self.heap.is_compile_time_ptr(head.ptr());
        });
        if !names_runtime_declaration {
            return HeldTy::Pinned(ty);
        }
        HeldTy::Rooted(ty.map_heads(&mut |head: &TypeHead| {
            if self.heap.is_compile_time_ptr(head.ptr()) {
                RootedHead::Static(*head)
            } else {
                RootedHead::Runtime {
                    handle: self.heap.create_handle(head.ptr()),
                    tag: head.tag(),
                }
            }
        }))
    }

    /// The type [`Self::hold_ty`] held, at the declarations' places after the
    /// await.
    pub(crate) fn release_ty(
        &self,
        permit: bex_heap::PermitProof<'_>,
        held: HeldTy,
    ) -> Result<RealizedTy, EngineError> {
        match held {
            HeldTy::Pinned(ty) => Ok(ty),
            HeldTy::Rooted(ty) => ty.try_map_heads(&mut |head: &RootedHead| match head {
                RootedHead::Static(head) => Ok(*head),
                RootedHead::Runtime { handle, tag } => self
                    .resolve_handle(permit, handle)
                    .map(|ptr| TypeHead::new(ptr, *tag))
                    .ok_or_else(|| EngineError::TypeMismatch {
                        message: "a declaration of the declared type expired during the call"
                            .to_string(),
                    }),
            }),
        }
    }
}

/// Returns true iff `n` is a decimal integral JSON token that fits within
/// BAML's `bigint` bit limit (matching `serde_to_value` in `bex_vm`).
fn is_representable_json_bigint(n: &serde_json::Number) -> bool {
    let text = n.to_string();
    let (negative, digits) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text.as_str()),
    };
    if digits.is_empty()
        || digits.len() > baml_type::MAX_BIGINT_DECIMAL_DIGITS
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let Some(magnitude) = num_bigint::BigInt::parse_bytes(digits.as_bytes(), 10) else {
        return false;
    };
    let value = if negative { -magnitude } else { magnitude };
    value.bits() <= baml_type::MAX_BIGINT_BITS
}

/// Maximum total expanded nodes visited when hydrating a host `PromptAst`
/// (bounds shared-`Arc` DAG expansion in `PromptAst::Vec`, `PromptAstSimple::Multiple`,
/// and nested JSON metadata before `alloc_prompt` materializes them).
const MAX_PROMPT_EXPANDED_NODES: usize = 65_536;

/// Maximum total expanded payload bytes visited when hydrating a host `PromptAst`
/// (bounds repeated string and JSON payloads across shared `Arc` references
/// before `alloc_prompt` eagerly clones them).
const MAX_PROMPT_EXPANDED_BYTES: usize = 64 * 1024 * 1024;

struct PromptBudget {
    nodes: usize,
    bytes: usize,
}

impl PromptBudget {
    fn new() -> Self {
        Self {
            nodes: MAX_PROMPT_EXPANDED_NODES,
            bytes: MAX_PROMPT_EXPANDED_BYTES,
        }
    }

    fn consume_node(&mut self) -> Result<(), String> {
        if self.nodes == 0 {
            return Err("prompt expands to too many nodes to hydrate".to_string());
        }
        self.nodes -= 1;
        Ok(())
    }

    fn consume_bytes(&mut self, len: usize) -> Result<(), String> {
        self.bytes = self
            .bytes
            .checked_sub(len)
            .ok_or_else(|| "prompt expands to too many bytes to hydrate".to_string())?;
        Ok(())
    }
}

/// Validates that every JSON number carried by a portable [`bex_vm_types::PromptAst`]
/// (message metadata and `CacheDelimiter` arguments) fits in an `i64`, a
/// representable BAML `bigint`, or a finite `f64`, rejecting unrepresentable
/// `arbitrary_precision` numbers (e.g. `1e400`), excessive nesting (`MAX_DEPTH`),
/// and exponential shared-`Arc` node/byte expansion during hydration before
/// `alloc_prompt` / `serde_to_value` runs.
fn validate_json_numbers(
    value: &serde_json::Value,
    depth: usize,
    budget: &mut PromptBudget,
) -> Result<(), String> {
    if depth >= MAX_DEPTH {
        return Err("the value is nested too deeply to build".to_string());
    }
    budget.consume_node()?;
    match value {
        serde_json::Value::Null | serde_json::Value::Bool(_) => Ok(()),
        serde_json::Value::String(s) => budget.consume_bytes(s.len()),
        serde_json::Value::Number(n) => {
            budget.consume_bytes(n.to_string().len())?;
            if n.as_i64().is_some()
                || is_representable_json_bigint(n)
                || n.as_f64().is_some_and(f64::is_finite)
            {
                Ok(())
            } else {
                Err(format!(
                    "prompt JSON metadata contains a number not representable as a bigint or finite float: {n}"
                ))
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                validate_json_numbers(item, depth + 1, budget)?;
            }
            Ok(())
        }
        serde_json::Value::Object(map) => {
            for (k, val) in map {
                budget.consume_bytes(k.len())?;
                validate_json_numbers(val, depth + 1, budget)?;
            }
            Ok(())
        }
    }
}

fn validate_prompt_simple_json_numbers(
    simple: &bex_vm_types::PromptAstSimple,
    depth: usize,
    budget: &mut PromptBudget,
) -> Result<(), String> {
    if depth >= MAX_DEPTH {
        return Err("the value is nested too deeply to build".to_string());
    }
    budget.consume_node()?;
    match simple {
        bex_vm_types::PromptAstSimple::String(s) => budget.consume_bytes(s.len()),
        bex_vm_types::PromptAstSimple::Media(media) => {
            // `media_fields` copies URL, name, and MIME type per expanded leaf;
            // base64 data is shared via `BexStr` and not copied per leaf.
            let mime_len = media.mime_type().as_deref().map_or(0, str::len);
            let copied = media.read_content(|content| match content {
                bex_vm_types::MediaContent::Url { url, .. } => url.len(),
                bex_vm_types::MediaContent::Base64 { name, .. } => {
                    name.as_deref().map_or(0, str::len)
                }
            });
            budget.consume_bytes(copied + mime_len)
        }
        bex_vm_types::PromptAstSimple::CacheDelimiter(args) => {
            validate_json_numbers(args, depth + 1, budget)
        }
        bex_vm_types::PromptAstSimple::Multiple(parts) => {
            for part in parts {
                validate_prompt_simple_json_numbers(part, depth + 1, budget)?;
            }
            Ok(())
        }
    }
}

fn validate_prompt_json_numbers_budgeted(
    prompt: &bex_vm_types::PromptAst,
    depth: usize,
    budget: &mut PromptBudget,
) -> Result<(), String> {
    if depth >= MAX_DEPTH {
        return Err("the value is nested too deeply to build".to_string());
    }
    budget.consume_node()?;
    match prompt {
        bex_vm_types::PromptAst::Simple(content) => {
            validate_prompt_simple_json_numbers(content, depth + 1, budget)
        }
        bex_vm_types::PromptAst::Message {
            role,
            content,
            metadata,
        } => {
            if !matches!(
                metadata,
                serde_json::Value::Null | serde_json::Value::Object(_)
            ) {
                return Err("prompt message metadata must be a JSON object or null".to_string());
            }
            budget.consume_bytes(role.len())?;
            validate_prompt_simple_json_numbers(content, depth + 1, budget)?;
            validate_json_numbers(metadata, depth + 1, budget)
        }
        bex_vm_types::PromptAst::Vec(nodes) => {
            for node in nodes {
                validate_prompt_json_numbers_budgeted(node, depth + 1, budget)?;
            }
            Ok(())
        }
    }
}

fn validate_prompt_json_numbers(
    prompt: &bex_vm_types::PromptAst,
    depth: usize,
) -> Result<(), String> {
    let mut budget = PromptBudget::new();
    validate_prompt_json_numbers_budgeted(prompt, depth, &mut budget)
}

#[cfg(test)]
mod prompt_hydrate_tests {
    use std::sync::Arc;

    use bex_vm_types::{PromptAst, PromptAstSimple};

    use super::{MAX_DEPTH, validate_prompt_json_numbers};

    #[test]
    fn rejects_non_finite_arbitrary_precision_prompt_metadata() {
        let metadata: serde_json::Value =
            serde_json::from_str(r#"{"overflow": 1e400}"#).expect("valid arbitrary_precision JSON");
        let prompt = PromptAst::Message {
            role: "user".to_string(),
            content: Arc::new(PromptAstSimple::String("hi".to_string())),
            metadata,
        };
        let err = validate_prompt_json_numbers(&prompt, 0).expect_err("1e400 must be rejected");
        assert!(
            err.contains("not representable as a bigint or finite float"),
            "{err}"
        );
    }

    #[test]
    fn accepts_representable_bigint_prompt_metadata() {
        let big = format!(r#"{{"big": 1{}}}"#, "0".repeat(400));
        let metadata: serde_json::Value =
            serde_json::from_str(&big).expect("valid arbitrary_precision JSON");
        let prompt = PromptAst::Message {
            role: "user".to_string(),
            content: Arc::new(PromptAstSimple::String("hi".to_string())),
            metadata,
        };
        validate_prompt_json_numbers(&prompt, 0).expect("representable bigint must pass");
    }

    #[test]
    fn accepts_finite_prompt_metadata_and_cache_args() {
        let metadata: serde_json::Value =
            serde_json::from_str(r#"{"temp": 0.5, "n": 42}"#).expect("valid JSON");
        let args: serde_json::Value = serde_json::from_str(r#"{"ttl": 300}"#).expect("valid JSON");
        let prompt = PromptAst::Message {
            role: "user".to_string(),
            content: Arc::new(PromptAstSimple::CacheDelimiter(args)),
            metadata,
        };
        validate_prompt_json_numbers(&prompt, 0).expect("finite metadata must pass");
    }

    #[test]
    fn rejects_non_object_prompt_message_metadata_but_allows_cache_delimiter_arrays() {
        let bad_meta: serde_json::Value = serde_json::from_str("[1]").expect("valid JSON");
        let bad_prompt = PromptAst::Message {
            role: "user".to_string(),
            content: Arc::new(PromptAstSimple::String("hi".to_string())),
            metadata: bad_meta,
        };
        let err = validate_prompt_json_numbers(&bad_prompt, 0)
            .expect_err("array message metadata must be rejected");
        assert!(err.contains("JSON object or null"), "{err}");

        let cache_array: serde_json::Value = serde_json::from_str("[1, 2]").expect("valid JSON");
        let ok_prompt = PromptAst::Message {
            role: "user".to_string(),
            content: Arc::new(PromptAstSimple::CacheDelimiter(cache_array)),
            metadata: serde_json::Value::Null,
        };
        validate_prompt_json_numbers(&ok_prompt, 0)
            .expect("CacheDelimiter array args with null message metadata must pass");
    }

    #[test]
    fn rejects_deeply_nested_prompt_metadata() {
        let mut nested = serde_json::Value::Null;
        for _ in 0..=MAX_DEPTH {
            nested = serde_json::Value::Array(vec![nested]);
        }
        let mut map = serde_json::Map::new();
        map.insert("nested".to_string(), nested);
        let prompt = PromptAst::Message {
            role: "user".to_string(),
            content: Arc::new(PromptAstSimple::String("hi".to_string())),
            metadata: serde_json::Value::Object(map),
        };
        let err = validate_prompt_json_numbers(&prompt, 0).expect_err("excessive depth must fail");
        assert!(err.contains("nested too deeply"), "{err}");
    }

    #[test]
    fn rejects_exponentially_shared_prompt_dag() {
        let mut node = Arc::new(PromptAst::Simple(Arc::new(PromptAstSimple::String(
            String::new(),
        ))));
        for _ in 0..30 {
            node = Arc::new(PromptAst::Vec(vec![Arc::clone(&node), Arc::clone(&node)]));
        }
        let err = validate_prompt_json_numbers(&node, 0)
            .expect_err("exponential shared PromptAst DAG must be rejected");
        assert!(err.contains("too many nodes"), "{err}");

        let mut simple = Arc::new(PromptAstSimple::String(String::new()));
        for _ in 0..30 {
            simple = Arc::new(PromptAstSimple::Multiple(vec![
                Arc::clone(&simple),
                Arc::clone(&simple),
            ]));
        }
        let simple_prompt = PromptAst::Simple(simple);
        let err2 = validate_prompt_json_numbers(&simple_prompt, 0)
            .expect_err("exponential shared PromptAstSimple DAG must be rejected");
        assert!(err2.contains("too many nodes"), "{err2}");
    }

    #[test]
    fn rejects_expanded_byte_bomb_prompt_dag() {
        let one_mib = "x".repeat(1024 * 1024);
        let mut node = Arc::new(PromptAst::Simple(Arc::new(PromptAstSimple::String(
            one_mib,
        ))));
        for _ in 0..8 {
            node = Arc::new(PromptAst::Vec(vec![Arc::clone(&node), Arc::clone(&node)]));
        }
        let err = validate_prompt_json_numbers(&node, 0)
            .expect_err("256 MiB expanded shared DAG must be rejected");
        assert!(err.contains("too many bytes"), "{err}");

        // Shared URL media copies its URL per leaf and must also hit the byte budget.
        let big_url = format!("https://example.com/{}", "a".repeat(1024 * 1024));
        let url_media =
            bex_vm_types::MediaValue::from_url(baml_type::ConcreteMediaKind::Image, &big_url, None);
        let mut media_node = Arc::new(PromptAst::Simple(Arc::new(PromptAstSimple::Media(
            url_media,
        ))));
        for _ in 0..8 {
            media_node = Arc::new(PromptAst::Vec(vec![
                Arc::clone(&media_node),
                Arc::clone(&media_node),
            ]));
        }
        let err_media = validate_prompt_json_numbers(&media_node, 0)
            .expect_err("256 MiB expanded shared URL media DAG must be rejected");
        assert!(err_media.contains("too many bytes"), "{err_media}");
    }
}
