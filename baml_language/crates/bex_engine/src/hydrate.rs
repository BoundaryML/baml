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

pub(crate) type WireTy = bex_external_types::WireTy;

const MAX_DEPTH: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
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
    NotAMember {
        found: Option<Bounded>,
        expected: Bounded,
    },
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

fn is_member(vm: &BexVm, value: Value, ty: &Ty) -> bool {
    bex_vm::value_is_member(vm, value, ty)
        .unwrap_or_else(|| normalize::is_subtype(&Ty::Unknown, ty, vm))
}

fn concrete_ty_name(vm: &BexVm, value: Value) -> Option<Bounded> {
    BexEngine::landed_ty(vm, value).map(|ty| Bounded::ty(ty.to_string()))
}

struct Hydrator<'a, H: HeapPermit<BexThread>> {
    engine: &'a BexEngine,
    holder: &'a mut H,
    peer: Peer,
    path: Vec<Segment>,
    members: HashMap<RealizedTy, SlotMembership>,
}

enum SlotMembership {
    PerValue(Box<[Option<Restricted>; bex_vm::Primitive::COUNT]>),
    ByPrimitive([Option<bool>; bex_vm::Primitive::COUNT]),
}

#[derive(Clone)]
enum Restricted {
    Always,
    Never,
    Literals(Ty),
    Whole(Ty),
}

impl Restricted {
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

    fn realized(&self, ty: &WireTy) -> Result<RealizedTy, Refusal> {
        self.engine
            .anchor_wire_ty(self.holder.proof(), self.vm(), ty)
            .map_err(|error| self.malformed(error.to_string()))
    }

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
                let class = self
                    .vm()
                    .lang_head(bex_vm::lang_items::AI_PROMPT)
                    .ok_or_else(|| self.malformed("the program declares no `ai.Prompt`"))?
                    .ptr();
                self.rust_instance(class, bex_vm_types::RustPayload::Prompt(prompt.clone()))
            }
            BexExternalValue::Adt(BexExternalAdt::Type(reflected)) => {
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

    fn resolve(&self, handle: &Handle) -> Option<HeapPtr> {
        self.engine.resolve_handle(self.holder.proof(), handle)
    }

    fn live(&self, handle: &Handle) -> Result<Value, Refusal> {
        let ptr = self.resolve(handle).ok_or_else(|| {
            self.malformed("a handle is stale or belongs to a different BAML runtime")
        })?;
        if self.peer == Peer::Host && !self.vm().get_object(ptr).is_first_class_value() {
            return Err(self.malformed("a handle refers to runtime internals, not a value"));
        }
        Ok(Value::object(ptr))
    }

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
    pub(crate) fn hydrate_host_value(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: &BexExternalValue,
    ) -> Result<Value, Refusal> {
        self.hydrate_from(Peer::Host, holder, value)
    }

    pub(crate) fn land_op_result(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: &BexExternalValue,
    ) -> Result<Value, Refusal> {
        self.hydrate_from(Peer::Runtime, holder, value)
    }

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

    pub(crate) fn land_op_value(
        &self,
        holder: &mut impl HeapPermit<BexThread>,
        value: sys_types::OpValue,
    ) -> Result<Value, Refusal> {
        Ok(match value {
            sys_types::OpValue::External(value) => self.land_op_result(holder, &value)?,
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

    pub(crate) fn landed_ty(vm: &BexVm, value: Value) -> Option<RuntimeTy> {
        vm.value_concrete_ty(value)
            .map(|concrete| RuntimeTy::from(&RealizedTy::from(concrete)))
    }
}

#[derive(Clone, Debug)]
pub(crate) enum RootedHead {
    Static(TypeHead),
    Runtime {
        handle: Handle,
        tag: baml_type::typetag::TypeTag,
    },
}

#[derive(Clone)]
pub(crate) enum HeldTy {
    Pinned(RealizedTy),
    Rooted(baml_type::RealizedTy<RootedHead>),
}

impl BexEngine {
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
