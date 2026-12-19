use bex_heap::TlabHolder;
use bex_vm_types::{
    HeapPtr, MapData, Object, RealizedTy, RootHaver, RootVisitor, TypeHead, Value, ValueKind,
    types::{Array, Map},
};
use rustc_hash::FxHashMap;
use sys_types::JsonNaming;

use super::{OpenSet, STRING_MAP_REQUIRED, raise_serialize};
use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
    package_baml::{Continuation, NativeCallResult, make_to_json_callee},
};

#[derive(Clone, Copy)]
pub(super) struct WriteOptions {
    pub(super) naming: JsonNaming,
    pub(super) omit_nulls: bool,
}

impl WriteOptions {
    pub(super) const DEFAULT: Self = Self {
        naming: JsonNaming::Declared,
        omit_nulls: false,
    };

    fn writes_field(self, field: &bex_vm_types::ClassField, value: Value) -> bool {
        self.naming.shows(field.skip)
            && !((self.omit_nulls || field.json_omit_null) && value.is_null())
    }
}

pub(super) enum Finish {
    Json,
    Text { indent: String },
}

const CYCLIC_VALUE: &str = "value contains itself, so it has no JSON form";

pub(super) fn render_json(
    vm: &mut BexVm,
    value: Value,
    options: WriteOptions,
    finish: Finish,
) -> NativeCallResult {
    let mut cache = ToJsonCache::default();
    let stopped = match write(
        vm,
        value,
        options,
        &finish,
        &mut Overrides::Probe(&mut cache),
    ) {
        Ok(done) => return NativeCallResult::Done(done),
        Err(stopped) => stopped,
    };
    let pending = match (collect(vm, value, options, &mut cache), stopped) {
        (Err(error), _) => return NativeCallResult::Error(error.into()),
        (Ok(pending), Stopped::Error(error)) if pending.is_empty() => {
            return NativeCallResult::Error(error);
        }
        (Ok(pending), _) => pending,
    };
    ToJsonWalkContinuation {
        root: value,
        options,
        finish,
        pending,
        results: Vec::new(),
    }
    .next(vm)
}

pub(in crate::package_baml) fn structural_json_text(
    vm: &mut BexVm,
    value: Value,
) -> Result<String, VmRustFnError> {
    let mut sink = TextSink::new("", NonFinite::Null);
    match walk(
        vm,
        value,
        WriteOptions::DEFAULT,
        &mut Overrides::Ignore,
        &mut sink,
    ) {
        Ok(()) => Ok(sink.into_string()),
        Err(Stopped::Error(error)) => Err(error),
        Err(Stopped::Override) => unreachable!("overrides are ignored"),
    }
}

fn write(
    vm: &mut BexVm,
    value: Value,
    options: WriteOptions,
    finish: &Finish,
    overrides: &mut Overrides<'_>,
) -> Result<Value, Stopped> {
    match finish {
        Finish::Json => {
            let mut sink = ValueSink::new(super::json_alias_ty(vm));
            walk(vm, value, options, overrides, &mut sink)?;
            Ok(sink.root.unwrap_or(Value::NULL))
        }
        Finish::Text { indent } => {
            let mut sink = TextSink::new(indent, NonFinite::Refuse);
            walk(vm, value, options, overrides, &mut sink)?;
            Ok(Value::object(vm.alloc_string(sink.into_string())))
        }
    }
}

enum Overrides<'a> {
    Ignore,
    Probe(&'a mut ToJsonCache),
    Splice {
        pending: &'a [HeapPtr],
        results: &'a [Value],
        next: usize,
    },
}

enum Stopped {
    Override,
    Error(VmRustFnError),
}

impl From<VmRustFnError> for Stopped {
    fn from(error: VmRustFnError) -> Self {
        Self::Error(error)
    }
}

#[derive(Default)]
struct ToJsonCache {
    found: FxHashMap<OverrideKey, bool>,
}

#[derive(PartialEq, Eq, Hash)]
enum OverrideKey {
    Float,
    String,
    Bigint,
    Uint8Array,
    Instance(TypeHead, Box<[RealizedTy]>),
    Variant(TypeHead),
    List(RealizedTy),
    Map(RealizedTy, RealizedTy),
}

impl ToJsonCache {
    fn has_override(&mut self, vm: &BexVm, value: Value) -> Result<bool, VmInternalError> {
        let Some(ptr) = value.as_object_ptr() else {
            return Ok(false);
        };
        let key = match vm.get_object(ptr) {
            Object::Int(_) => return Ok(false),
            Object::Float(_) => OverrideKey::Float,
            Object::String(_) => OverrideKey::String,
            Object::Bigint(_) => OverrideKey::Bigint,
            Object::Uint8Array(_) => OverrideKey::Uint8Array,
            Object::Array(array) => OverrideKey::List((*array.element_ty).clone()),
            Object::Map(map) => OverrideKey::Map((*map.key_ty).clone(), (*map.value_ty).clone()),
            Object::Instance => {
                let instance = vm.get_instance(ptr).expect("an instance pointer");
                OverrideKey::Instance(instance.head(), instance.type_args().into())
            }
            Object::Variant(variant) => match vm.get_object(variant.enm) {
                Object::Enum(enm) => OverrideKey::Variant(TypeHead::new(variant.enm, enm.type_tag)),
                _ => return has_to_json_override(vm, value),
            },
            _ => return has_to_json_override(vm, value),
        };
        if let Some(&found) = self.found.get(&key) {
            return Ok(found);
        }
        let found = has_to_json_override(vm, value)?;
        self.found.insert(key, found);
        Ok(found)
    }
}

fn has_to_json_override(vm: &BexVm, value: Value) -> Result<bool, VmInternalError> {
    Ok(matches!(
        super::super::shim_rule_method(vm, value, crate::lang_items::BAML_TO_JSON, "to_json")?,
        Some(resolved) if !resolved.is_default
    ))
}

fn collect(
    vm: &BexVm,
    value: Value,
    options: WriteOptions,
    cache: &mut ToJsonCache,
) -> Result<Vec<HeapPtr>, VmInternalError> {
    let mut pending = Vec::new();
    let mut open: Vec<(HeapPtr, Vec<Value>, usize)> = Vec::new();
    let mut inside = OpenSet::default();
    let mut next = Some(value);
    loop {
        if let Some(value) = next.take()
            && let Some(ptr) = value.as_object_ptr()
        {
            if cache.has_override(vm, value)? {
                pending.push(ptr);
            } else if !inside.contains(ptr) {
                let children = children(vm, ptr, options);
                if !children.is_empty() {
                    inside.insert(ptr);
                    open.push((ptr, children, 0));
                }
            }
        }
        let Some((ptr, children, cursor)) = open.last_mut() else {
            return Ok(pending);
        };
        match children.get(*cursor) {
            Some(child) => {
                *cursor += 1;
                next = Some(*child);
            }
            None => {
                inside.remove(*ptr);
                open.pop();
            }
        }
    }
}

fn children(vm: &BexVm, ptr: HeapPtr, options: WriteOptions) -> Vec<Value> {
    match vm.get_object(ptr) {
        Object::Array(values) => values.to_vec(),
        Object::Tuple(tuple) => tuple.slot_values().collect(),
        Object::Map(map) => map
            .snapshot_entries()
            .into_iter()
            .map(|(_, value)| value)
            .collect(),
        Object::Instance => {
            let instance = vm.get_instance(ptr).expect("an instance pointer");
            instance
                .fields()
                .zip(instance.class_object().instance_fields())
                .filter_map(|(field, declared)| {
                    let value = field.as_value()?;
                    options.writes_field(declared, value).then_some(value)
                })
                .collect()
        }
        _ => Vec::new(),
    }
}

struct ToJsonWalkContinuation {
    root: Value,
    options: WriteOptions,
    finish: Finish,
    pending: Vec<HeapPtr>,
    results: Vec<Value>,
}

impl ToJsonWalkContinuation {
    fn next(self, vm: &mut BexVm) -> NativeCallResult {
        if let Some(&ptr) = self.pending.get(self.results.len()) {
            return match make_to_json_callee(vm, Value::object(ptr)) {
                Err(error) => NativeCallResult::Error(error.into()),
                Ok(Some(callee)) => NativeCallResult::YieldToCall {
                    callee,
                    args: vec![],
                    type_args: vec![],
                    continuation: Box::new(self),
                },
                Ok(None) => NativeCallResult::Error(
                    VmInternalError::OverrideWalkSkew {
                        interface: "ToJson",
                    }
                    .into(),
                ),
            };
        }
        let mut overrides = Overrides::Splice {
            pending: &self.pending,
            results: &self.results,
            next: 0,
        };
        match write(vm, self.root, self.options, &self.finish, &mut overrides) {
            Ok(done) => NativeCallResult::Done(done),
            Err(Stopped::Error(error)) => NativeCallResult::Error(error),
            Err(Stopped::Override) => unreachable!("a splicing walk does not stop at overrides"),
        }
    }
}

impl RootHaver for ToJsonWalkContinuation {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            root,
            options: _,
            finish: _,
            pending,
            results,
        } = self;
        root.visit_roots(visitor);
        pending.visit_roots(visitor);
        results.visit_roots(visitor);
    }
}

impl Continuation for ToJsonWalkContinuation {
    fn call(mut self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        self.results.push(value);
        self.next(vm)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NonFinite {
    Keep,
    Null,
    Refuse,
}

trait Sink {
    fn non_finite(&self) -> NonFinite;
    fn null(&mut self, vm: &mut BexVm);
    fn bool(&mut self, vm: &mut BexVm, b: bool);
    fn int(&mut self, vm: &mut BexVm, i: i64);
    fn float(&mut self, vm: &mut BexVm, value: Value, f: f64);
    fn bigint(&mut self, vm: &mut BexVm, value: Value);
    fn string(&mut self, vm: &mut BexVm, value: Value);
    fn text(&mut self, vm: &mut BexVm, text: &str);
    fn begin_array(&mut self, vm: &mut BexVm);
    fn item(&mut self, vm: &mut BexVm, first: bool);
    fn end_array(&mut self, vm: &mut BexVm, empty: bool);
    fn begin_object(&mut self, vm: &mut BexVm);
    fn key(&mut self, vm: &mut BexVm, first: bool, key: Key<'_>);
    fn end_object(&mut self, vm: &mut BexVm, empty: bool);
}

#[derive(Clone, Copy)]
enum Key<'k> {
    Value(Value),
    Field {
        class: HeapPtr,
        index: usize,
        text: &'k str,
    },
}

struct Frame {
    ptr: HeapPtr,
    kind: FrameKind,
    children: Vec<(Option<Slot>, Value)>,
    next: usize,
    spliced: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Array,
    Object,
}

#[derive(Clone, Copy)]
enum Slot {
    Key(Value),
    Field(HeapPtr, usize),
}

struct WritePlan {
    keys: Vec<String>,
    shared_keys: bool,
}

enum Shape {
    Float(f64),
    Int(i64),
    String,
    Bigint,
    Array(Vec<Value>),
    Map,
    Instance(HeapPtr),
    Variant(HeapPtr, usize),
    Unserializable(&'static str, &'static str),
}

enum JsonShape {
    Float(f64),
    Int(i64),
    String,
    Bigint,
    Array(Vec<Value>),
    Map,
    Variant(Option<String>),
    Null,
}

struct Walker<'o, 'a> {
    options: WriteOptions,
    overrides: &'o mut Overrides<'a>,
    frames: Vec<Frame>,
    open: OpenSet,
    plans: FxHashMap<HeapPtr, WritePlan>,
}

fn walk(
    vm: &mut BexVm,
    root: Value,
    options: WriteOptions,
    overrides: &mut Overrides<'_>,
    sink: &mut impl Sink,
) -> Result<(), Stopped> {
    let mut walker = Walker {
        options,
        overrides,
        frames: Vec::new(),
        open: OpenSet::default(),
        plans: FxHashMap::default(),
    };
    walker.visit(vm, root, false, sink)?;
    loop {
        let Some(frame) = walker.frames.last_mut() else {
            return Ok(());
        };
        let Some(&(slot, child)) = frame.children.get(frame.next) else {
            let frame = walker
                .frames
                .pop()
                .unwrap_or_else(|| unreachable!("the frame was just read"));
            if !frame.ptr.is_null() {
                walker.open.remove(frame.ptr);
            }
            match frame.kind {
                FrameKind::Array => sink.end_array(vm, frame.children.is_empty()),
                FrameKind::Object => sink.end_object(vm, frame.children.is_empty()),
            }
            continue;
        };
        let first = frame.next == 0;
        frame.next += 1;
        let spliced = frame.spliced;
        match slot {
            None => sink.item(vm, first),
            Some(Slot::Key(key)) => sink.key(vm, first, Key::Value(key)),
            Some(Slot::Field(class, index)) => {
                let text = &walker.plans[&class].keys[index];
                sink.key(vm, first, Key::Field { class, index, text });
            }
        }
        walker.visit(vm, child, spliced, sink)?;
    }
}

impl Walker<'_, '_> {
    fn path(&self, vm: &BexVm) -> String {
        use std::fmt::Write;
        let mut path = String::new();
        for frame in &self.frames {
            let Some((slot, _)) = frame
                .next
                .checked_sub(1)
                .and_then(|i| frame.children.get(i))
            else {
                continue;
            };
            let _ = match slot {
                None => write!(path, "[{}]", frame.next - 1),
                Some(Slot::Key(key)) => {
                    let key = vm
                        .as_string(key)
                        .map(bex_vm_types::BexStr::as_str)
                        .unwrap_or_default();
                    write!(path, "[{key:?}]")
                }
                Some(Slot::Field(class, index)) => {
                    write!(path, ".{}", self.plans[class].keys[*index])
                }
            };
        }
        path
    }

    fn refuse(&self, vm: &mut BexVm, message: impl Into<String>, reason: &str) -> Stopped {
        let path = self.path(vm);
        Stopped::Error(raise_serialize(vm, message, &path, reason))
    }

    fn visit(
        &mut self,
        vm: &mut BexVm,
        value: Value,
        spliced: bool,
        sink: &mut impl Sink,
    ) -> Result<(), Stopped> {
        let ptr = match value.kind() {
            ValueKind::Null | ValueKind::OmittedArg => {
                sink.null(vm);
                return Ok(());
            }
            ValueKind::Bool(b) => {
                sink.bool(vm, b);
                return Ok(());
            }
            ValueKind::Int(i) => {
                sink.int(vm, i);
                return Ok(());
            }
            ValueKind::Float(f) => return self.float(vm, value, f, sink),
            ValueKind::Object(ptr) => ptr,
        };
        if !spliced {
            match self.overrides {
                Overrides::Ignore => {}
                Overrides::Probe(cache) => {
                    if cache.has_override(vm, value).map_err(VmRustFnError::from)? {
                        return Err(Stopped::Override);
                    }
                }
                Overrides::Splice {
                    pending,
                    results,
                    next,
                } => {
                    if pending.get(*next) == Some(&ptr) {
                        let result = results.get(*next).copied().unwrap_or(Value::NULL);
                        *next += 1;
                        return self.visit(vm, result, true, sink);
                    }
                }
            }
        }
        if spliced {
            return self.visit_json(vm, value, ptr, sink);
        }
        let shape = match vm.get_object(ptr) {
            Object::Float(f) => Shape::Float(*f),
            Object::Int(i) => Shape::Int(*i),
            Object::String(_) => Shape::String,
            Object::Bigint(_) => Shape::Bigint,
            Object::Array(values) => Shape::Array(values.to_vec()),
            Object::Tuple(tuple) => Shape::Array(tuple.slot_values().collect()),
            Object::Map(_) => Shape::Map,
            Object::Instance => {
                Shape::Instance(vm.get_instance(ptr).expect("an instance pointer").class())
            }
            Object::Variant(variant) => Shape::Variant(variant.enm, variant.index),
            Object::Uint8Array(_) => Shape::Unserializable(
                "uint8array requires explicit encoding (use to_base64() or to_hex())",
                "uint8array",
            ),
            Object::Function(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::GenericFunction(_)
            | Object::HostClosure(_) => {
                Shape::Unserializable("a function has no JSON form", "function")
            }
            Object::Future(_) => {
                Shape::Unserializable("a future has no JSON form (await it first)", "future")
            }
            Object::RustInstance(_) => Shape::Unserializable(
                "a value whose state lives in the runtime has no JSON form",
                "unserializable",
            ),
            _ => Shape::Unserializable("value has no json representation", "unserializable"),
        };
        match shape {
            Shape::Float(f) => self.float(vm, value, f, sink)?,
            Shape::Int(i) => sink.int(vm, i),
            Shape::String => sink.string(vm, value),
            Shape::Bigint => sink.bigint(vm, value),
            Shape::Array(values) => self.open_array(vm, ptr, values, false, sink)?,
            Shape::Map => self.open_map(vm, ptr, false, sink)?,
            Shape::Instance(class) => self.open_instance(vm, ptr, class, sink)?,
            Shape::Variant(enm, index) => {
                let name = match vm.get_object(enm) {
                    Object::Enum(e) => match e.variants.get(index) {
                        Some(v) if self.options.naming.shows(v.skip) => Ok(self
                            .options
                            .naming
                            .key(&v.name, v.alias.as_deref(), v.json_rename.as_deref())
                            .to_owned()),
                        Some(v) => Err(format!("{}.{}", e.name(), v.name)),
                        None => Ok(String::new()),
                    },
                    _ => {
                        return Err(self.refuse(
                            vm,
                            "enum variant points to non-enum object",
                            "enum",
                        ));
                    }
                };
                match name {
                    Ok(name) => sink.text(vm, &name),
                    Err(skipped) => {
                        return Err(self.refuse(
                            vm,
                            format!(
                                "enum variant `{skipped}` is `@skip`, so JSON has no name for it"
                            ),
                            "enum",
                        ));
                    }
                }
            }
            Shape::Unserializable(message, reason) => {
                return Err(self.refuse(vm, message, reason));
            }
        }
        Ok(())
    }

    fn float(
        &self,
        vm: &mut BexVm,
        value: Value,
        f: f64,
        sink: &mut impl Sink,
    ) -> Result<(), Stopped> {
        if f.is_finite() {
            sink.float(vm, value, f);
            return Ok(());
        }
        match sink.non_finite() {
            NonFinite::Keep => sink.float(vm, value, f),
            NonFinite::Null => sink.null(vm),
            NonFinite::Refuse => {
                return Err(self.refuse(
                    vm,
                    format!("{f} has no JSON form: a JSON number is finite"),
                    "non_finite",
                ));
            }
        }
        Ok(())
    }

    fn visit_json(
        &mut self,
        vm: &mut BexVm,
        value: Value,
        ptr: HeapPtr,
        sink: &mut impl Sink,
    ) -> Result<(), Stopped> {
        let shape = match vm.get_object(ptr) {
            Object::Float(f) => JsonShape::Float(*f),
            Object::Int(i) => JsonShape::Int(*i),
            Object::String(_) => JsonShape::String,
            Object::Bigint(_) => JsonShape::Bigint,
            Object::Array(values) => JsonShape::Array(values.to_vec()),
            Object::Tuple(tuple) => JsonShape::Array(tuple.slot_values().collect()),
            Object::Map(_) => JsonShape::Map,
            Object::Variant(variant) => JsonShape::Variant(match vm.get_object(variant.enm) {
                Object::Enum(e) => e.variants.get(variant.index).map(|v| v.name.clone()),
                _ => None,
            }),
            Object::Tombstone => Object::tombstone_reached(),
            _ => JsonShape::Null,
        };
        match shape {
            JsonShape::Float(f) => self.float(vm, value, f, sink)?,
            JsonShape::Int(i) => sink.int(vm, i),
            JsonShape::Null | JsonShape::Variant(None) => sink.null(vm),
            JsonShape::String => sink.string(vm, value),
            JsonShape::Bigint => sink.bigint(vm, value),
            JsonShape::Array(values) => self.open_array(vm, ptr, values, true, sink)?,
            JsonShape::Map => self.open_map(vm, ptr, true, sink)?,
            JsonShape::Variant(Some(name)) => sink.text(vm, &name),
        }
        Ok(())
    }

    fn push(
        &mut self,
        vm: &mut BexVm,
        ptr: HeapPtr,
        kind: FrameKind,
        children: Vec<(Option<Slot>, Value)>,
        spliced: bool,
    ) -> Result<(), Stopped> {
        if self.open.contains(ptr) {
            return Err(self.refuse(vm, CYCLIC_VALUE, "cycle"));
        }
        self.open.insert(ptr);
        self.frames.push(Frame {
            ptr,
            kind,
            children,
            next: 0,
            spliced,
        });
        Ok(())
    }

    fn open_array(
        &mut self,
        vm: &mut BexVm,
        ptr: HeapPtr,
        values: Vec<Value>,
        spliced: bool,
        sink: &mut impl Sink,
    ) -> Result<(), Stopped> {
        let children = values.into_iter().map(|value| (None, value)).collect();
        self.push(vm, ptr, FrameKind::Array, children, spliced)?;
        sink.begin_array(vm);
        Ok(())
    }

    fn open_map(
        &mut self,
        vm: &mut BexVm,
        ptr: HeapPtr,
        spliced: bool,
        sink: &mut impl Sink,
    ) -> Result<(), Stopped> {
        let Object::Map(map) = vm.get_object(ptr) else {
            unreachable!("the value was just read as a map")
        };
        if !super::string_keyed(vm, map) {
            return Err(self.refuse(vm, STRING_MAP_REQUIRED, "map_key"));
        }
        let children = map
            .snapshot_entries()
            .into_iter()
            .map(|(key, value)| (Some(Slot::Key(key)), value))
            .collect();
        self.push(vm, ptr, FrameKind::Object, children, spliced)?;
        sink.begin_object(vm);
        Ok(())
    }

    fn open_instance(
        &mut self,
        vm: &mut BexVm,
        ptr: HeapPtr,
        class: HeapPtr,
        sink: &mut impl Sink,
    ) -> Result<(), Stopped> {
        let plan = match vm.get_object(class) {
            Object::Class(declaration) => (!self.plans.contains_key(&class)).then(|| {
                let keys: Vec<String> = declaration
                    .instance_fields()
                    .iter()
                    .map(|field| {
                        self.options
                            .naming
                            .key(
                                &field.name,
                                field.alias.as_deref(),
                                field.json_rename.as_deref(),
                            )
                            .to_owned()
                    })
                    .collect();
                let keyed = |field: &bex_vm_types::ClassField| {
                    self.options.naming.shows(field.skip) && !field.json_flatten
                };
                let shared_keys =
                    declaration
                        .instance_fields()
                        .iter()
                        .enumerate()
                        .any(|(i, field)| {
                            keyed(field)
                                && declaration.instance_fields()[..i]
                                    .iter()
                                    .enumerate()
                                    .any(|(j, other)| keyed(other) && keys[i] == keys[j])
                        });
                WritePlan { keys, shared_keys }
            }),
            _ => {
                return Err(self.refuse(vm, "instance class pointer is not a class", "class"));
            }
        };
        if let Some(plan) = plan {
            self.plans.insert(class, plan);
        }
        let instance = vm.get_instance(ptr).expect("an instance pointer");
        let declaration = instance.class_object();
        let values: Vec<Value> = (0..declaration.instance_fields().len())
            .map(|field| vm.load_field_value(instance, field))
            .collect();
        let fallback = values
            .iter()
            .zip(declaration.instance_fields())
            .find_map(|(value, field)| field.json_fallback.then_some(*value));
        if let Some(raw) = fallback {
            return self.visit(vm, raw, false, sink);
        }
        let mut children: Vec<(Option<Slot>, Value)> = values
            .into_iter()
            .zip(declaration.instance_fields())
            .enumerate()
            .filter(|(_, (value, field))| self.options.writes_field(field, *value))
            .map(|(index, (value, _))| (Some(Slot::Field(class, index)), value))
            .collect();
        let plan = &self.plans[&class];
        if plan.shared_keys {
            let mut unique: Vec<(Option<Slot>, Value)> = Vec::with_capacity(children.len());
            for (slot, value) in children {
                let Some(Slot::Field(_, index)) = slot else {
                    unreachable!("instance children are fields")
                };
                let seen = unique.iter_mut().find(|(seen, _)| {
                    matches!(seen, Some(Slot::Field(_, i))
                        if plan.keys[*i] == plan.keys[index]
                            && !declaration.instance_fields()[*i].json_flatten
                            && !declaration.instance_fields()[index].json_flatten)
                });
                match seen {
                    Some(entry) => entry.1 = value,
                    None => unique.push((slot, value)),
                }
            }
            children = unique;
        }
        if let Some(flattened) = declaration
            .instance_fields()
            .iter()
            .position(|f| f.json_flatten)
        {
            let at = children
                .iter()
                .position(|(slot, _)| matches!(slot, Some(Slot::Field(_, i)) if *i == flattened));
            if let Some(at) = at {
                let (_, map) = children.remove(at);
                let entries = match map.as_object_ptr().map(|map| vm.get_object(map)) {
                    Some(Object::Map(map)) => map.snapshot_entries(),
                    _ => Vec::new(),
                };
                let declared: Vec<&str> = children
                    .iter()
                    .filter_map(|(slot, _)| match slot {
                        Some(Slot::Field(_, index)) => Some(plan.keys[*index].as_str()),
                        _ => None,
                    })
                    .collect();
                let written: Vec<_> = entries
                    .into_iter()
                    .filter(|(key, _)| {
                        let key = vm.as_string(key).map(bex_vm_types::BexStr::as_str);
                        key.is_ok_and(|key| !declared.contains(&key))
                    })
                    .map(|(key, value)| (Some(Slot::Key(key)), value))
                    .collect();
                children.splice(at..at, written);
            }
        }
        self.push(vm, ptr, FrameKind::Object, children, false)?;
        sink.begin_object(vm);
        Ok(())
    }
}

struct TextSink<'i> {
    out: Vec<u8>,
    indent: &'i [u8],
    level: usize,
    non_finite: NonFinite,
}

impl<'i> TextSink<'i> {
    fn new(indent: &'i str, non_finite: NonFinite) -> Self {
        Self {
            out: Vec::new(),
            indent: indent.as_bytes(),
            level: 0,
            non_finite,
        }
    }

    fn into_string(self) -> String {
        String::from_utf8(self.out).unwrap_or_else(|e| unreachable!("JSON text is UTF-8: {e}"))
    }

    fn newline(&mut self) {
        self.out.push(b'\n');
        for _ in 0..self.level {
            self.out.extend_from_slice(self.indent);
        }
    }

    fn separator(&mut self, first: bool) {
        if !first {
            self.out.push(b',');
        }
        if !self.indent.is_empty() {
            self.newline();
        }
    }

    fn close(&mut self, empty: bool, bracket: u8) {
        self.level -= 1;
        if !self.indent.is_empty() && !empty {
            self.newline();
        }
        self.out.push(bracket);
    }
}

impl Sink for TextSink<'_> {
    fn non_finite(&self) -> NonFinite {
        self.non_finite
    }

    fn null(&mut self, _: &mut BexVm) {
        self.out.extend_from_slice(b"null");
    }

    fn bool(&mut self, _: &mut BexVm, b: bool) {
        self.out
            .extend_from_slice(if b { b"true" } else { b"false" });
    }

    fn int(&mut self, _: &mut BexVm, i: i64) {
        self.out
            .extend_from_slice(itoa::Buffer::new().format(i).as_bytes());
    }

    fn float(&mut self, _: &mut BexVm, _: Value, f: f64) {
        self.out
            .extend_from_slice(zmij::Buffer::new().format_finite(f).as_bytes());
    }

    fn bigint(&mut self, vm: &mut BexVm, value: Value) {
        if let Some(Object::Bigint(b)) = value.as_object_ptr().map(|ptr| vm.get_object(ptr)) {
            self.out.extend_from_slice(b.to_string().as_bytes());
        }
    }

    fn string(&mut self, vm: &mut BexVm, value: Value) {
        if let Ok(text) = vm.as_string(&value) {
            write_escaped(&mut self.out, text.as_str());
        }
    }

    fn text(&mut self, _: &mut BexVm, text: &str) {
        write_escaped(&mut self.out, text);
    }

    fn begin_array(&mut self, _: &mut BexVm) {
        self.level += 1;
        self.out.push(b'[');
    }

    fn item(&mut self, _: &mut BexVm, first: bool) {
        self.separator(first);
    }

    fn end_array(&mut self, _: &mut BexVm, empty: bool) {
        self.close(empty, b']');
    }

    fn begin_object(&mut self, _: &mut BexVm) {
        self.level += 1;
        self.out.push(b'{');
    }

    fn key(&mut self, vm: &mut BexVm, first: bool, key: Key<'_>) {
        self.separator(first);
        match key {
            Key::Value(value) => self.string(vm, value),
            Key::Field { text, .. } => write_escaped(&mut self.out, text),
        }
        self.out
            .extend_from_slice(if self.indent.is_empty() { b":" } else { b": " });
    }

    fn end_object(&mut self, _: &mut BexVm, empty: bool) {
        self.close(empty, b'}');
    }
}

fn write_escaped(out: &mut Vec<u8>, text: &str) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    let bytes = text.as_bytes();
    let mut start = 0;
    for (i, &byte) in bytes.iter().enumerate() {
        let short = match byte {
            b'"' => b'"',
            b'\\' => b'\\',
            0x08 => b'b',
            0x0c => b'f',
            b'\n' => b'n',
            b'\r' => b'r',
            b'\t' => b't',
            0x00..=0x1f => b'u',
            _ => continue,
        };
        out.extend_from_slice(&bytes[start..i]);
        out.push(b'\\');
        out.push(short);
        if short == b'u' {
            out.extend_from_slice(b"00");
            out.push(HEX[usize::from(byte >> 4)]);
            out.push(HEX[usize::from(byte & 0xf)]);
        }
        start = i + 1;
    }
    out.extend_from_slice(&bytes[start..]);
    out.push(b'"');
}

struct ValueSink {
    json: RealizedTy,
    building: Vec<Building>,
    root: Option<Value>,
    field_keys: FxHashMap<(HeapPtr, usize), Value>,
}

enum Building {
    Array(Vec<Value>),
    Object(MapData, Option<(u64, Value)>),
}

impl ValueSink {
    fn new(json: RealizedTy) -> Self {
        Self {
            json,
            building: Vec::new(),
            root: None,
            field_keys: FxHashMap::default(),
        }
    }

    fn emit(&mut self, value: Value) {
        match self.building.last_mut() {
            None => self.root = Some(value),
            Some(Building::Array(items)) => items.push(value),
            Some(Building::Object(data, key)) => {
                let (hash, key) = key
                    .take()
                    .unwrap_or_else(|| unreachable!("an object value follows its key"));
                data.insert_hashed(hash, key, value);
            }
        }
    }
}

impl Sink for ValueSink {
    fn non_finite(&self) -> NonFinite {
        NonFinite::Keep
    }

    fn null(&mut self, _: &mut BexVm) {
        self.emit(Value::NULL);
    }

    fn bool(&mut self, _: &mut BexVm, b: bool) {
        self.emit(Value::bool(b));
    }

    fn int(&mut self, vm: &mut BexVm, i: i64) {
        let value = vm.int_value(i);
        self.emit(value);
    }

    fn float(&mut self, _: &mut BexVm, value: Value, _: f64) {
        self.emit(value);
    }

    fn bigint(&mut self, vm: &mut BexVm, value: Value) {
        let small = match value.as_object_ptr().map(|ptr| vm.get_object(ptr)) {
            Some(Object::Bigint(b)) => i64::try_from(&**b).ok(),
            _ => None,
        };
        let value = match small {
            Some(int) => vm.int_value(int),
            None => value,
        };
        self.emit(value);
    }

    fn string(&mut self, _: &mut BexVm, value: Value) {
        self.emit(value);
    }

    fn text(&mut self, vm: &mut BexVm, text: &str) {
        let value = Value::object(vm.alloc_string(text));
        self.emit(value);
    }

    fn begin_array(&mut self, _: &mut BexVm) {
        self.building.push(Building::Array(Vec::new()));
    }

    fn item(&mut self, _: &mut BexVm, _: bool) {}

    fn end_array(&mut self, vm: &mut BexVm, _: bool) {
        let Some(Building::Array(items)) = self.building.pop() else {
            unreachable!("an array ends what it began")
        };
        let array = vm.alloc(Object::Array(Array::new(self.json.clone(), items)));
        self.emit(Value::object(array));
    }

    fn begin_object(&mut self, _: &mut BexVm) {
        self.building.push(Building::Object(MapData::new(), None));
    }

    fn key(&mut self, vm: &mut BexVm, _: bool, key: Key<'_>) {
        let (hash, key) = match key {
            Key::Value(value) => {
                let hash = vm
                    .as_string(&value)
                    .map(|key| bex_vm_types::map_string_hash(key.as_str()))
                    .unwrap_or_default();
                (hash, value)
            }
            Key::Field { class, index, text } => {
                let value = *self
                    .field_keys
                    .entry((class, index))
                    .or_insert_with(|| Value::object(vm.alloc_string(text)));
                (bex_vm_types::map_string_hash(text), value)
            }
        };
        if let Some(Building::Object(_, next)) = self.building.last_mut() {
            *next = Some((hash, key));
        }
    }

    fn end_object(&mut self, vm: &mut BexVm, _: bool) {
        let Some(Building::Object(data, _)) = self.building.pop() else {
            unreachable!("an object ends what it began")
        };
        let map = vm.alloc(Object::Map(Map::new(
            RealizedTy::String,
            self.json.clone(),
            data,
        )));
        self.emit(Value::object(map));
    }
}

#[cfg(test)]
mod tests {
    use super::write_escaped;

    #[test]
    fn escapes_strings_as_serde_json_does() {
        let mut cases: Vec<String> = (0u32..0x80)
            .filter_map(char::from_u32)
            .map(|c| format!("a{c}b"))
            .collect();
        cases.extend(
            [
                "",
                "plain",
                "é",
                "日本語",
                "😀",
                "\u{2028}\u{2029}",
                "\"\\/",
                "\u{7f}\u{80}\u{ffff}",
            ]
            .map(str::to_owned),
        );
        for case in cases {
            let mut ours = Vec::new();
            write_escaped(&mut ours, &case);
            let serde = serde_json::to_string(&case).expect("a string serializes");
            assert_eq!(String::from_utf8(ours).expect("UTF-8"), serde, "{case:?}");
        }
    }

    #[test]
    fn formats_floats_as_serde_json_does() {
        let floats = [
            0.0,
            -0.0,
            1.0,
            -1.0,
            0.1,
            1.5,
            1e20,
            1e21,
            1e-7,
            123_456.789,
            1.5e300,
            -2.5e-300,
            f64::MAX,
            f64::MIN_POSITIVE,
            5e-324,
        ];
        for float in floats {
            let serde = serde_json::to_string(
                &serde_json::Number::from_f64(float).expect("a finite float"),
            )
            .expect("a number serializes");
            assert_eq!(zmij::Buffer::new().format_finite(float), serde, "{float}");
        }
    }
}
