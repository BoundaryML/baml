use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use baml_type::normalize::TypeContext;
use bex_heap::TlabHolder;
use bex_vm_types::{
    Field, HeapPtr, RealizedTy, RootHaver, RootVisitor, ValueKind,
    errors::VmInternalError,
    types::{LockedContainer, LockedReadGuard, Object, Type, Value},
};

use super::{
    BamlNamespaceOps, Continuation, NativeCallResult, PackageBamlImpl, PassThroughContinuation,
    resolve,
};
use crate::BexVm;

impl BamlNamespaceOps for PackageBamlImpl {
    fn equals_equals(vm: &mut BexVm, a: &Value, b: &Value) -> NativeCallResult {
        EqualsDriver::new(*a, *b).drive(vm)
    }

    fn __dispatch_binary(vm: &mut BexVm, op_tag: i64, a: &Value, b: &Value) -> NativeCallResult {
        let (iface, method) = match op_tag {
            0 => (crate::lang_items::BAML_OPS_ADD, "add"),
            1 => (crate::lang_items::BAML_OPS_SUBTRACT, "sub"),
            2 => (crate::lang_items::BAML_OPS_MULTIPLY, "mul"),
            3 => (crate::lang_items::BAML_OPS_DIVIDE, "div"),
            4 => (crate::lang_items::BAML_OPS_REMAINDER, "rem"),
            5 => (crate::lang_items::BAML_OPS_BIT_AND, "bit_and"),
            6 => (crate::lang_items::BAML_OPS_BIT_OR, "bit_or"),
            7 => (crate::lang_items::BAML_OPS_BIT_XOR, "bit_xor"),
            8 => (crate::lang_items::BAML_OPS_SHIFT_LEFT, "shl"),
            9 => (crate::lang_items::BAML_OPS_SHIFT_RIGHT, "shr"),
            _ => {
                return NativeCallResult::from(VmInternalError::UnresolvedVirtualCall {
                    method: format!("baml.ops.__dispatch_binary(op_tag={op_tag})"),
                });
            }
        };
        drive_binary_op(vm, iface, method, *a, *b)
    }
}

fn drive_binary_op(
    vm: &mut BexVm,
    iface: baml_base::LangItem,
    method: &str,
    a: Value,
    b: Value,
) -> NativeCallResult {
    let Some(rhs_ty) = vm.value_concrete_ty(b) else {
        return NativeCallResult::from(unresolved_op(iface, method));
    };
    dispatch_op(vm, iface, method, vec![a, b], &[rhs_ty.into()])
}

fn dispatch_op(
    vm: &mut BexVm,
    iface: baml_base::LangItem,
    method: &str,
    args: Vec<Value>,
    iface_args: &[RealizedTy],
) -> NativeCallResult {
    let Some(op_head) = vm.lang_head(iface) else {
        return NativeCallResult::from(unresolved_op(iface, method));
    };
    let Some(self_ty) = vm.value_concrete_ty(args[0]) else {
        return NativeCallResult::from(unresolved_op(iface, method));
    };
    let resolver = resolve::ImplResolver::for_value(vm, args[0]);
    let Some(implementation) =
        resolver.resolve_implementation(&self_ty.into(), op_head, iface_args)
    else {
        return NativeCallResult::from(unresolved_op(iface, method));
    };
    let (callee, type_args) = match resolver.implementation_method(&implementation, method) {
        Ok(resolved) => resolved,
        Err(e) => return NativeCallResult::from(e),
    };
    NativeCallResult::YieldToCall {
        callee,
        args,
        type_args,
        continuation: Box::new(PassThroughContinuation),
    }
}

fn unresolved_op(iface: baml_base::LangItem, method: &str) -> VmInternalError {
    VmInternalError::UnresolvedVirtualCall {
        method: format!("{iface}.{method}"),
    }
}

enum Cmp {
    Continue,
    NotEqual,
    Yield {
        callee: HeapPtr,
        args: Vec<Value>,
        type_args: Vec<RealizedTy>,
    },
    Error(VmInternalError),
}

const fn step(equal: bool) -> Cmp {
    if equal { Cmp::Continue } else { Cmp::NotEqual }
}

fn lock_pair_ordered<'g, T>(
    pa: HeapPtr,
    a: &'g LockedContainer<T>,
    pb: HeapPtr,
    b: &'g LockedContainer<T>,
) -> (LockedReadGuard<'g, T>, LockedReadGuard<'g, T>) {
    debug_assert_ne!(pa, pb, "lock_pair_ordered requires distinct containers");
    if pa < pb {
        let ga = a.lock();
        let gb = b.lock();
        (ga, gb)
    } else {
        let gb = b.lock();
        let ga = a.lock();
        (ga, gb)
    }
}

fn resolve_cells(vm: &BexVm, mut v: Value) -> Option<Value> {
    let mut seen: Option<HashSet<HeapPtr>> = None;
    loop {
        let ValueKind::Object(ptr) = v.kind() else {
            return Some(v);
        };
        let Object::Cell(cell) = vm.get_object(ptr) else {
            return Some(v);
        };
        if !seen.get_or_insert_with(HashSet::new).insert(ptr) {
            return None;
        }
        v = cell.load();
    }
}

struct EqualsDriver {
    stack: Vec<(Value, Value)>,
    visited: HashSet<(HeapPtr, HeapPtr)>,
    visited_log: Vec<(HeapPtr, HeapPtr)>,
    map_entries: Vec<MapEntryComparison>,
    key_branches: Vec<MapKeyBranch>,
}

struct MapEntryComparison {
    key: Value,
    value: Value,
    candidates: Vec<(Value, Value)>,
}

struct MapKeyBranch {
    entry: MapEntryComparison,
    candidate_value: Value,
    map_entries: Vec<MapEntryComparison>,
    visited_checkpoint: usize,
}

impl EqualsDriver {
    fn new(a: Value, b: Value) -> Self {
        Self {
            stack: vec![(a, b)],
            visited: HashSet::new(),
            visited_log: Vec::new(),
            map_entries: Vec::new(),
            key_branches: Vec::new(),
        }
    }

    fn drive(mut self, vm: &mut BexVm) -> NativeCallResult {
        loop {
            let Some((a, b)) = self.stack.pop() else {
                let Some(mut entry) = self.map_entries.pop() else {
                    if self.finish_map_key(true) {
                        continue;
                    }
                    return NativeCallResult::Done(Value::bool(true));
                };
                let Some((key, candidate_value)) = entry.candidates.pop() else {
                    if self.finish_map_key(false) {
                        continue;
                    }
                    return NativeCallResult::Done(Value::bool(false));
                };
                self.stack.push((entry.key, key));
                self.key_branches.push(MapKeyBranch {
                    entry,
                    candidate_value,
                    map_entries: std::mem::take(&mut self.map_entries),
                    visited_checkpoint: self.visited_log.len(),
                });
                continue;
            };
            match self.compare_one(vm, a, b) {
                Cmp::Continue => {}
                Cmp::NotEqual => {
                    if !self.finish_map_key(false) {
                        return NativeCallResult::Done(Value::bool(false));
                    }
                }
                Cmp::Error(e) => return NativeCallResult::from(e),
                Cmp::Yield {
                    callee,
                    args,
                    type_args,
                } => {
                    return NativeCallResult::YieldToCall {
                        callee,
                        args,
                        type_args,
                        continuation: Box::new(self),
                    };
                }
            }
        }
    }

    fn finish_map_key(&mut self, equal: bool) -> bool {
        let Some(branch) = self.key_branches.pop() else {
            return false;
        };
        self.stack.clear();
        self.map_entries = branch.map_entries;
        while self.visited_log.len() > branch.visited_checkpoint {
            self.visited.remove(&self.visited_log.pop().unwrap());
        }
        if equal {
            self.stack
                .push((branch.entry.value, branch.candidate_value));
        } else {
            self.map_entries.push(branch.entry);
        }
        true
    }

    fn compare_one(&mut self, vm: &BexVm, a: Value, b: Value) -> Cmp {
        let (Some(a), Some(b)) = (resolve_cells(vm, a), resolve_cells(vm, b)) else {
            return Cmp::NotEqual;
        };
        if a == b {
            return Cmp::Continue;
        }
        match (a.kind(), b.kind()) {
            (ValueKind::Null, ValueKind::Null) | (ValueKind::OmittedArg, ValueKind::OmittedArg) => {
                Cmp::Continue
            }
            (ValueKind::Int(x), ValueKind::Int(y)) => step(x == y),
            (ValueKind::Bool(x), ValueKind::Bool(y)) => step(x == y),
            (ValueKind::Float(_), ValueKind::Float(_) | ValueKind::Object(_))
            | (ValueKind::Object(_), ValueKind::Float(_)) => match (a.as_float(), b.as_float()) {
                (Some(x), Some(y)) => step(bex_vm_types::float_order::eq(x, y)),
                _ => Cmp::NotEqual,
            },
            (ValueKind::Object(pa), ValueKind::Object(pb)) => {
                let key = if pa < pb { (pa, pb) } else { (pb, pa) };
                if !self.visited.insert(key) {
                    return Cmp::Continue;
                }
                self.visited_log.push(key);
                self.compare_objects(vm, pa, pb)
            }
            (
                ValueKind::Null
                | ValueKind::OmittedArg
                | ValueKind::Int(_)
                | ValueKind::Bool(_)
                | ValueKind::Float(_)
                | ValueKind::Object(_),
                _,
            ) => Cmp::NotEqual,
        }
    }

    fn compare_instances(&mut self, vm: &BexVm, pa: HeapPtr, pb: HeapPtr) -> Cmp {
        let x = vm.get_instance(pa).expect("an instance pointer");
        let y = vm.get_instance(pb).expect("an instance pointer");
        if x.class() != y.class()
            || !resolve::ImplResolver::new(vm).ty_args_equivalent(x.type_args(), y.type_args())
        {
            return Cmp::NotEqual;
        }
        match value_concrete_ty(vm, pa).map(|ty| resolve_equals_eq(vm, Value::object(pa), &ty)) {
            Some(Ok(Some((callee, type_args)))) => {
                return Cmp::Yield {
                    callee,
                    args: vec![Value::object(pa), Value::object(pb)],
                    type_args,
                };
            }
            Some(Err(e)) => return Cmp::Error(e),
            Some(Ok(None)) | None => {}
        }
        for (fx, fy) in x.fields().zip(y.fields()) {
            match (fx, fy) {
                (Field::Value(fx), Field::Value(fy)) => self.stack.push((fx, fy)),
                (Field::Float(fx), Field::Float(fy)) if bex_vm_types::float_order::eq(fx, fy) => {}
                (Field::Int(ix), Field::Int(iy)) if ix == iy => {}
                (Field::Value(_) | Field::Float(_) | Field::Int(_), _) => return Cmp::NotEqual,
            }
        }
        Cmp::Continue
    }

    fn compare_objects(&mut self, vm: &BexVm, pa: HeapPtr, pb: HeapPtr) -> Cmp {
        debug_assert_ne!(pa, pb, "compare_objects requires distinct objects");
        match (vm.get_object(pa), vm.get_object(pb)) {
            (Object::Cell(_), _) | (_, Object::Cell(_)) => Cmp::NotEqual,

            (Object::Float(x), Object::Float(y)) => step(bex_vm_types::float_order::eq(*x, *y)),
            (Object::Float(_), _) => Cmp::NotEqual,
            (Object::Int(x), Object::Int(y)) => step(x == y),
            (Object::Int(_), _) => Cmp::NotEqual,
            (Object::String(x), Object::String(y)) => step(x == y),
            (Object::String(_), _) => Cmp::NotEqual,
            (Object::Bigint(x), Object::Bigint(y)) => step(x == y),
            (Object::Bigint(_), _) => Cmp::NotEqual,
            (Object::Uint8Array(x), Object::Uint8Array(y)) => {
                let (xs, ys) = lock_pair_ordered(pa, x, pb, y);
                step(xs.as_slice() == ys.as_slice())
            }
            (Object::Uint8Array(_), _) => Cmp::NotEqual,

            (Object::Array(x), Object::Array(y)) => {
                let (xs, ys) = lock_pair_ordered(pa, &x.data, pb, &y.data);
                if xs.len() != ys.len() {
                    return Cmp::NotEqual;
                }
                self.stack
                    .extend(xs.iter().copied().zip(ys.iter().copied()));
                Cmp::Continue
            }
            (Object::Array(_), _) => Cmp::NotEqual,

            (Object::Tuple(x), Object::Tuple(y)) => {
                if x.len() != y.len() {
                    return Cmp::NotEqual;
                }
                self.stack.extend(x.slot_values().zip(y.slot_values()));
                Cmp::Continue
            }
            (Object::Tuple(_), _) => Cmp::NotEqual,

            (Object::Map(x), Object::Map(y)) => {
                let (xs, ys) = lock_pair_ordered(pa, &x.data, pb, &y.data);
                if xs.len() != ys.len() {
                    return Cmp::NotEqual;
                }
                let mut buckets: HashMap<u64, Vec<(Value, Value)>> = HashMap::new();
                for (_, entry) in ys.entries() {
                    buckets
                        .entry(entry.hash)
                        .or_default()
                        .push((entry.key, entry.value));
                }
                for (_, entry) in xs.entries() {
                    let Some(candidates) = buckets.get(&entry.hash) else {
                        return Cmp::NotEqual;
                    };
                    self.map_entries.push(MapEntryComparison {
                        key: entry.key,
                        value: entry.value,
                        candidates: candidates.clone(),
                    });
                }
                Cmp::Continue
            }
            (Object::Map(_), _) => Cmp::NotEqual,

            (Object::Variant(x), Object::Variant(y)) => {
                if x.enm != y.enm {
                    return Cmp::NotEqual;
                }
                match value_concrete_ty(vm, pa)
                    .map(|ty| resolve_equals_eq(vm, Value::object(pa), &ty))
                {
                    Some(Ok(Some((callee, type_args)))) => {
                        return Cmp::Yield {
                            callee,
                            args: vec![Value::object(pa), Value::object(pb)],
                            type_args,
                        };
                    }
                    Some(Err(e)) => return Cmp::Error(e),
                    Some(Ok(None)) | None => {}
                }
                step(x.index == y.index)
            }
            (Object::Variant(_), _) => Cmp::NotEqual,
            (Object::Instance, Object::Instance) => self.compare_instances(vm, pa, pb),
            (Object::Instance, _) => Cmp::NotEqual,

            (Object::BoundMethod(x), Object::BoundMethod(y)) => {
                step(
                    x.function == y.function
                        && x.receiver == y.receiver
                        && resolve::ImplResolver::new(vm)
                            .ty_args_equivalent(&x.type_args, &y.type_args),
                )
            }
            (Object::BoundMethod(_), _) => Cmp::NotEqual,
            (Object::GenericFunction(x), Object::GenericFunction(y)) => {
                let same_function = (x.function == y.function
                    && x.runtime_package == y.runtime_package)
                    || (vm.hotswap_enabled()
                        && matches!(
                            (
                                vm.generic_function_authored_ptr(x),
                                vm.generic_function_authored_ptr(y),
                            ),
                            (Ok(a), Ok(b)) if a == b
                        ));
                step(
                    same_function
                        && resolve::ImplResolver::new(vm)
                            .ty_args_equivalent(&x.type_args, &y.type_args),
                )
            }
            (Object::GenericFunction(_), _) => Cmp::NotEqual,
            (Object::HostClosure(x), Object::HostClosure(y)) => {
                step(Arc::ptr_eq(&x.handle, &y.handle))
            }
            (Object::HostClosure(_), _) => Cmp::NotEqual,
            (Object::Future(x), Object::Future(y)) => step(x.id() == y.id()),
            (Object::Future(_), _) => Cmp::NotEqual,

            (Object::Type(x), Object::Type(y)) => step(vm.equivalent(x.ty.as_ty(), y.ty.as_ty())),
            (Object::Type(_), _) => Cmp::NotEqual,

            #[cfg(feature = "heap_debug")]
            (Object::Sentinel(_), _) => Cmp::NotEqual,

            (Object::Tombstone, _) => Object::tombstone_reached(),

            (Object::RustInstance(x), Object::RustInstance(y)) => {
                if x.class != y.class
                    || !resolve::ImplResolver::new(vm)
                        .ty_args_equivalent(&x.class_type_args, &y.class_type_args)
                {
                    return Cmp::NotEqual;
                }
                match value_concrete_ty(vm, pa)
                    .map(|ty| resolve_equals_eq(vm, Value::object(pa), &ty))
                {
                    Some(Ok(Some((callee, type_args)))) => {
                        return Cmp::Yield {
                            callee,
                            args: vec![Value::object(pa), Value::object(pb)],
                            type_args,
                        };
                    }
                    Some(Err(e)) => return Cmp::Error(e),
                    Some(Ok(None)) | None => {}
                }
                match (&x.payload, &y.payload) {
                    (
                        bex_vm_types::RustPayload::SpanId(x),
                        bex_vm_types::RustPayload::SpanId(y),
                    ) => step(x == y),
                    (
                        bex_vm_types::RustPayload::HostValue(x),
                        bex_vm_types::RustPayload::HostValue(y),
                    ) => step(std::sync::Arc::ptr_eq(x, y)),
                    (
                        bex_vm_types::RustPayload::CancelToken(x),
                        bex_vm_types::RustPayload::CancelToken(y),
                    ) => step(std::sync::Arc::ptr_eq(x, y)),
                    (
                        bex_vm_types::RustPayload::Prompt(x),
                        bex_vm_types::RustPayload::Prompt(y),
                    ) => step(x == y),
                    (bex_vm_types::RustPayload::Regex(x), bex_vm_types::RustPayload::Regex(y)) => {
                        step(x == y)
                    }
                    (
                        bex_vm_types::RustPayload::CsvRecord(x),
                        bex_vm_types::RustPayload::CsvRecord(y),
                    ) => step(x == y),
                    (
                        bex_vm_types::RustPayload::Foreign(_)
                        | bex_vm_types::RustPayload::DefaultHasher(_)
                        | bex_vm_types::RustPayload::Sha256(_)
                        | bex_vm_types::RustPayload::Aes256GcmSiv(_)
                        | bex_vm_types::RustPayload::Aes128GcmSiv(_)
                        | bex_vm_types::RustPayload::ChaCha20Poly1305(_)
                        | bex_vm_types::RustPayload::XChaCha20Poly1305(_)
                        | bex_vm_types::RustPayload::Regex(_)
                        | bex_vm_types::RustPayload::CsvRecord(_)
                        | bex_vm_types::RustPayload::Semaphore(_)
                        | bex_vm_types::RustPayload::Permit(_)
                        | bex_vm_types::RustPayload::Ticket(_)
                        | bex_vm_types::RustPayload::CancelToken(_)
                        | bex_vm_types::RustPayload::SpanId(_)
                        | bex_vm_types::RustPayload::TraceOptions(_)
                        | bex_vm_types::RustPayload::ReservedSpan(_)
                        | bex_vm_types::RustPayload::File(_)
                        | bex_vm_types::RustPayload::Glob(_)
                        | bex_vm_types::RustPayload::OutputFormat(_)
                        | bex_vm_types::RustPayload::Lock(_)
                        | bex_vm_types::RustPayload::TcpStream(_)
                        | bex_vm_types::RustPayload::TcpListener(_)
                        | bex_vm_types::RustPayload::UdpSocket(_)
                        | bex_vm_types::RustPayload::Xoshiro256PlusPlus(_)
                        | bex_vm_types::RustPayload::ChaCha20(_)
                        | bex_vm_types::RustPayload::InterfaceWitness(_)
                        | bex_vm_types::RustPayload::CsvReader(_)
                        | bex_vm_types::RustPayload::CsvWriter(_)
                        | bex_vm_types::RustPayload::ClassBuilder(_)
                        | bex_vm_types::RustPayload::ChildProcess(_)
                        | bex_vm_types::RustPayload::ReadPipe(_)
                        | bex_vm_types::RustPayload::WritePipe(_)
                        | bex_vm_types::RustPayload::WebSocket(_)
                        | bex_vm_types::RustPayload::HttpBody(_)
                        | bex_vm_types::RustPayload::SseStream(_)
                        | bex_vm_types::RustPayload::HttpServer(_)
                        | bex_vm_types::RustPayload::TlsKeys(_)
                        | bex_vm_types::RustPayload::HostValue(_)
                        | bex_vm_types::RustPayload::Prompt(_),
                        _,
                    ) => Cmp::NotEqual,
                }
            }
            (Object::RustInstance(_), _) => Cmp::NotEqual,

            (Object::Function(_), Object::Function(_))
            | (Object::Interface(_), Object::Interface(_))
            | (Object::Package(_), Object::Package(_))
            | (Object::ImplRule(_), Object::ImplRule(_))
            | (Object::Closure(_), Object::Closure(_))
            | (Object::Class(_), Object::Class(_))
            | (Object::Enum(_), Object::Enum(_))
            | (Object::TypeAlias(_), Object::TypeAlias(_)) => step(pa == pb),
            (
                Object::Function(_)
                | Object::Interface(_)
                | Object::Package(_)
                | Object::ImplRule(_)
                | Object::Closure(_)
                | Object::Class(_)
                | Object::Enum(_)
                | Object::TypeAlias(_),
                _,
            ) => Cmp::NotEqual,
        }
    }
}

impl RootHaver for MapEntryComparison {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            key,
            value,
            candidates,
        } = self;
        key.visit_roots(visitor);
        value.visit_roots(visitor);
        candidates.visit_roots(visitor);
    }
}

impl RootHaver for MapKeyBranch {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            entry,
            candidate_value,
            map_entries,
            visited_checkpoint: _,
        } = self;
        entry.visit_roots(visitor);
        candidate_value.visit_roots(visitor);
        map_entries.visit_roots(visitor);
    }
}

impl RootHaver for EqualsDriver {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            stack,
            visited,
            visited_log,
            map_entries,
            key_branches,
        } = self;
        stack.visit_roots(visitor);
        map_entries.visit_roots(visitor);
        key_branches.visit_roots(visitor);
        for pair in visited_log.iter_mut() {
            pair.visit_roots(visitor);
            if pair.0 > pair.1 {
                *pair = (pair.1, pair.0);
            }
        }
        *visited = visited_log.iter().copied().collect();
    }
}

impl Continuation for EqualsDriver {
    fn call(mut self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        match value.as_bool() {
            Some(true) => (*self).drive(vm),
            Some(false) => {
                if self.finish_map_key(false) {
                    (*self).drive(vm)
                } else {
                    NativeCallResult::Done(Value::bool(false))
                }
            }
            None => NativeCallResult::from(VmInternalError::TypeError {
                expected: Type::Bool,
                got: vm.type_of(&value),
            }),
        }
    }
}

fn value_concrete_ty(vm: &BexVm, ptr: HeapPtr) -> Option<RealizedTy> {
    match vm.get_object(ptr) {
        Object::RustInstance(inst) => match vm.get_object(inst.class) {
            Object::Class(class) => Some(RealizedTy::Class(
                bex_vm_types::TypeHead::new(inst.class, class.type_tag),
                Box::from(inst.class_type_args.as_slice()),
            )),
            _ => None,
        },
        Object::Instance => {
            let inst = vm.get_instance(ptr)?;
            Some(RealizedTy::Class(inst.head(), inst.type_args().into()))
        }
        Object::Variant(v) => match vm.get_object(v.enm) {
            Object::Enum(e) => Some(RealizedTy::Enum(bex_vm_types::TypeHead::new(
                v.enm, e.type_tag,
            ))),
            _ => None,
        },
        _ => None,
    }
}

fn resolve_equals_eq(
    vm: &BexVm,
    value: Value,
    concrete: &RealizedTy,
) -> Result<Option<(HeapPtr, Vec<RealizedTy>)>, VmInternalError> {
    let Some(equals_head) = vm.lang_head(crate::lang_items::BAML_OPS_EQUALS) else {
        return Err(unresolved_op(crate::lang_items::BAML_OPS_EQUALS, "eq"));
    };
    let resolver = resolve::ImplResolver::for_value(vm, value);
    let Some((rule, bound_args)) = resolver.resolve_implements_rule(concrete, equals_head, &[])
    else {
        return Ok(None);
    };
    let resolved = resolver.rule_method_impl(&rule, "eq")?;
    if resolved.is_default {
        return Ok(None);
    }
    let method = resolved.method;
    let callee = method.fqn;
    let type_args = resolver.realize_frame(&method.frame, &bound_args)?;
    Ok(Some((callee, type_args)))
}

pub(super) fn equals_structural_default(vm: &mut BexVm, a: Value, b: Value) -> NativeCallResult {
    EqualsDriver::new(a, b).drive(vm)
}

#[inline(never)]
pub(crate) fn equals_without_driver(vm: &mut BexVm, a: Value, b: Value) -> Option<bool> {
    if a == b {
        return Some(true);
    }
    match (a.kind(), b.kind()) {
        (ValueKind::Object(pa), ValueKind::Object(pb)) => equals_objects_without_driver(vm, pa, pb),
        (ValueKind::Float(x), ValueKind::Float(y)) => Some(bex_vm_types::float_order::eq(x, y)),
        (ValueKind::Object(ptr), _) => object_against_non_object(vm, ptr, b),
        (_, ValueKind::Object(ptr)) => object_against_non_object(vm, ptr, a),
        (
            ValueKind::Null
            | ValueKind::OmittedArg
            | ValueKind::Int(_)
            | ValueKind::Bool(_)
            | ValueKind::Float(_),
            _,
        ) => Some(false),
    }
}

fn object_against_non_object(vm: &BexVm, ptr: HeapPtr, other: Value) -> Option<bool> {
    match vm.get_object(ptr) {
        Object::Cell(_) => None,
        Object::Float(boxed) => Some(match other.kind() {
            ValueKind::Float(x) => bex_vm_types::float_order::eq(*boxed, x),
            _ => false,
        }),
        _ => Some(false),
    }
}

fn equals_objects_without_driver(vm: &mut BexVm, pa: HeapPtr, pb: HeapPtr) -> Option<bool> {
    let (enm, index_a, index_b) = match (vm.get_object(pa), vm.get_object(pb)) {
        (Object::Variant(x), Object::Variant(y)) => {
            if x.enm != y.enm {
                return Some(false);
            }
            (x.enm, x.index, y.index)
        }
        (Object::String(x), Object::String(y)) => return Some(x == y),
        (Object::Float(x), Object::Float(y)) => {
            return Some(bex_vm_types::float_order::eq(*x, *y));
        }
        (Object::Int(x), Object::Int(y)) => return Some(x == y),
        _ => return None,
    };
    enum_equality_is_structural(vm, enm, pa).then_some(index_a == index_b)
}

fn enum_equality_is_structural(vm: &mut BexVm, enm: HeapPtr, variant: HeapPtr) -> bool {
    if !vm.heap.is_compile_time_ptr(enm) || !vm.current_runtime_package().is_null() {
        return false;
    }
    let generation = vm.dynamic_dispatch.generation();
    if let Some(structural) = vm.enum_equals_memo.get(generation, enm) {
        return structural;
    }
    let structural = matches!(
        value_concrete_ty(vm, variant).map(|ty| resolve_equals_eq(vm, Value::object(variant), &ty)),
        Some(Ok(None))
    );
    if vm.dynamic_dispatch.generation() == generation {
        vm.enum_equals_memo.insert(generation, enm, structural);
    }
    structural
}

#[derive(Debug, Default)]
pub(crate) struct EnumEqualsMemo {
    generation: u64,
    entries: Vec<(HeapPtr, bool)>,
}

impl EnumEqualsMemo {
    const CAPACITY: usize = 16;

    fn get(&mut self, generation: u64, enm: HeapPtr) -> Option<bool> {
        if self.generation != generation {
            self.generation = generation;
            self.entries.clear();
            return None;
        }
        self.entries
            .iter()
            .find_map(|&(entry, structural)| (entry == enm).then_some(structural))
    }

    fn insert(&mut self, generation: u64, enm: HeapPtr, structural: bool) {
        if self.generation != generation {
            self.generation = generation;
            self.entries.clear();
        }
        if self.entries.len() >= Self::CAPACITY {
            self.entries.clear();
        }
        self.entries.push((enm, structural));
    }
}

fn ordering_from_value(vm: &BexVm, value: Value) -> Option<std::cmp::Ordering> {
    let ptr = value.as_object_ptr()?;
    let Object::Variant(variant) = vm.get_object(ptr) else {
        return None;
    };
    let Object::Enum(enm) = vm.get_object(variant.enm) else {
        return None;
    };
    match enm.variants.get(variant.index)?.name.as_str() {
        "Less" => Some(std::cmp::Ordering::Less),
        "Equal" => Some(std::cmp::Ordering::Equal),
        "Greater" => Some(std::cmp::Ordering::Greater),
        _ => None,
    }
}

enum CompareStep {
    Pair(Value, Value),
    Decided(std::cmp::Ordering),
}

struct CompareDriver {
    stack: Vec<CompareStep>,
    visited: HashSet<(HeapPtr, HeapPtr)>,
}

enum SlotOrder {
    Decided(std::cmp::Ordering),
    Tuple(Vec<Value>, Vec<Value>),
    Dispatch {
        callee: HeapPtr,
        args: Vec<Value>,
        type_args: Vec<RealizedTy>,
    },
}

impl CompareDriver {
    fn drive(mut self: Box<Self>, vm: &mut BexVm) -> NativeCallResult {
        while let Some(step) = self.stack.pop() {
            let (a, b) = match step {
                CompareStep::Decided(std::cmp::Ordering::Equal) => continue,
                CompareStep::Decided(ordering) => return ordering_result(vm, ordering),
                CompareStep::Pair(a, b) => (a, b),
            };
            match order_slots(vm, a, b, &mut self.visited) {
                Ok(SlotOrder::Decided(std::cmp::Ordering::Equal)) => {}
                Ok(SlotOrder::Decided(ordering)) => return ordering_result(vm, ordering),
                Ok(SlotOrder::Tuple(xs, ys)) => {
                    self.stack
                        .push(CompareStep::Decided(xs.len().cmp(&ys.len())));
                    self.stack.extend(
                        xs.into_iter()
                            .zip(ys)
                            .rev()
                            .map(|(x, y)| CompareStep::Pair(x, y)),
                    );
                }
                Ok(SlotOrder::Dispatch {
                    callee,
                    args,
                    type_args,
                }) => {
                    return NativeCallResult::YieldToCall {
                        callee,
                        args,
                        type_args,
                        continuation: self,
                    };
                }
                Err(e) => return NativeCallResult::from(e),
            }
        }
        ordering_result(vm, std::cmp::Ordering::Equal)
    }
}

fn order_slots(
    vm: &BexVm,
    a: Value,
    b: Value,
    visited: &mut HashSet<(HeapPtr, HeapPtr)>,
) -> Result<SlotOrder, VmInternalError> {
    let (Some(a), Some(b)) = (resolve_cells(vm, a), resolve_cells(vm, b)) else {
        return Err(unresolved_op(crate::lang_items::BAML_OPS_COMPARE, "cmp"));
    };
    match (a.kind(), b.kind()) {
        (ValueKind::Int(x), ValueKind::Int(y)) => return Ok(SlotOrder::Decided(x.cmp(&y))),
        (ValueKind::Bool(x), ValueKind::Bool(y)) => return Ok(SlotOrder::Decided(x.cmp(&y))),
        (ValueKind::Object(pa), ValueKind::Object(pb)) => {
            match (vm.get_object(pa), vm.get_object(pb)) {
                (Object::Float(x), Object::Float(y)) => {
                    return Ok(SlotOrder::Decided(bex_vm_types::float_order::cmp(*x, *y)));
                }
                (Object::String(x), Object::String(y)) => {
                    return Ok(SlotOrder::Decided(x.as_str().cmp(y.as_str())));
                }
                (Object::Bigint(x), Object::Bigint(y)) => return Ok(SlotOrder::Decided(x.cmp(y))),
                (Object::Tuple(x), Object::Tuple(y)) => {
                    if !visited.insert((pa, pb)) {
                        return Ok(SlotOrder::Decided(std::cmp::Ordering::Equal));
                    }
                    return Ok(SlotOrder::Tuple(
                        x.slot_values().collect(),
                        y.slot_values().collect(),
                    ));
                }
                _ => {}
            }
        }
        _ => {}
    }
    let compare = vm
        .lang_head(crate::lang_items::BAML_OPS_COMPARE)
        .ok_or_else(|| unresolved_op(crate::lang_items::BAML_OPS_COMPARE, "cmp"))?;
    let self_ty = vm
        .value_concrete_ty(a)
        .map(RealizedTy::from)
        .ok_or_else(|| unresolved_op(crate::lang_items::BAML_OPS_COMPARE, "cmp"))?;
    let resolver = resolve::ImplResolver::for_value(vm, a);
    let implementation = resolver
        .resolve_implementation(&self_ty, compare, &[])
        .ok_or_else(|| unresolved_op(crate::lang_items::BAML_OPS_COMPARE, "cmp"))?;
    let (callee, type_args) = resolver.implementation_method(&implementation, "cmp")?;
    Ok(SlotOrder::Dispatch {
        callee,
        args: vec![a, b],
        type_args,
    })
}

fn ordering_result(vm: &mut BexVm, ordering: std::cmp::Ordering) -> NativeCallResult {
    let name = match ordering {
        std::cmp::Ordering::Less => "Less",
        std::cmp::Ordering::Equal => "Equal",
        std::cmp::Ordering::Greater => "Greater",
    };
    let enm = vm.lang_object(crate::lang_items::BAML_OPS_ORDERING);
    let index = match vm.get_object(enm) {
        Object::Enum(e) => e.variants.iter().position(|v| v.name == name),
        _ => None,
    }
    .unwrap_or_else(|| unreachable!("`baml.ops.Ordering` declares the variant `{name}`"));
    NativeCallResult::Done(Value::object(vm.alloc_variant(enm, index)))
}

impl RootHaver for CompareDriver {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        for step in &mut self.stack {
            if let CompareStep::Pair(a, b) = step {
                a.visit_roots(visitor);
                b.visit_roots(visitor);
            }
        }
        let mut pairs: Vec<_> = self.visited.drain().collect();
        for pair in &mut pairs {
            pair.visit_roots(visitor);
        }
        self.visited.extend(pairs);
    }
}

impl Continuation for CompareDriver {
    fn call(self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        match ordering_from_value(vm, value) {
            Some(std::cmp::Ordering::Equal) => self.drive(vm),
            Some(ordering) => ordering_result(vm, ordering),
            None => NativeCallResult::from(VmInternalError::TypeError {
                expected: Type::Object(bex_vm_types::ObjectType::Variant),
                got: vm.type_of(&value),
            }),
        }
    }
}

pub(super) fn compare_structural_default(vm: &mut BexVm, a: Value, b: Value) -> NativeCallResult {
    Box::new(CompareDriver {
        stack: vec![CompareStep::Pair(a, b)],
        visited: HashSet::new(),
    })
    .drive(vm)
}

#[cfg(test)]
mod tests {
    use baml_type::{Name, typetag::TypeTag};
    use bex_vm_types::types::{Enum, EnumVariant, LocalName, Owner};

    use super::*;
    use crate::vm::tests::test_vm;

    fn enum_object(name: &str, tag: i64) -> Object {
        let variant = |name: &str| EnumVariant {
            name: name.into(),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            skip: false,
            json_rename: None,
        };
        Object::Enum(Box::new(Enum {
            path: LocalName::new(Vec::new(), Name::new(name)),
            type_tag: TypeTag::from_i64(baml_type::typetag::CLASS_BASE + tag),
            variants: vec![variant("A"), variant("B")],
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            owner: Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        }))
    }

    #[test]
    fn the_heap_shares_one_object_per_compile_time_variant() {
        let vm = test_vm(vec![enum_object("Left", 0), enum_object("Right", 1)]);
        for index in 0..2 {
            let enm = vm.heap.compile_time_ptr(index);
            let Object::Enum(declaration) = vm.get_object(enm) else {
                panic!("slot {index} holds an enum");
            };
            assert_eq!(declaration.shared_variants.len(), 2);
            for (variant_index, &ptr) in declaration.shared_variants.iter().enumerate() {
                assert!(vm.heap.is_compile_time_ptr(ptr));
                let Object::Variant(variant) = vm.get_object(ptr) else {
                    panic!("a shared variant is an `Object::Variant`");
                };
                assert_eq!((variant.enm, variant.index), (enm, variant_index));
            }
        }
    }

    #[test]
    fn equals_without_driver_answers_only_what_the_driver_would() {
        let mut vm = test_vm(vec![enum_object("Left", 0), enum_object("Right", 1)]);
        let (left, right) = (vm.heap.compile_time_ptr(0), vm.heap.compile_time_ptr(1));
        let mut eq = |a: Value, b: Value| equals_without_driver(&mut vm, a, b);

        assert_eq!(eq(Value::int(3), Value::int(3)), Some(true));
        assert_eq!(eq(Value::int(3), Value::int(4)), Some(false));
        assert_eq!(eq(Value::NULL, Value::NULL), Some(true));
        assert_eq!(eq(Value::NULL, Value::int(0)), Some(false));
        assert_eq!(eq(Value::bool(true), Value::int(1)), Some(false));

        let ab = Value::object(vm.tlab.alloc_string("ab".to_string()));
        let ab_again = Value::object(vm.tlab.alloc_string("ab".to_string()));
        let ac = Value::object(vm.tlab.alloc_string("ac".to_string()));
        let left_a = Value::object(vm.tlab.alloc_variant(left, 0));
        let left_a_again = Value::object(vm.tlab.alloc_variant(left, 0));
        let right_a = Value::object(vm.tlab.alloc_variant(right, 0));

        let zero = vm.tlab.float_value(0.0);
        let negative_zero = vm.tlab.float_value(-0.0);
        let one = vm.tlab.float_value(1.0);
        let nan = vm.tlab.float_value(f64::NAN);
        let nan_again = vm.tlab.float_value(f64::NAN);
        let mut eq = |a: Value, b: Value| equals_without_driver(&mut vm, a, b);
        assert_eq!(eq(negative_zero, zero), Some(true));
        assert_eq!(eq(zero, one), Some(false));
        assert_eq!(eq(nan, nan_again), Some(true));
        assert_eq!(eq(nan, one), Some(false));
        assert_eq!(eq(one, Value::int(1)), Some(false));

        assert_eq!(eq(ab, ab_again), Some(true));
        assert_eq!(eq(ab, ac), Some(false));
        assert_eq!(eq(ab, Value::NULL), Some(false));
        assert_eq!(eq(left_a, left_a), Some(true));
        assert_eq!(eq(left_a, right_a), Some(false));
        assert_eq!(eq(left_a, left_a_again), None);
    }

    #[test]
    fn the_enum_memo_forgets_its_answers_when_the_generation_moves() {
        let vm = test_vm(vec![enum_object("Left", 0), enum_object("Right", 1)]);
        let (left, right) = (vm.heap.compile_time_ptr(0), vm.heap.compile_time_ptr(1));
        let mut memo = EnumEqualsMemo::default();

        assert_eq!(memo.get(0, left), None);
        memo.insert(0, left, true);
        assert_eq!(memo.get(0, left), Some(true));
        assert_eq!(memo.get(0, right), None);

        assert_eq!(memo.get(1, left), None);
        memo.insert(1, right, false);
        assert_eq!(memo.get(1, right), Some(false));
        assert_eq!(memo.get(1, left), None);
    }
}
