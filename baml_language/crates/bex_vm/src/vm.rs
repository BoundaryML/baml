#![allow(unsafe_code)]

use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use baml_type::{IntShiftError, Name, normalize::TypeContext};
use btel_types::context::{Context, ContextPatch};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::{
    telemetry::{
        CallTypeArgs, ClockDuration, ClockInstant, FrameTelemetry, InvocationOutcome,
        TelemetryState,
    },
    vec_ext::CopyVecExt,
};

fn lower_named_type_args(
    param_names: &[String],
    type_args: IndexMap<String, bex_vm_types::RealizedTy>,
) -> Vec<bex_vm_types::RealizedTy> {
    if param_names.is_empty() {
        return type_args.into_iter().map(|(_, ty)| ty).collect();
    }
    let mut positional = vec![bex_vm_types::RealizedTy::unknown(); param_names.len()];
    for (name, ty) in type_args {
        if let Some(idx) = param_names.iter().position(|p| *p == name) {
            positional[idx] = ty;
        }
    }
    positional
}

macro_rules! verifier_unreachable {
    () => {
        if cfg!(debug_assertions) {
            unreachable!(
                "VM verifier invariant violated — a specialization/codegen bug let an \
                 unexpected operand or frame type reach an unchecked branch"
            )
        } else {
            unsafe { ::std::hint::unreachable_unchecked() }
        }
    };
}

use ::bex_heap::TlabHolder;
use ::bex_vm_types::{
    EarlyYieldCheck, RootHaver, RootVisitor, TypeHead, Weak,
    types::{ErrorClass, FutureId},
};
use ::core::any::TypeId;
#[cfg(not(target_arch = "wasm32"))]
use ::core::sync::atomic::AtomicBool;
use bex_heap::{BexHeap, Finalizable, Tlab};
use bex_vm_types::{
    BinOp, ClassShape, CmpOp, Field, FieldRef, FunctionKind, FutureRead, GlobalIndex, HeapPtr,
    InstanceRef, Object, ObjectIndex, ObjectPool, ObjectType, PanicClass, PermitProof,
    RustDataArc as _, SlotKind, SlotKindMismatch, StackIndex, UnaryOp, Value, Variant, VmGlobals,
    bytecode::{self, FieldSites, Instruction},
    types::{
        BoundMethod, Closure, ConstValue, Function, FunctionOrigin, FunctionType, Type, TypeValue,
    },
};
use indexmap::IndexMap;

use crate::{
    errors::{StackFrame, VmBamlError, VmError, VmInternalError, VmPanic, VmRustFnError, VmThrown},
    indexable::{EvalStack, EvalStackTrait},
    package_baml::{NativeCallResult, NativeFunction},
    types::ObjectTrait,
};

pub struct ObjectMut<'a> {
    object: &'a mut Object,
    debt: &'a bex_vm_types::AllocDebt,
    before: usize,
    heap: &'a BexHeap,
    finalizable_before: Finalizable,
}

impl ObjectMut<'_> {
    fn footprint(object: &mut Object) -> usize {
        let mut meter = bex_vm_types::Meter::charge();
        object.measure(&mut meter);
        meter.total()
    }
}

impl std::ops::Deref for ObjectMut<'_> {
    type Target = Object;
    fn deref(&self) -> &Object {
        self.object
    }
}

impl std::ops::DerefMut for ObjectMut<'_> {
    fn deref_mut(&mut self) -> &mut Object {
        self.object
    }
}

impl Drop for ObjectMut<'_> {
    fn drop(&mut self) {
        let after = Self::footprint(self.object);
        let before = self.before;
        let delta = if after >= before {
            isize::try_from(after - before).unwrap_or(isize::MAX)
        } else {
            isize::try_from(before - after).map_or(isize::MIN, |shrink| -shrink)
        };
        self.debt.add(delta);

        self.heap
            .note_rewrite(self.finalizable_before, Finalizable::of(self.object));
    }
}

pub(crate) mod frame_room;
pub(crate) mod frame_stack;
use frame_stack::ThreadStackBudget;
pub use frame_stack::{FrameStack, THREAD_STACK_BUDGET_BYTES};

#[derive(Clone, Copy)]
struct CallOptions<'a> {
    type_args: &'a [bex_vm_types::RealizedTy],
}

enum NativeDirect {
    NotTaken,
    Ran(Option<VmExecState>),
}

pub type BoundParts = (
    bex_vm_types::TypeHead,
    Box<[bex_vm_types::RealizedTy]>,
    Box<[(Name, bex_vm_types::RealizedTy)]>,
);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundCheck {
    Satisfied,
    NotConcrete,
    NotImplemented,
}

#[derive(Clone, Debug, Default)]
struct TakenTypeArgs {
    tys: Vec<bex_vm_types::RealizedTy>,
}

#[derive(Clone, Debug)]
struct VirtualSiteKey {
    caller_function_addr: usize,
    call_pc: usize,
    receiver: VirtualReceiverKey,
    interface_head: bex_vm_types::TypeHead,
    interface_args: Box<[bex_vm_types::RealizedTy]>,
}

#[derive(Clone, Debug)]
enum VirtualReceiverKey {
    Class {
        type_tag: i64,
        type_args: Box<[bex_vm_types::RealizedTy]>,
    },
    Other(bex_vm_types::RealizedTy),
}

#[derive(Debug, PartialEq)]
struct VirtualSiteQuery<'a> {
    caller_function_addr: usize,
    call_pc: usize,
    receiver: VirtualReceiverQuery<'a>,
    interface_head: bex_vm_types::TypeHead,
    interface_args: &'a [bex_vm_types::RealizedTy],
}

#[derive(Debug, PartialEq, Hash)]
enum VirtualReceiverQuery<'a> {
    Class {
        type_tag: i64,
        type_args: &'a [bex_vm_types::RealizedTy],
    },
    Other(&'a bex_vm_types::RealizedTy),
}

impl std::hash::Hash for VirtualSiteQuery<'_> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.caller_function_addr.hash(state);
        self.call_pc.hash(state);
        match self.receiver {
            VirtualReceiverQuery::Class {
                type_tag,
                type_args: _,
            } => type_tag.hash(state),
            VirtualReceiverQuery::Other(ty) => ty.hash(state),
        }
        self.interface_head.hash(state);
    }
}

impl VirtualSiteQuery<'_> {
    fn to_key(&self) -> VirtualSiteKey {
        VirtualSiteKey {
            caller_function_addr: self.caller_function_addr,
            call_pc: self.call_pc,
            receiver: match self.receiver {
                VirtualReceiverQuery::Class {
                    type_tag,
                    type_args,
                } => VirtualReceiverKey::Class {
                    type_tag,
                    type_args: type_args.into(),
                },
                VirtualReceiverQuery::Other(ty) => VirtualReceiverKey::Other(ty.clone()),
            },
            interface_head: self.interface_head,
            interface_args: self.interface_args.into(),
        }
    }
}

impl VirtualSiteKey {
    fn as_query(&self) -> VirtualSiteQuery<'_> {
        VirtualSiteQuery {
            caller_function_addr: self.caller_function_addr,
            call_pc: self.call_pc,
            receiver: match &self.receiver {
                VirtualReceiverKey::Class {
                    type_tag,
                    type_args,
                } => VirtualReceiverQuery::Class {
                    type_tag: *type_tag,
                    type_args,
                },
                VirtualReceiverKey::Other(ty) => VirtualReceiverQuery::Other(ty),
            },
            interface_head: self.interface_head,
            interface_args: &self.interface_args,
        }
    }

    fn forward(&mut self, visitor: &mut dyn RootVisitor) -> bool {
        let Some(identity) = forward_cache_identity(self.caller_function_addr, visitor) else {
            return false;
        };
        self.caller_function_addr = identity;
        let receiver_live = match &mut self.receiver {
            VirtualReceiverKey::Class {
                type_tag: _,
                type_args,
            } => forward_weak_heads(type_args, visitor),
            VirtualReceiverKey::Other(ty) => forward_weak_heads(std::slice::from_mut(ty), visitor),
        };
        receiver_live
            && self.interface_head.visit_root_weak(visitor)
            && forward_weak_heads(&mut self.interface_args, visitor)
    }
}

impl std::hash::Hash for VirtualSiteKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_query().hash(state);
    }
}

impl PartialEq for VirtualSiteKey {
    fn eq(&self, other: &Self) -> bool {
        self.as_query() == other.as_query()
    }
}

impl Eq for VirtualSiteKey {}

impl indexmap::Equivalent<VirtualSiteKey> for VirtualSiteQuery<'_> {
    fn equivalent(&self, key: &VirtualSiteKey) -> bool {
        *self == key.as_query()
    }
}

type VirtualSiteCache<V> = IndexMap<VirtualSiteKey, V, rustc_hash::FxBuildHasher>;

#[derive(Clone, Debug)]
struct StaticVirtualCallTarget {
    callee: Weak,
    frame_type_args: Vec<bex_vm_types::RealizedTy>,
    shared_frame_type_args: Option<Arc<[bex_vm_types::RealizedTy]>>,
    arg_count: Option<usize>,
}

#[derive(Clone, Copy)]
struct VirtualCallMemo {
    caller: usize,
    pc: usize,
    receiver: usize,
    iface: usize,
    entry: usize,
    answered: bool,
    passed_over: u32,
}

impl VirtualCallMemo {
    const EMPTY: Self = Self {
        caller: 0,
        pc: 0,
        receiver: 0,
        iface: 0,
        entry: 0,
        answered: false,
        passed_over: 0,
    };
}

const VIRTUAL_CALL_MEMO_RETRY: u32 = 32;

const VIRTUAL_CALL_MEMO_SLOTS: usize = 64;

enum LoadTypeSite {
    Realized(Weak),
    Generic(SmallVec<[(Box<[bex_vm_types::RealizedTy]>, Weak); 2]>),
    Projection,
}

const LOAD_TYPE_SITE_BINDINGS: usize = 8;

fn forward_cache_identity(identity: usize, visitor: &mut dyn RootVisitor) -> Option<usize> {
    if identity & 1 == 0 {
        return Some(identity);
    }
    let addr = (identity & !1) as *mut Object;
    #[cfg(not(feature = "heap_debug"))]
    let mut key = unsafe { HeapPtr::from_ptr(addr) };
    #[cfg(feature = "heap_debug")]
    let mut key = unsafe { HeapPtr::from_ptr(addr, 0) };
    visitor
        .visit_weak(&mut key)
        .then(|| (key.as_ptr() as usize) | 1)
}

fn forward_weak_heads(tys: &mut [bex_vm_types::RealizedTy], visitor: &mut dyn RootVisitor) -> bool {
    let mut live = true;
    for ty in tys {
        ty.visit_heads_mut(&mut |head: &mut TypeHead| {
            live &= head.visit_root_weak(visitor);
        });
    }
    live
}

#[derive(Clone, Copy)]
struct DispatchState {
    pc: usize,
    code: &'static [u8],
    function: &'static Function,
    frame_idx: usize,
    locals_base: usize,
    runtime_package: HeapPtr,
}

const FAST_PATH_OPS: [bool; 256] = {
    use bex_vm_types::bytecode::OpCode as Op;
    let ops = [
        Op::LoadNull,
        Op::LoadTrue,
        Op::LoadFalse,
        Op::LoadIntSmall,
        Op::LoadConst,
        Op::LoadVar,
        Op::LoadVar2,
        Op::StoreVar,
        Op::StoreVar2,
        Op::StoreVarLoadVar,
        Op::Pop,
        Op::Copy,
        Op::AddInt,
        Op::SubInt,
        Op::MulInt,
        Op::CmpIntEq,
        Op::CmpIntNotEq,
        Op::CmpIntLt,
        Op::CmpIntLtEq,
        Op::CmpIntGt,
        Op::CmpIntGtEq,
        Op::Not,
        Op::Truthy,
        Op::Jump,
        Op::PopJumpIfFalse,
        Op::PopJumpIfTrue,
        Op::JumpIfFalse,
        Op::LoadField,
        Op::LoadFieldLocal,
        Op::AddLocalSmall,
        Op::LoadVarField,
        Op::LoadVarFieldLocal,
        Op::JumpIfLocalsCmp,
        Op::JumpIfLocalConstCmp,
        Op::LoadVariant,
        Op::CallExactArgs,
        Op::Return,
    ];
    let mut table = [false; 256];
    let mut i = 0;
    while i < ops.len() {
        table[ops[i] as usize] = true;
        i += 1;
    }
    table
};

#[derive(Clone, Debug, Default)]
pub struct FrameTypeArgs(FrameTypeArgsRepr);

#[derive(Clone, Debug)]
enum FrameTypeArgsRepr {
    Owned(Vec<bex_vm_types::RealizedTy>),
    Shared(Arc<[bex_vm_types::RealizedTy]>),
}

impl Default for FrameTypeArgsRepr {
    fn default() -> Self {
        Self::Owned(Vec::new())
    }
}

impl From<Vec<bex_vm_types::RealizedTy>> for FrameTypeArgs {
    fn from(args: Vec<bex_vm_types::RealizedTy>) -> Self {
        Self(FrameTypeArgsRepr::Owned(args))
    }
}

impl std::ops::Deref for FrameTypeArgs {
    type Target = [bex_vm_types::RealizedTy];

    fn deref(&self) -> &Self::Target {
        self.as_slice()
    }
}

impl FrameTypeArgs {
    fn shared(args: Arc<[bex_vm_types::RealizedTy]>) -> Self {
        Self(FrameTypeArgsRepr::Shared(args))
    }

    pub fn as_slice(&self) -> &[bex_vm_types::RealizedTy] {
        match &self.0 {
            FrameTypeArgsRepr::Owned(args) => args,
            FrameTypeArgsRepr::Shared(args) => args,
        }
    }

    pub fn to_mut(&mut self) -> &mut Vec<bex_vm_types::RealizedTy> {
        if let FrameTypeArgsRepr::Shared(args) = &self.0 {
            self.0 = FrameTypeArgsRepr::Owned(args.to_vec());
        }
        match &mut self.0 {
            FrameTypeArgsRepr::Owned(args) => args,
            FrameTypeArgsRepr::Shared(_) => unreachable!("made owned just above"),
        }
    }

    fn owns_nothing(&self) -> bool {
        matches!(&self.0, FrameTypeArgsRepr::Owned(args) if args.capacity() == 0)
    }

    fn roots_mut(&mut self) -> &mut [bex_vm_types::RealizedTy] {
        match &mut self.0 {
            FrameTypeArgsRepr::Owned(args) => args,
            FrameTypeArgsRepr::Shared(_) => &mut [],
        }
    }
}

#[derive(Debug)]
pub struct BytecodeFrame {
    pub function: HeapPtr,
    pub instruction_ptr: usize,
    pub(crate) locals_offset: StackIndex,
    pub type_args: FrameTypeArgs,
    pub(crate) faulting_pc: usize,
    pub(crate) telemetry: Option<FrameTelemetry>,
    context: Context,
    #[expect(dead_code, reason = "a proof: required to build a frame, never read")]
    room: frame_room::FrameRoom,
}

struct ManualActivation {
    frame: usize,
    telemetry: Option<crate::telemetry::manual::ManualScope>,
    context: Context,
}

enum TraceSelection<'a> {
    Options(&'a bex_vm_types::trace::TraceOptionsData),
    Reservation(&'a bex_vm_types::trace::ReservedSpanData),
}

#[derive(Clone, Default)]
pub(crate) struct CallTrace {
    pub(crate) telemetry: crate::telemetry::TraceConfig,
    pub(crate) context: Option<Arc<ContextPatch>>,
    pub(crate) reservation: Option<bex_vm_types::trace::ReservedSpanData>,
}

struct PendingTraceHook {
    frame: usize,
    caller: Option<usize>,
    caller_pc: u32,
    trace: Option<CallTrace>,
    evaluating: bool,
}

impl RootHaver for BytecodeFrame {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            function,
            instruction_ptr: _,
            locals_offset: _,
            type_args,
            faulting_pc: _,
            telemetry: _,
            context: _,
            room: _,
        } = self;
        function.visit_roots(visitor);
        type_args.roots_mut().visit_roots(visitor);
    }
}

pub struct NativeFrame {
    pub(crate) function: HeapPtr,
    pub(crate) continuation: Box<dyn crate::package_baml::Continuation>,
    pub(crate) bytecode_caller: usize,
}

impl RootHaver for NativeFrame {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            function,
            continuation,
            bytecode_caller: _,
        } = self;
        function.visit_roots(visitor);
        continuation.visit_roots(visitor);
    }
}

#[allow(
    clippy::large_enum_variant,
    reason = "bytecode frames are the hot path and remain inline; native continuations are rare"
)]
pub enum Frame {
    Bytecode(BytecodeFrame),
    Native(NativeFrame),
}

impl Frame {
    pub(crate) fn function(&self) -> HeapPtr {
        match self {
            Frame::Bytecode(f) => f.function,
            Frame::Native(f) => f.function,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    #[cfg(not(target_arch = "wasm32"))]
    use std::sync::atomic::AtomicBool;
    use std::{collections::HashMap, num::NonZeroU64, sync::Arc};

    use bex_heap::{BexHeap, Tlab};
    use bex_vm_types::{
        EarlyYieldCheck, FunctionKind, GlobalPool, HeapPtr, Object, ObjectIndex, RootHaver,
        RootHaverExt, Value, ValueKind, VmGlobals,
        bytecode::Bytecode,
        types::{BoundMethod, Closure, Function, FunctionOrigin, type_tags},
    };
    use rustc_hash::FxHashMap;

    use super::{BexVm, Frame, FrameStack, VmExecState, value_type_tag};
    use crate::{
        indexable::EvalStack,
        package_baml::{NativeCallResult, NativeFunction},
        telemetry::{TelemetryPolicies, TelemetryState},
    };

    fn early_yield_for_test() -> EarlyYieldCheck {
        #[cfg(target_arch = "wasm32")]
        {
            EarlyYieldCheck::new()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            EarlyYieldCheck::new(Arc::new(AtomicBool::new(false)))
        }
    }

    pub(crate) fn test_vm(compile_time_objects: Vec<Object>) -> BexVm {
        test_vm_on(
            BexHeap::new(compile_time_objects),
            Arc::new(crate::package_load::DynDispatchTables::default()),
        )
    }

    pub(crate) fn test_vm_sharing(vm: &BexVm) -> BexVm {
        test_vm_on(Arc::clone(&vm.heap), Arc::clone(&vm.dynamic_dispatch))
    }

    fn class_object(finalizer: Option<HeapPtr>) -> Object {
        use baml_type::Name;
        use bex_vm_types::{Class, ClassMethodDef};

        let cleanup = finalizer.map(|function_ptr| ClassMethodDef {
            function: ObjectIndex::from_raw(0),
            function_ptr,
        });
        Object::Class(Box::new(Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), Name::new("Resource")),
            body: bex_vm_types::ClassBody::Fields(vec![]),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            stream_done: false,
            type_tag: baml_type::typetag::TypeTag::from_i64(0),
            cleanup,
            methods: indexmap::IndexMap::default(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        }))
    }

    #[test]
    fn an_edit_that_gives_a_class_a_finalizer_keeps_older_instances_finalizable() {
        let mut vm = test_vm(vec![]);
        let finalizer = vm.tlab.alloc_string("cleanup".to_string());
        let class = vm.tlab.alloc(class_object(None));
        let older = vm.tlab.alloc_instance(class, vec![]);

        unsafe {
            *vm.get_object_mut(class) = class_object(Some(finalizer));
        }

        let gc_heap = std::sync::Arc::clone(&vm.heap);
        let (_, _, forwarding) = unsafe { gc_heap.collect_garbage(&[]) };
        assert_eq!(
            vm.heap.take_pending_finalizers(),
            vec![(
                forwarding.get(older).unwrap(),
                forwarding.get(finalizer).unwrap()
            )]
        );
    }

    fn test_vm_on(
        heap: Arc<BexHeap>,
        dynamic_dispatch: Arc<crate::package_load::DynDispatchTables>,
    ) -> BexVm {
        let budget = super::ThreadStackBudget::default();
        BexVm {
            frames: FrameStack::new(budget.clone()),
            pending_entry_frame_panic: None,
            stack: EvalStack::new(budget),
            op_count: 0,
            cur_pc: 0,
            heap: Arc::clone(&heap),
            hotswap_enabled: false,
            early_yield: early_yield_for_test(),
            dispatch_fast_path: true,
            tlab: Tlab::new(heap),
            shapes: super::shape_cache::ShapeCache::new(),
            globals: VmGlobals::Owned(GlobalPool::new()),
            pending_globals: None,
            error_class_ptrs: Arc::from(Vec::new()),
            panic_class_ptrs: Arc::from(Vec::new()),
            stdlib_heads: Arc::new(crate::package_load::StdlibHeads::default()),

            thread_id: NonZeroU64::MIN,
            monitors: crate::package_baml::TaskMonitors::new(Arc::default(), NonZeroU64::MIN),

            context_transfers: Vec::new(),
            argv: Arc::from([]),
            pending_call_trace: None,
            thread_local_call: false,
            pending_trace_hooks: Vec::new(),
            hotswap_prepared: None,
            held_traces: Vec::new(),
            trace_scope_frame: usize::MAX,
            entry_reservation: None,
            inherited_hook_suppression: false,
            pending_host_trace: None,
            entry_trace: None,
            entry_trace_context: None,
            root_context: btel_types::context::Context::default(),
            pending_call_type_args: Vec::new(),
            saved_call_type_args: Vec::new(),
            pending_call_passes_type_args: false,
            static_load_type_cache: FxHashMap::default(),
            static_virtual_call_cache: super::VirtualSiteCache::default(),
            virtual_call_memo: vec![super::VirtualCallMemo::EMPTY; super::VIRTUAL_CALL_MEMO_SLOTS]
                .into_boxed_slice(),
            static_virtual_field_cache: super::VirtualSiteCache::default(),
            impl_cache: std::cell::RefCell::default(),
            json_decode_cache: crate::package_baml::json::DecodeCache::default(),
            enum_equals_memo: crate::package_baml::EnumEqualsMemo::default(),
            telemetry: Some(TelemetryState::new_root(
                Arc::new(TelemetryPolicies::new()),
                btel_clock::ClockRuntime::new(btel_clock::ClockMode::Monotonic).start_run(),
                #[cfg(not(target_arch = "wasm32"))]
                crate::telemetry::test_runtime(),
            )),
            trace_scope: btel_types::new_recording_id(),
            manual_activations: Vec::new(),
            pending_telemetry_wait: None,
            checkpoint_passed: false,
            packages: Arc::new(crate::package_load::PackageIndex::default()),
            dynamic_dispatch,
        }
    }

    fn native_done(_vm: &mut BexVm, _args: &[Value]) -> NativeCallResult {
        NativeCallResult::Done(Value::int(42))
    }

    pub(crate) fn verified_compact(function: &Function) -> bex_vm_types::bytecode::CompactCode {
        let no_globals = |_: bex_vm_types::GlobalIndex| None;
        function
            .bytecode
            .lower_verified(
                &bex_vm_types::stack_effect::StackContext::new(&no_globals),
                function.real_local_count,
            )
            .expect("hand-built test code passes the stack check")
    }

    pub(crate) fn native_function_object() -> Object {
        let native: NativeFunction = native_done;
        Object::Function(Box::new(Function {
            identity: bex_vm_types::types::FunctionIdentity::Declared(
                bex_vm_types::types::FnPath::Free(bex_vm_types::types::LocalName::new(
                    Vec::new(),
                    baml_type::Name::new("test_native"),
                )),
            ),
            source_file: String::new(),
            docstring: None,
            arity: 0,
            real_local_count: 0,
            bytecode: Bytecode::default(),
            kind: FunctionKind::Native(native as *const (), None),
            telemetry_function_id: None,
            telemetry_registration: bex_vm_types::FunctionRegistration::default(),
            telemetry_policy_id: btel_types::TelemetryPolicyId::none(),
            hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
            local_names: Vec::new(),
            debug_locals: Vec::new(),
            span: baml_type::Span::fake(),
            return_type: bex_vm_types::TyTemplate::Int,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: "int".to_string(),
            throws_type: bex_vm_types::TyTemplate::Never,
            origin: FunctionOrigin::Internal,
            native_key: None,
            body_meta: None,
            trace_passthrough: false,
            owner: HeapPtr::null(),
        }))
    }

    pub(crate) fn vm_with_native_entry() -> (BexVm, HeapPtr) {
        let mut vm = test_vm(vec![native_function_object()]);
        let native_ptr = vm.idx_to_ptr(ObjectIndex::from_raw(0));
        vm.globals = VmGlobals::Owned(GlobalPool::from_vec(vec![Value::object(native_ptr)]));
        (vm, native_ptr)
    }

    #[test]
    fn public_span_identity_uses_the_emitted_local_id() {
        use bex_vm_types::{ConstValue, bytecode::Instruction, trace::SpanId};

        use crate::telemetry::{SpanRecord, TelemetryPolicy};

        let Object::Function(mut function) = native_function_object() else {
            unreachable!()
        };
        function.kind = FunctionKind::Bytecode;
        function.bytecode = Bytecode {
            instructions: vec![Instruction::LoadConst(0), Instruction::Return],
            constants: vec![ConstValue::Int(42)],
            ..Bytecode::default()
        };
        function.bytecode.compact = Some(verified_compact(&function));
        let mut vm = test_vm(vec![Object::Function(function)]);
        let entry = vm.idx_to_ptr(ObjectIndex::from_raw(0));
        let Object::Function(function) = vm.get_object(entry) else {
            unreachable!()
        };
        vm.telemetry
            .as_ref()
            .unwrap()
            .set_policy(
                function,
                TelemetryPolicy {
                    span_from_entry: true,
                    ..TelemetryPolicy::NONE
                },
            )
            .unwrap();
        vm.set_entry_point(entry, &[]);
        let public_id = vm.current_span_id().unwrap();
        assert!(
            matches!(vm.exec().unwrap(), VmExecState::Complete(value) if value == Value::int(42))
        );
        let local_id = vm
            .telemetry
            .as_ref()
            .unwrap()
            .span_records()
            .iter()
            .find_map(|record| match record {
                SpanRecord::FunctionSpanCompletionOk { id, .. } => Some(*id),
                _ => None,
            })
            .expect("completed span");
        assert_eq!(public_id, SpanId::new(vm.trace_scope, local_id));
    }

    #[test]
    fn network_span_wrappers_record_through_the_vm_telemetry() {
        use crate::telemetry::{ClockInstant, InvocationOutcome, SpanRecord};

        let mut vm = test_vm(Vec::new());
        let request = sys_types::network::NetworkRequest {
            method: "GET".to_owned(),
            url: "https://example.com/".to_owned(),
            ..Default::default()
        };
        let span = vm.open_network_span(&request).unwrap();
        vm.network_event(
            span,
            ClockInstant::from_ticks(1),
            &sys_types::network::NetworkEventKind::Close,
        );
        let raw = "https://example.com/v1?key=secret";
        let message = format!("failed for url ({raw}), query key=secret");
        let error = vm.tlab.alloc_string(message.as_str());
        vm.close_network_span(
            span,
            ClockInstant::from_ticks(2),
            InvocationOutcome::Errored,
            Some(Value::object(error)),
            &[raw],
        );
        let records = vm.telemetry.as_ref().unwrap().span_records();
        let [
            SpanRecord::ThreadSpanAnnouncement { .. },
            SpanRecord::NetworkSpanAnnouncement(announcement),
            SpanRecord::NetworkEvent(close),
            SpanRecord::NetworkSpanCompletion(completion),
        ] = records
        else {
            panic!("unexpected records: {records:?}");
        };
        assert_eq!(announcement.id, span);
        assert_eq!(&*announcement.url, "https://example.com/");
        assert_eq!(close.name, btel_records::NetworkEventName::Close);
        let captured = completion.error.as_ref().unwrap();
        let Some(btel_snapshot::SnapshotValue::String(text)) = captured.value() else {
            panic!("the error is a string");
        };
        let hashed = crate::telemetry::network_hash_for_tests("secret");
        assert_eq!(
            captured.string(text).as_str(),
            format!("failed for url (https://example.com/v1?key={hashed}), query key={hashed}")
        );
        assert_eq!(
            vm.as_string(&Value::object(error)).unwrap().as_str(),
            message
        );
        vm.telemetry = None;
        assert_eq!(vm.open_network_span(&request), None);
    }

    #[test]
    fn hidden_native_execution_has_only_thread_events() {
        use crate::telemetry::{InvocationOutcome, SpanRecord};

        let (mut vm, native_ptr) = vm_with_native_entry();
        vm.set_entry_point(native_ptr, &[]);
        assert!(vm.frames.iter().all(|frame| match frame {
            Frame::Bytecode(frame) => frame.telemetry.is_none(),
            Frame::Native(_) => true,
        }));
        assert!(
            matches!(vm.exec().unwrap(), VmExecState::Complete(value) if value == Value::int(42))
        );
        vm.finish_telemetry(InvocationOutcome::Ok);
        assert!(vm.telemetry.as_ref().unwrap().timing_records().is_empty());
        assert!(matches!(
            vm.telemetry.as_ref().unwrap().span_records(),
            [
                SpanRecord::ThreadSpanAnnouncement { .. },
                SpanRecord::ThreadSpanCompletion {
                    outcome: InvocationOutcome::Ok,
                    ..
                }
            ]
        ));
    }

    #[cfg(all(debug_assertions, not(target_arch = "wasm32")))]
    #[test]
    #[should_panic(expected = "SetCallTrace must be followed by a call instruction")]
    fn trace_prefix_rejects_a_non_call_instruction() {
        use bex_vm_types::bytecode::Instruction;

        let Object::Function(mut function) = native_function_object() else {
            unreachable!()
        };
        function.kind = FunctionKind::Bytecode;
        function.bytecode = Bytecode {
            instructions: vec![
                Instruction::LoadConst(0),
                Instruction::SetCallTrace,
                Instruction::LoadConst(0),
                Instruction::Return,
            ],
            constants: vec![bex_vm_types::ConstValue::Null],
            ..Bytecode::default()
        };
        function.bytecode.compact = Some(verified_compact(&function));
        let mut vm = test_vm(vec![Object::Function(function)]);
        let entry = vm.idx_to_ptr(ObjectIndex::from_raw(0));
        vm.set_entry_point(entry, &[]);
        let _ = vm.exec();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn hidden_native_callbacks_preserve_visible_paths_and_reentry() {
        use ::bex_vm_types::RootVisitor;

        use crate::{
            package_baml::{Continuation, PassThroughContinuation},
            telemetry::{SpanRecord, TimingRecord},
        };

        struct Again(HeapPtr);
        impl RootHaver for Again {
            fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
                let Self(callee) = self;
                callee.visit_roots(visitor);
            }
        }
        impl Continuation for Again {
            fn call(self: Box<Self>, _vm: &mut BexVm, _value: Value) -> NativeCallResult {
                NativeCallResult::YieldToCall {
                    callee: self.0,
                    args: vec![Value::bool(false)],
                    type_args: vec![],
                    continuation: Box::new(PassThroughContinuation),
                }
            }
        }
        fn invoke_twice(_vm: &mut BexVm, args: &[Value]) -> NativeCallResult {
            let callee = args[0].as_object_ptr().unwrap();
            NativeCallResult::YieldToCall {
                callee,
                args: vec![Value::bool(false)],
                type_args: vec![],
                continuation: Box::new(Again(callee)),
            }
        }

        let mut program = baml_test_support::compile_source(
            r#"
            function Invoke(f: (bool) -> int) -> int { f(false) }
            function F(again: bool) -> int { if (again) { Invoke(F) } else { 7 } }
            function G(again: bool) -> int { 17 }
            function Main() -> int {
                let local = (again: bool) => { 11 };
                F(true) + Invoke(G) + Invoke(local)
            }
        "#,
        );
        let entry = program.rendered_callables()["user.Main"].object.raw();
        let invoke = program.rendered_callables()["user.Invoke"].object.raw();
        let Object::Function(function) = &mut program.objects[ObjectIndex::from_raw(invoke)] else {
            unreachable!()
        };
        function.kind = FunctionKind::Native(invoke_twice as NativeFunction as *const (), None);
        let mut vm = BexVm::from_program(program, Arc::new(AtomicBool::new(false))).unwrap();
        vm.set_entry_point(vm.heap.compile_time_ptr(entry), &[]);
        loop {
            match vm.exec().unwrap() {
                VmExecState::EarlyYield => {}
                VmExecState::Complete(value) => {
                    assert_eq!(value, Value::int(35));
                    break;
                }
                other => panic!("unexpected execution state: {other:?}"),
            }
        }
        let timings: Vec<_> = vm
            .telemetry
            .as_ref()
            .unwrap()
            .timing_records()
            .iter()
            .filter_map(|event| match event {
                TimingRecord::FunctionTimingCompletion {
                    call_path, reentry, ..
                } => Some((*call_path, *reentry)),
                TimingRecord::ThreadSelected { .. } | TimingRecord::SysOpTime { .. } => None,
            })
            .collect();
        assert_eq!(
            timings.len(),
            8,
            "F, G, and the compiled lambda must all be observed"
        );
        assert!(timings[0].1 && timings[1].1 && !timings[2].1);
        assert_eq!(timings[0].0, timings[2].0);
        assert_eq!(
            timings[1].0, timings[2].0,
            "resumed callbacks also fold as visible reentry"
        );
        assert_eq!(
            timings[3], timings[4],
            "both G callbacks have the same visible call site"
        );
        assert_eq!(
            timings[5], timings[6],
            "both lambda callbacks have the same visible call site"
        );
        assert!(timings[3..].iter().all(|(_, reentry)| !reentry));
        let mut named_paths = HashMap::new();
        for event in vm.telemetry.as_ref().unwrap().span_records() {
            if let SpanRecord::CallPathDefined {
                call_path,
                visible_caller,
                callee,
                ..
            } = event
            {
                let callee = vm.heap.function_metadata(vm.proof(), *callee).unwrap();
                let caller =
                    visible_caller.map(|id| vm.heap.function_metadata(vm.proof(), id).unwrap().fqn);
                named_paths.insert(*call_path, (caller, callee.fqn));
            }
        }
        assert_eq!(
            named_paths[&timings[0].0],
            (Some("user.Main".into()), "user.F".into())
        );
        assert_eq!(
            named_paths[&timings[3].0],
            (Some("user.Main".into()), "user.G".into())
        );
        assert_eq!(named_paths[&timings[5].0].0.as_deref(), Some("user.Main"));
        assert!(named_paths[&timings[5].0].1.contains("<lambda"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn recorded_run(
        source: &str,
        fast_path: bool,
        level: btel_settings::mode::AutoTelemetryLevel,
    ) -> (i64, Vec<String>, Vec<String>) {
        use btel_types::context::{Context, ContextPatch, ContextValue};

        use crate::telemetry::{SpanRecord, TimingRecord};

        let program = baml_test_support::compile_source(source);
        let entry = program.rendered_callables()["user.main"].object.raw();
        let mut vm = BexVm::from_program(program, Arc::new(AtomicBool::new(false))).unwrap();
        vm.dispatch_fast_path = fast_path;
        vm.telemetry = Some(TelemetryState::new_root(
            Arc::new(TelemetryPolicies::with_auto_level(level)),
            btel_clock::ClockRuntime::new(btel_clock::ClockMode::Monotonic).start_run(),
            crate::telemetry::test_runtime(),
        ));
        vm.set_root_context(
            Context::default().with_patch(&ContextPatch {
                metadata: [(
                    "baml_version".to_owned(),
                    Some(ContextValue::String("test".to_owned())),
                )]
                .into(),
                distinct_id: None,
            }),
        );
        vm.set_entry_point(vm.heap.compile_time_ptr(entry), &[]);
        let result = loop {
            match vm.exec().unwrap() {
                VmExecState::EarlyYield => {}
                VmExecState::Complete(value) => break value.as_int().unwrap(),
                other => panic!("unexpected execution state: {other:?}"),
            }
        };

        let state = vm.telemetry.as_ref().unwrap();
        let mut ids = HashMap::new();
        let name = |id| {
            vm.heap
                .function_metadata(vm.proof(), id)
                .map(|metadata| metadata.fqn)
        };
        let mut spans = Vec::new();
        for record in state.span_records() {
            spans.push(match record {
                SpanRecord::CallPathDefined {
                    call_path,
                    parent_call_path,
                    visible_caller,
                    caller_pc,
                    callee,
                    edge,
                } => format!(
                    "{} from {:?} to {:?} at pc {caller_pc}",
                    normalized_ids(
                        &format!("{call_path:?} in {parent_call_path:?} ({edge:?})"),
                        &mut ids,
                    ),
                    visible_caller.and_then(name),
                    name(*callee),
                ),
                SpanRecord::ThreadSpanAnnouncement {
                    id,
                    parent_id,
                    spawn_call_path,
                    name: thread_name,
                    ..
                } => format!(
                    "{} {thread_name:?}",
                    normalized_ids(
                        &format!("thread {id:?} in {parent_id:?} by {spawn_call_path:?}"),
                        &mut ids,
                    ),
                ),
                other => normalized_ids(&format!("{other:?}"), &mut ids),
            });
        }
        let mut timings = Vec::new();
        for record in state.timing_records() {
            match record {
                TimingRecord::FunctionTimingCompletion {
                    call_path,
                    outcome,
                    reentry,
                    ..
                } => timings.push(normalized_ids(
                    &format!("{call_path:?} {outcome:?} reentry {reentry}"),
                    &mut ids,
                )),
                TimingRecord::SysOpTime { call_path, .. } => {
                    timings.push(normalized_ids(&format!("sysop in {call_path:?}"), &mut ids));
                }
                TimingRecord::ThreadSelected { .. } => {}
            }
        }
        (result, spans, timings)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn normalized_ids(debug: &str, ids: &mut HashMap<String, usize>) -> String {
        const KINDS: [&str; 3] = ["TelemetryId(", "CallPathId(", "FunctionId("];
        let mut out = String::new();
        let mut rest = debug;
        'scan: while let Some(c) = rest.chars().next() {
            for kind in KINDS {
                let Some(tail) = rest.strip_prefix(kind) else {
                    continue;
                };
                let digits = tail
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(tail.len());
                if digits == 0 {
                    continue;
                }
                let next = ids.len();
                let mut ordinal = *ids
                    .entry(format!("{kind}{}", &tail[..digits]))
                    .or_insert(next);
                out.push_str(kind);
                loop {
                    out.push(char::from(b'a' + u8::try_from(ordinal % 26).unwrap()));
                    ordinal /= 26;
                    if ordinal == 0 {
                        break;
                    }
                }
                rest = &tail[digits..];
                continue 'scan;
            }
            let in_name = out
                .chars()
                .next_back()
                .is_some_and(|prev| prev.is_alphanumeric() || prev == '_');
            if c.is_ascii_digit() && !in_name {
                out.push('#');
                rest = rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
            } else {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
        out
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fast_path_records_what_the_full_dispatch_records() {
        use btel_settings::mode::AutoTelemetryLevel;

        let source = r#"
            class Vec2 {
                x: int
                y: int
                function norm2(self) -> int { self.x * self.x + self.y * self.y }
            }
            function fib(n: int) -> int { if (n <= 1) { n } else { fib(n - 1) + fib(n - 2) } }
            function leaf(n: int) -> int { n }
            function twice(n: int) -> int { leaf(n) + leaf(n) }
            function id<T>(x: T) -> T { x }
            function fail(n: int) -> int {
                if (n % 4 == 3) { throw "fail"; }
                leaf(n)
            }
            function apply(f: (int) -> int, n: int) -> int { f(n) }
            function main() -> int {
                let s = 0;
                for (let i = 0; i < 12; i += 1) {
                    s += twice(i);
                    let v = Vec2 { x: i, y: i + 1 };
                    s += v.norm2();
                    s += fail(i) catch (e) { _ => 100 };
                    s += apply(leaf, i) + id<int>(i);
                }
                let doubled = [1, 2, 3].map((n: int) -> int { twice(n) });
                s + fib(8) + doubled[2]
            }
        "#;
        for level in [
            AutoTelemetryLevel::Low,
            AutoTelemetryLevel::Medium,
            AutoTelemetryLevel::High,
        ] {
            let full = recorded_run(source, false, level);
            let fast = recorded_run(source, true, level);
            assert!(
                level == AutoTelemetryLevel::Low || !full.2.is_empty() || !full.1.is_empty(),
                "{level:?}: the run records invocations"
            );
            assert_eq!(
                fast, full,
                "{level:?}: the fast path changes what is recorded"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn await_and_async_sysop_start_waits_at_their_semantic_boundaries() {
        use bex_vm_types::{Future, RealizedTy, types::FutureId};

        use crate::telemetry::{ClockDuration, TimingRecord};

        for sysop in [false, true] {
            for pending in [false, true] {
                let body = if sysop {
                    "baml.sys.sleep(baml.time.Duration.from_nanoseconds(0n)); 7"
                } else {
                    "await f"
                };
                let program = baml_test_support::compile_source(&format!(
                    "function Main(f: baml.future.Future<int, never>) -> int {{ {body} }}"
                ));
                let entry = program.rendered_callables()["user.Main"].object.raw();
                let mut vm =
                    BexVm::from_program(program, Arc::new(AtomicBool::new(false))).unwrap();
                let future = vm.tlab.alloc(Object::Future(Future::pending(
                    FutureId::from_usize(0),
                    RealizedTy::int(),
                    RealizedTy::never(),
                    tokio_util::sync::CancellationToken::new(),
                )));
                let settle = |vm: &BexVm| {
                    let Object::Future(value) = vm.get_object(future) else {
                        unreachable!()
                    };
                    assert!(unsafe { value.settle_ready(Value::int(7)) });
                };
                if !sysop && !pending {
                    settle(&vm);
                }
                vm.set_entry_point(vm.heap.compile_time_ptr(entry), &[Value::object(future)]);
                assert!(
                    vm.pending_telemetry_wait.is_none(),
                    "future creation is not an await"
                );
                let mut state = vm.exec().unwrap();
                if sysop {
                    assert!(matches!(state, VmExecState::SysOp { .. }));
                    assert!(
                        vm.pending_telemetry_wait.is_none(),
                        "yielding a sys-op is not an await"
                    );
                    if pending {
                        vm.begin_sys_op_telemetry_wait();
                    }
                } else if pending {
                    assert!(matches!(state, VmExecState::Await(_)));
                }
                if pending {
                    let (owner, _) = vm
                        .take_telemetry_wait()
                        .expect("suspension starts the wait");
                    assert!(
                        vm.take_telemetry_wait().is_none(),
                        "wait ownership is transferred once"
                    );
                    vm.record_telemetry_wait(Some(owner), ClockDuration::from_ticks(7));
                }
                if sysop {
                    vm.stack.try_push(Value::NULL).unwrap();
                    state = vm.exec().unwrap();
                } else if pending {
                    settle(&vm);
                    state = vm.exec().unwrap();
                }
                assert!(matches!(state, VmExecState::Complete(value) if value == Value::int(7)));
                assert!(vm.pending_telemetry_wait.is_none());
                let waits: Vec<_> = vm
                    .telemetry
                    .as_ref()
                    .unwrap()
                    .timing_records()
                    .iter()
                    .filter_map(|event| {
                        if let TimingRecord::FunctionTimingCompletion { await_time, .. } = event {
                            Some(await_time.get().get())
                        } else {
                            None
                        }
                    })
                    .collect();
                assert_eq!(waits.iter().sum::<u64>(), if pending { 7 } else { 0 });
                assert_eq!(
                    waits.iter().filter(|&&ticks| ticks != 0).count(),
                    usize::from(pending)
                );
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gc_polling_progress_survives_engine_handoffs() {
        use bex_vm_types::{ConstValue, bytecode::Instruction};

        let Object::Function(mut function) = native_function_object() else {
            unreachable!()
        };
        function.kind = FunctionKind::Bytecode;
        function.bytecode = Bytecode {
            instructions: vec![
                Instruction::LoadConst(0),
                Instruction::LoadConst(1),
                Instruction::SendEvent,
                Instruction::Pop(1),
                Instruction::Jump(-4),
            ],
            constants: vec![
                ConstValue::Object(ObjectIndex::from_raw(1)),
                ConstValue::Int(42),
            ],
            ..Bytecode::default()
        };
        function.bytecode.compact = Some(verified_compact(&function));
        let mut vm = test_vm(vec![
            Object::Function(function),
            Object::String("tick".into()),
        ]);
        let entry = vm.idx_to_ptr(ObjectIndex::from_raw(0));
        vm.set_entry_point(entry, &[]);
        vm.early_yield = EarlyYieldCheck::with_interval(Arc::new(AtomicBool::new(true)), 3);

        for _ in 0..3 {
            assert!(matches!(vm.exec().unwrap(), VmExecState::Event { .. }));
            vm.stack.push(Value::NULL);
        }
        assert!(matches!(vm.exec().unwrap(), VmExecState::EarlyYield));
    }

    #[test]
    fn runtime_cache_identity_unwraps_callable_allocations() {
        let (mut vm, function) = vm_with_native_entry();
        let closure_a = vm.tlab.alloc(Object::Closure(Closure {
            function,
            captures: Box::default(),
            captured_type_args: Box::default(),
            identity_id: bex_vm_types::IdentityId::new(),
        }));
        let closure_b = vm.tlab.alloc(Object::Closure(Closure {
            function,
            captures: Box::default(),
            captured_type_args: Box::default(),
            identity_id: bex_vm_types::IdentityId::new(),
        }));
        let method = vm.tlab.alloc(Object::BoundMethod(BoundMethod {
            function,
            receiver: Value::int(1),
            type_args: Box::default(),
        }));

        assert_ne!(
            closure_a, closure_b,
            "closures must be distinct allocations"
        );
        let function_addr = vm
            .runtime_cache_function_addr(function)
            .expect("function cache identity");
        assert_eq!(
            vm.runtime_cache_function_addr(closure_a),
            Some(function_addr)
        );
        assert_eq!(
            vm.runtime_cache_function_addr(closure_b),
            Some(function_addr)
        );
        assert_eq!(vm.runtime_cache_function_addr(method), Some(function_addr));
        assert_eq!(
            function_addr & 1,
            1,
            "runtime cache keys use the GC tag bit"
        );
    }

    fn trampoline_ptr(vm: &BexVm) -> HeapPtr {
        let Some(Frame::Bytecode(frame)) = vm.frames.last() else {
            panic!("expected trampoline bytecode frame");
        };
        frame.function
    }

    #[test]
    fn omitted_arg_uses_unknown_type_tag() {
        let value = Value::OMITTED_ARG;

        assert_eq!(value_type_tag(value), type_tags::UNKNOWN);
        assert!(matches!(
            Value::int(type_tags::UNKNOWN).kind(),
            ValueKind::Int(tag) if value_type_tag(value) == tag
        ));
        assert!(!matches!(
            Value::int(type_tags::INT).kind(),
            ValueKind::Int(tag) if value_type_tag(value) == tag
        ));
    }

    #[test]
    fn trampoline_function_survives_gc_while_frame_is_active() {
        use crate::package_baml::{BamlPackageBaml, PackageBamlImpl};

        let (mut vm, native_ptr) = vm_with_native_entry();

        vm.set_entry_point(native_ptr, &[]);
        let trampoline = trampoline_ptr(&vm);

        let Object::Function(function) = vm.get_object(trampoline) else {
            unreachable!()
        };
        assert_eq!(function.telemetry_function_id, None);
        assert!(
            vm.telemetry
                .as_ref()
                .unwrap()
                .set_policy(function, crate::telemetry::TelemetryPolicy::NONE)
                .is_err()
        );
        let cloned = function.clone();
        assert_eq!(
            cloned.telemetry_function_id, None,
            "GC preserves unsupported capability"
        );
        let copy = PackageBamlImpl::deep_copy(&mut vm, &Value::object(trampoline)).unwrap();
        let Object::Function(copy) = vm.get_object(copy.as_object_ptr().unwrap()) else {
            unreachable!()
        };
        assert_eq!(
            copy.telemetry_function_id, None,
            "copying cannot enable telemetry"
        );

        let Object::Function(original) = vm.get_object(native_ptr) else {
            unreachable!()
        };
        let original_id = original.telemetry_function_id.unwrap();
        let copied = PackageBamlImpl::deep_copy(&mut vm, &Value::object(native_ptr)).unwrap();
        let copied_ptr = copied.as_object_ptr().unwrap();
        let Object::Function(copied) = vm.get_object(copied_ptr) else {
            unreachable!()
        };
        let copied_id = copied.telemetry_function_id.unwrap();
        assert_ne!(copied_id, original_id);
        assert!(vm.heap.function_metadata(vm.proof(), copied_id).is_none());
        unsafe {
            assert_eq!(
                vm.heap.register_telemetry_function(copied_ptr),
                Some(copied_id)
            );
        }
        assert!(vm.heap.function_metadata(vm.proof(), copied_id).is_some());

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        assert!(
            roots.contains(&trampoline),
            "active trampoline frame must root its synthetic function"
        );

        let gc_heap = std::sync::Arc::clone(&vm.heap);
        let (stats, _remapped_roots, forwarding) = unsafe { gc_heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 1);
        assert!(
            forwarding.get(trampoline).is_some(),
            "active trampoline function must be forwarded by GC"
        );

        let heap = Arc::clone(&vm.heap);
        vm.forward_roots(&mut ::bex_vm_types::ForwardRoots::new(&forwarding, &*heap));

        let moved_trampoline = trampoline_ptr(&vm);
        assert!(
            matches!(vm.get_object(moved_trampoline), Object::Function(f) if f.name() == "$entry::test_native" && f.telemetry_function_id.is_none()),
            "frame should point at the moved trampoline function after forwarding"
        );

        let result = vm.exec().expect("native trampoline should execute");
        assert!(
            matches!(result, VmExecState::Complete(value) if value == Value::int(42)),
            "native trampoline should return the native result"
        );
    }

    #[test]
    fn trampoline_function_is_collected_after_return() {
        let (mut vm, native_ptr) = vm_with_native_entry();

        vm.set_entry_point(native_ptr, &[]);
        let trampoline = trampoline_ptr(&vm);

        let result = vm.exec().expect("native trampoline should execute");
        assert!(
            matches!(result, VmExecState::Complete(value) if value == Value::int(42)),
            "native trampoline should return the native result"
        );
        assert!(
            vm.frames.is_empty(),
            "trampoline frame should be popped after return"
        );

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        assert!(
            !roots.contains(&trampoline),
            "returned trampoline function must not remain rooted"
        );

        let gc_heap = std::sync::Arc::clone(&vm.heap);
        let (stats, _remapped_roots, forwarding) = unsafe { gc_heap.collect_garbage(&roots) };

        assert_eq!(stats.live_count, 0);
        assert!(
            stats.collected_count >= 1,
            "GC should collect the unrooted trampoline function"
        );
        assert!(
            forwarding.get(trampoline).is_none(),
            "unrooted trampoline function must not be forwarded after return"
        );
    }

    #[test]
    fn cached_virtual_calls_are_remembered_until_a_collection() {
        let program = baml_test_support::compile_source(
            r#"
            interface Step {
                function step(self) -> int throws never
            }
            class Counter<T> {
                n: int
                tag: T
                implements Step {
                    function step(self) -> int {
                        self.n += 1;
                        self.n
                    }
                }
            }
            function make() -> Step {
                Counter<string> { n: 0, tag: "x" }
            }
            function main() -> int {
                let c = make();
                let s = 0;
                for (let i = 0; i < 5; i += 1) {
                    s += c.step();
                }
                s
            }
            "#,
        );
        let entry = program.rendered_callables()["user.main"].object.raw();
        let mut vm = BexVm::from_program(program, Arc::new(AtomicBool::new(false))).unwrap();
        vm.disable_telemetry();
        vm.set_entry_point(vm.heap.compile_time_ptr(entry), &[]);
        let result = loop {
            match vm.exec().expect("execution succeeds") {
                super::VmExecState::Complete(value) => break value.as_int().unwrap(),
                super::VmExecState::EarlyYield => {}
                other => panic!("unexpected state: {other:?}"),
            }
        };
        assert_eq!(result, 1 + 2 + 3 + 4 + 5);
        let remembered: Vec<_> = vm
            .virtual_call_memo
            .iter()
            .filter(|memo| memo.caller != 0)
            .collect();
        assert_eq!(
            remembered.len(),
            1,
            "the loop's one call site is remembered"
        );
        let (_, target) = vm
            .static_virtual_call_cache
            .get_index(remembered[0].entry)
            .expect("the memo names a cache entry");
        assert!(
            target
                .shared_frame_type_args
                .as_deref()
                .is_some_and(|args| args == [bex_vm_types::RealizedTy::string()]),
            "`Counter<string>`'s frames share its type argument",
        );

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        let heap = Arc::clone(&vm.heap);
        let (_stats, _remapped_roots, forwarding) = unsafe { heap.collect_garbage(&roots) };
        vm.forward_roots(&mut ::bex_vm_types::ForwardRoots::new(&forwarding, &*heap));
        assert!(vm.virtual_call_memo.iter().all(|memo| memo.caller == 0));
    }

    #[test]
    fn shared_frame_type_args_copy_before_a_write() {
        let shared: Arc<[bex_vm_types::RealizedTy]> =
            Arc::from(vec![bex_vm_types::RealizedTy::int()]);
        let mut args = super::FrameTypeArgs::shared(Arc::clone(&shared));
        assert!(!args.owns_nothing());
        args.to_mut().push(bex_vm_types::RealizedTy::string());
        assert_eq!(&shared[..], &[bex_vm_types::RealizedTy::int()]);
        assert_eq!(
            args.as_slice(),
            &[
                bex_vm_types::RealizedTy::int(),
                bex_vm_types::RealizedTy::string()
            ]
        );
        assert!(matches!(args.0, super::FrameTypeArgsRepr::Owned(_)));
        assert!(super::FrameTypeArgs::default().owns_nothing());
    }

    #[test]
    fn frame_type_args_root_and_forward_runtime_heads() {
        let (mut vm, native_ptr) = vm_with_native_entry();
        vm.set_entry_point(native_ptr, &[]);

        let tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let class_ptr = vm.tlab.alloc(Object::Class(Box::new(bex_vm_types::Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("LiveArg")),
            body: bex_vm_types::ClassBody::Fields(Vec::new()),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::new(),
            stream_done: false,
            type_tag: tag,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));
        let Some(Frame::Bytecode(frame)) = vm.frames.last_mut() else {
            panic!("expected trampoline bytecode frame");
        };
        frame.type_args = vec![bex_vm_types::RealizedTy::Class(
            bex_vm_types::TypeHead::new(class_ptr, tag),
            Box::new([]),
        )]
        .into();

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        assert!(
            roots.contains(&class_ptr),
            "a live realized frame argument must root its declaration without metadata",
        );

        let gc_heap = std::sync::Arc::clone(&vm.heap);
        let (_stats, _remapped_roots, forwarding) = unsafe { gc_heap.collect_garbage(&roots) };
        let moved = forwarding
            .get(class_ptr)
            .expect("the frame type argument's declaration must survive collection");
        let heap = Arc::clone(&vm.heap);
        vm.forward_roots(&mut ::bex_vm_types::ForwardRoots::new(&forwarding, &*heap));

        let Some(Frame::Bytecode(frame)) = vm.frames.last() else {
            panic!("expected trampoline bytecode frame");
        };
        let bex_vm_types::RealizedTy::Class(head, ..) = &frame.type_args[0] else {
            panic!("the frame argument must remain the dynamic class type")
        };
        assert_eq!(head.ptr(), moved);
    }

    #[test]
    fn pending_native_call_type_args_root_and_forward_runtime_heads() {
        let (mut vm, native_ptr) = vm_with_native_entry();
        vm.set_entry_point(native_ptr, &[]);

        let tag = baml_type::typetag::TypeTag::fresh_dynamic();
        let class_ptr = vm.tlab.alloc(Object::Class(Box::new(bex_vm_types::Class {
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(
                Vec::new(),
                baml_type::Name::new("PendingNativeArg"),
            ),
            body: bex_vm_types::ClassBody::Fields(Vec::new()),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::new(),
            stream_done: false,
            type_tag: tag,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));
        vm.pending_call_type_args = vec![bex_vm_types::RealizedTy::Class(
            bex_vm_types::TypeHead::new(class_ptr, tag),
            Box::new([]),
        )];

        let mut roots = Vec::new();
        vm.collect_roots(&mut roots);
        assert!(
            roots.contains(&class_ptr),
            "a native call's realized argument must root its runtime declaration",
        );

        let gc_heap = std::sync::Arc::clone(&vm.heap);
        let (_stats, _remapped_roots, forwarding) = unsafe { gc_heap.collect_garbage(&roots) };
        let moved = forwarding
            .get(class_ptr)
            .expect("the pending native type argument must survive collection");
        let heap = Arc::clone(&vm.heap);
        vm.forward_roots(&mut ::bex_vm_types::ForwardRoots::new(&forwarding, &*heap));

        let bex_vm_types::RealizedTy::Class(head, ..) = &vm.pending_call_type_args[0] else {
            panic!("the pending native argument must remain the dynamic class type")
        };
        assert_eq!(head.ptr(), moved);
    }
}

impl RootHaver for Frame {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        match self {
            Frame::Bytecode(f) => f.visit_roots(visitor),
            Frame::Native(f) => f.visit_roots(visitor),
        }
    }
}

enum InFlightContext {
    Carried(Value),
    Fresh {
        trace: Arc<[StackFrame]>,
        cause: Value,
    },
}

struct ContextTransfer {
    handling: Value,
    target: Value,
}

#[doc(hidden)]
mod error_evidence;
mod shape_cache;
use error_evidence::RaiseEntry;

enum CalleeParams<'a> {
    Function(&'a Function),
    Host(&'a bex_vm_types::HostClosure),
}

impl CalleeParams<'_> {
    fn arity(&self) -> usize {
        match self {
            Self::Function(function) => function.arity,
            Self::Host(host) => host.arity,
        }
    }

    fn layout(&self) -> baml_type::CallLayout {
        match self {
            Self::Function(function) => function.argument_layout(),
            Self::Host(host) => baml_type::CallLayout::from_modes(
                host.params
                    .iter()
                    .map(|param| (param.name.clone(), param.mode)),
            ),
        }
    }

    fn layout_is(&self, layout: &baml_type::CallLayout) -> bool {
        match self {
            Self::Function(function) => function.argument_layout_is(layout),
            Self::Host(_) => self.layout() == *layout,
        }
    }
}

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent VM execution flags"
)]
pub struct BexVm {
    pub frames: FrameStack,

    pending_entry_frame_panic: Option<VmPanic>,

    pub stack: EvalStack,

    pub op_count: u64,

    pub cur_pc: usize,

    pub heap: Arc<BexHeap>,

    hotswap_enabled: bool,

    pub early_yield: EarlyYieldCheck,

    pub dispatch_fast_path: bool,

    pub tlab: Tlab,

    shapes: shape_cache::ShapeCache,

    pub globals: VmGlobals,

    pub pending_globals: Option<Box<[bool]>>,

    pub packages: Arc<crate::package_load::PackageIndex>,

    pub dynamic_dispatch: Arc<crate::package_load::DynDispatchTables>,

    error_class_ptrs: Arc<[HeapPtr]>,

    panic_class_ptrs: Arc<[HeapPtr]>,

    stdlib_heads: Arc<crate::package_load::StdlibHeads>,

    pub thread_id: NonZeroU64,

    pub(crate) monitors: crate::package_baml::TaskMonitors,

    pub(crate) telemetry: Option<TelemetryState>,
    pub(crate) trace_scope: btel_types::RecordingId,
    manual_activations: Vec<ManualActivation>,

    pending_telemetry_wait: Option<(usize, ClockInstant)>,

    checkpoint_passed: bool,

    context_transfers: Vec<ContextTransfer>,

    pub argv: Arc<[String]>,

    pending_call_trace: Option<CallTrace>,
    thread_local_call: bool,
    pending_trace_hooks: Vec<PendingTraceHook>,
    pub(crate) hotswap_prepared: Option<crate::hotswap::PreparedPatch>,
    held_traces: Vec<(usize, CallTrace)>,
    trace_scope_frame: usize,
    entry_reservation: Option<bex_vm_types::trace::ReservedSpanData>,
    inherited_hook_suppression: bool,
    pending_host_trace: Option<CallTrace>,
    entry_trace: Option<crate::telemetry::TraceConfig>,
    entry_trace_context: Option<Arc<ContextPatch>>,
    root_context: Context,
    pending_call_type_args: Vec<bex_vm_types::RealizedTy>,
    saved_call_type_args: Vec<Vec<bex_vm_types::RealizedTy>>,
    pending_call_passes_type_args: bool,

    static_load_type_cache: FxHashMap<(usize, usize), LoadTypeSite>,
    static_virtual_call_cache: VirtualSiteCache<StaticVirtualCallTarget>,
    virtual_call_memo: Box<[VirtualCallMemo]>,
    static_virtual_field_cache: VirtualSiteCache<usize>,
    pub(crate) impl_cache: std::cell::RefCell<crate::impl_cache::ImplCache>,
    pub(crate) json_decode_cache: crate::package_baml::json::DecodeCache,
    pub(crate) enum_equals_memo: crate::package_baml::EnumEqualsMemo,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VmEventSourceLocation {
    pub file_id: u32,
    pub line: u32,
    pub column: u32,
    pub start_offset: u32,
    pub end_offset: u32,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, PartialEq)]
pub enum VmExecState {
    Await(FutureId),

    AwaitAny(Vec<FutureId>),

    Checkpoint,

    Spawn {
        plan: HeapPtr,
        telemetry: Option<crate::telemetry::ThreadSpawnContext>,
        context: Context,
    },

    SysOp {
        operation: bex_vm_types::SysOp,
        args: Vec<Value>,
        return_type: bex_vm_types::RealizedTy,
        throws_type: bex_vm_types::RealizedTy,
    },

    Complete(Value),

    Event {
        event_name: String,
        data: Value,
        source_location: Option<VmEventSourceLocation>,
    },

    Log {
        level: btel_records::LogLevel,
        event_name: Option<Arc<str>>,
        data: Value,
        source_location: Option<VmEventSourceLocation>,
    },

    EarlyYield,
}

#[derive(Clone, Debug)]
pub struct BytecodeProgram {
    pub objects: ObjectPool,
    pub globals: Vec<bex_vm_types::ConstValue>,
    pub resolved_function_names: HashMap<String, (ObjectIndex, FunctionKind)>,
    pub packages: Vec<bex_vm_types::types::ProgramPackage>,
    pub root: u32,
}

pub fn convert_program(program: bex_vm_types::Program) -> Result<BytecodeProgram, VmInternalError> {
    convert_program_with_trace_hooks(program, true)
}

pub fn convert_program_with_trace_hooks(
    program: bex_vm_types::Program,
    enabled: bool,
) -> Result<BytecodeProgram, VmInternalError> {
    let mut bytecode = convert_program_for_load(program, enabled)?;
    prepare_compact_code(&mut bytecode.objects.0, &bytecode.globals)?;
    Ok(bytecode)
}

pub fn convert_program_for_load(
    program: bex_vm_types::Program,
    enabled: bool,
) -> Result<BytecodeProgram, VmInternalError> {
    program.validate()?;
    let callables = program.rendered_callables();
    let mut objects: Vec<Object> = program
        .objects
        .into_iter()
        .map(crate::package_baml::attach_builtins)
        .collect::<Result<Vec<_>, _>>()?;

    if !enabled {
        disable_declared_trace_hooks(&mut objects);
    }

    let resolved_function_names = callables
        .into_iter()
        .map(|(name, callable)| {
            let Object::Function(function) = &objects[callable.object.raw()] else {
                unreachable!("a rendered callable is a function object")
            };
            (name, (callable.object, function.kind))
        })
        .collect();

    Ok(BytecodeProgram {
        objects: ObjectPool::from_vec(objects),
        globals: program.globals,
        resolved_function_names,
        packages: program.packages,
        root: program.root,
    })
}

fn disable_declared_trace_hooks(objects: &mut [Object]) {
    for object in objects {
        let Object::Function(function) = object else {
            continue;
        };
        let instructions = &mut function.bytecode.instructions;
        if let Some(begin) = instructions
            .iter()
            .position(|instruction| matches!(instruction, Instruction::BeginTraceHook(_)))
        {
            let finish = instructions
                .iter()
                .position(|instruction| matches!(instruction, Instruction::EndTraceHook))
                .expect("hook decision boundary");
            let offset = isize::try_from(finish + 1 - begin).expect("hook prologue fits a jump");
            instructions[begin] = Instruction::Jump(offset);
            instructions[finish] = Instruction::Pop(0);
        }
        for instruction in instructions {
            if matches!(
                instruction,
                Instruction::TraceHookHidden
                    | Instruction::TraceHookTiming
                    | Instruction::TraceHookSpan
                    | Instruction::TraceHookRich
                    | Instruction::TraceHookEmptySpan
            ) {
                *instruction = Instruction::Pop(0);
            }
            if let Instruction::CallHooked { callee, ntypeargs } = *instruction {
                *instruction = Instruction::Call { callee, ntypeargs };
            }
        }
    }
}

pub fn prepare_compact_code(
    objects: &mut [Object],
    globals: &[bex_vm_types::ConstValue],
) -> Result<(), VmInternalError> {
    let arities: Vec<Option<usize>> = globals
        .iter()
        .map(|global| match global {
            bex_vm_types::ConstValue::Object(index) => match objects.get(index.raw()) {
                Some(Object::Function(function)) => Some(function.arity),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let global_arity =
        |global: bex_vm_types::GlobalIndex| arities.get(global.raw()).copied().flatten();
    let ctx = bex_vm_types::stack_effect::StackContext::new(&global_arity);
    for object in objects.iter_mut() {
        if let Object::Function(function) = object {
            let compact = function
                .bytecode
                .lower_verified(&ctx, function.real_local_count)
                .map_err(|error| {
                    VmInternalError::InvalidProgram(bex_vm_types::types::InvalidProgram(format!(
                        "function `{}` fails the operand-stack check: {error}",
                        function.name()
                    )))
                })?;
            function.bytecode.compact = Some(compact);
        }
    }
    crate::call_specialize::specialize_calls(objects, globals);
    Ok(())
}

pub fn resolve_error_class_ptrs(
    packages: &crate::package_load::PackageIndex,
) -> Result<Arc<[HeapPtr]>, VmInternalError> {
    ErrorClass::ALL
        .iter()
        .map(ErrorClass::item)
        .chain(std::iter::once(crate::lang_items::BAML_TIME_DURATION))
        .map(|item| lang_declaration_required(packages, item))
        .collect()
}

fn lang_declaration_required(
    packages: &crate::package_load::PackageIndex,
    item: baml_base::LangItem,
) -> Result<HeapPtr, VmInternalError> {
    packages.lang_declaration(item).ok_or_else(|| {
        VmInternalError::InvalidProgram(bex_vm_types::types::InvalidProgram(format!(
            "the executable does not load `{item}`: the `{}` language package is required",
            item.package().manifest_name()
        )))
    })
}

pub fn require_lang_items(
    packages: &crate::package_load::PackageIndex,
) -> Result<(), VmInternalError> {
    crate::lang_items::runtime_items()
        .filter(|item| packages.lang_package(item.package()).is_some())
        .try_for_each(|item| {
            if packages.lang_declaration(item).is_some() {
                Ok(())
            } else {
                Err(VmInternalError::InvalidProgram(
                    bex_vm_types::types::InvalidProgram(format!(
                        "the executable's `{}` language package does not declare `{item}`, which the runtime names",
                        item.package().manifest_name()
                    )),
                ))
            }
        })
}

pub struct StdlibTables {
    pub error_class_ptrs: Arc<[HeapPtr]>,
    pub panic_class_ptrs: Arc<[HeapPtr]>,
    pub heads: Arc<crate::package_load::StdlibHeads>,
}

impl StdlibTables {
    pub fn resolve(packages: &crate::package_load::PackageIndex) -> Result<Self, VmInternalError> {
        let error_class_ptrs = resolve_error_class_ptrs(packages)?;
        let panic_class_ptrs = resolve_panic_class_ptrs(packages)?;
        require_lang_items(packages)?;
        Ok(Self {
            error_class_ptrs,
            panic_class_ptrs,
            heads: Arc::new(crate::package_load::StdlibHeads::resolve(packages)),
        })
    }
}

const DURATION_CLASS_PTR_INDEX: usize = ErrorClass::ALL.len();

pub fn resolve_panic_class_ptrs(
    packages: &crate::package_load::PackageIndex,
) -> Result<Arc<[HeapPtr]>, VmInternalError> {
    PanicClass::ALL
        .iter()
        .map(PanicClass::item)
        .map(|item| lang_declaration_required(packages, item))
        .collect()
}

fn function_object_ty<C: baml_type::normalize::TypeContext<bex_vm_types::TypeHead>>(
    ctx: &C,
    f: &bex_vm_types::types::Function,
    type_args: &[bex_vm_types::RealizedTy],
    drop_receiver: bool,
) -> Result<bex_vm_types::ConcreteRealizedTy, VmInternalError> {
    use baml_type::FunctionParamMode;
    use bex_vm_types::{ConcreteRealizedTy, RealizedFunctionParamTy};

    let materialize =
        |t: &bex_vm_types::TyTemplate| -> Result<bex_vm_types::RealizedTy, VmInternalError> {
            t.substitute(type_args, ctx)
                .map_err(|e| VmInternalError::TypeSubstitution {
                    message: e.to_string(),
                })
        };
    let params = f
        .param_types
        .iter()
        .enumerate()
        .skip(usize::from(drop_receiver))
        .map(|(i, ty)| {
            Ok(RealizedFunctionParamTy {
                name: f
                    .param_names
                    .get(i)
                    .filter(|n| !n.is_empty())
                    .map(|n| Name::new(n.as_str())),
                ty: materialize(ty)?,
                mode: if f.param_has_default.get(i).copied().unwrap_or(false) {
                    FunctionParamMode::Optional
                } else {
                    FunctionParamMode::Required
                },
            })
        })
        .collect::<Result<Vec<_>, VmInternalError>>()?;
    Ok(ConcreteRealizedTy::Function {
        params: params.into(),
        ret: Box::new(materialize(&f.return_type)?),
        throws: Box::new(materialize(&f.throws_type)?),
    })
}

pub(crate) struct CallableSignature {
    pub(crate) name: Option<String>,
    pub(crate) params: Box<[bex_vm_types::RealizedFunctionParamTy]>,
    pub(crate) ret: bex_vm_types::RealizedTy,
    pub(crate) throws: bex_vm_types::RealizedTy,
    pub(crate) docstring: Option<String>,
}

pub(crate) fn function_callable_signature<
    C: baml_type::normalize::TypeContext<bex_vm_types::TypeHead>,
>(
    ctx: &C,
    f: &bex_vm_types::types::Function,
    type_args: &[bex_vm_types::RealizedTy],
    drop_receiver: bool,
) -> Result<CallableSignature, VmInternalError> {
    use bex_vm_types::ConcreteRealizedTy;
    let ConcreteRealizedTy::Function {
        params,
        ret,
        throws,
        ..
    } = function_object_ty(ctx, f, type_args, drop_receiver)?
    else {
        unreachable!("function_object_ty always builds a Function type")
    };
    Ok(CallableSignature {
        name: f.declared_name().map(ToString::to_string),
        params,
        ret: *ret,
        throws: *throws,
        docstring: f.docstring.clone(),
    })
}

fn value_type_tag(value: Value) -> i64 {
    use bex_vm_types::{ValueKind, types::type_tags};

    match value.kind() {
        ValueKind::OmittedArg => type_tags::UNKNOWN,
        ValueKind::Int(_) => type_tags::INT,
        ValueKind::Bool(_) => type_tags::BOOL,
        ValueKind::Null => type_tags::NULL,
        ValueKind::Float(_) => type_tags::FLOAT,
        ValueKind::Object(ptr) => {
            let obj = unsafe { ptr.get() };
            match obj {
                Object::Float(_) => type_tags::FLOAT,
                Object::Int(_) => type_tags::INT,
                Object::String(_) => type_tags::STRING,
                Object::Bigint(_) => type_tags::BIGINT,
                Object::Uint8Array(_) => type_tags::UINT8ARRAY,
                Object::Variant(_) => type_tags::ENUM,
                Object::Array(_) => type_tags::LIST,
                Object::Map(_) => type_tags::MAP,
                Object::Tuple(_) => type_tags::TUPLE,
                Object::Function(_) => type_tags::FUNCTION,
                Object::Closure(_) => type_tags::FUNCTION,
                Object::BoundMethod(_) => type_tags::FUNCTION,
                Object::GenericFunction(_) => type_tags::FUNCTION,
                Object::HostClosure(_) => type_tags::FUNCTION,
                Object::Cell(_) => type_tags::UNKNOWN,
                Object::Future(_) => type_tags::FUTURE,
                Object::Enum(_) => type_tags::ENUM,
                Object::Type(_) => type_tags::TYPE,
                Object::Class(_) => type_tags::UNKNOWN,
                Object::TypeAlias(_) => type_tags::UNKNOWN,
                Object::Interface(_) => type_tags::UNKNOWN,
                Object::Package(_) => type_tags::UNKNOWN,
                Object::ImplRule(_) => type_tags::UNKNOWN,
                Object::Tombstone => Object::tombstone_reached(),
                #[cfg(feature = "heap_debug")]
                Object::Sentinel(_) => type_tags::UNKNOWN,
                Object::Instance => unsafe { InstanceRef::of(ptr) }
                    .expect("an instance pointer")
                    .class_object()
                    .type_tag
                    .as_i64(),
                Object::RustInstance(instance) => {
                    let class_obj = unsafe { instance.class.get() };
                    let Object::Class(class) = class_obj else {
                        unreachable!("RustInstance.class does not point to a Class object")
                    };
                    class.type_tag.as_i64()
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
enum BigintOperand {
    Heap(HeapPtr),
    Int(i64),
}

impl BexVm {
    #[inline]
    #[must_use]
    #[allow(
        clippy::unused_self,
        reason = "the `&self` borrow is load-bearing — it ties the returned \
                  proof's lifetime to a valid `&BexVm` borrow, which only \
                  exists inside an active permit deref"
    )]
    pub(crate) fn proof(&self) -> PermitProof<'_> {
        #[allow(unsafe_code, reason = "PermitProof::new is the unsafe boundary")]
        unsafe {
            PermitProof::new()
        }
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "VM construction explicitly wires the shared runtime registries and class tables"
    )]
    pub fn new(
        heap: Arc<BexHeap>,
        globals: VmGlobals,
        #[cfg(not(target_arch = "wasm32"))] park_requested: Arc<AtomicBool>,
        argv: Arc<[String]>,
        packages: Arc<crate::package_load::PackageIndex>,
        dynamic_dispatch: Arc<crate::package_load::DynDispatchTables>,
        error_class_ptrs: Arc<[HeapPtr]>,
        panic_class_ptrs: Arc<[HeapPtr]>,
        stdlib_heads: Arc<crate::package_load::StdlibHeads>,
        monitors: Arc<bex_vm_types::MonitorTable>,
        thread_id: NonZeroU64,
        telemetry: Option<TelemetryState>,
        trace_scope: btel_types::RecordingId,
    ) -> Self {
        let tlab = Tlab::new_empty(Arc::clone(&heap));

        let early_yield = EarlyYieldCheck::new(
            #[cfg(not(target_arch = "wasm32"))]
            park_requested,
        );

        let early_yield =
            early_yield.with_gc_pressure(heap.gc_pressure(), bex_heap::gc_policy::POLL_INTERVAL);

        let budget = ThreadStackBudget::default();
        let hotswap_enabled = heap.hotswap_on();
        Self {
            frames: FrameStack::new(budget.clone()),
            pending_entry_frame_panic: None,
            stack: EvalStack::new(budget),
            op_count: 0,
            cur_pc: 0,
            heap,
            hotswap_enabled,
            early_yield,
            dispatch_fast_path: true,
            tlab,
            shapes: shape_cache::ShapeCache::new(),
            globals,
            pending_globals: None,
            error_class_ptrs,
            panic_class_ptrs,
            stdlib_heads,

            thread_id,
            monitors: crate::package_baml::TaskMonitors::new(monitors, thread_id),

            context_transfers: Vec::new(),
            argv,
            pending_call_trace: None,
            thread_local_call: false,
            pending_trace_hooks: Vec::new(),
            hotswap_prepared: None,
            held_traces: Vec::new(),
            trace_scope_frame: usize::MAX,
            entry_reservation: None,
            inherited_hook_suppression: false,
            pending_host_trace: None,
            entry_trace: None,
            entry_trace_context: None,
            root_context: Context::default(),
            pending_call_type_args: Vec::new(),
            saved_call_type_args: Vec::new(),
            pending_call_passes_type_args: false,
            static_load_type_cache: FxHashMap::default(),
            static_virtual_call_cache: VirtualSiteCache::default(),
            virtual_call_memo: vec![VirtualCallMemo::EMPTY; VIRTUAL_CALL_MEMO_SLOTS]
                .into_boxed_slice(),
            static_virtual_field_cache: VirtualSiteCache::default(),
            impl_cache: std::cell::RefCell::default(),
            json_decode_cache: crate::package_baml::json::DecodeCache::default(),
            enum_equals_memo: crate::package_baml::EnumEqualsMemo::default(),
            telemetry,
            trace_scope,
            manual_activations: Vec::new(),
            pending_telemetry_wait: None,
            checkpoint_passed: false,
            packages,
            dynamic_dispatch,
        }
    }

    pub(crate) unsafe fn publish_runtime_object(
        &mut self,
        reservation: bex_heap::Reservation,
        object: Object,
    ) -> Result<HeapPtr, VmInternalError> {
        match object {
            Object::Function(function) => {
                Ok(unsafe { self.tlab.publish_function(reservation, function) }?)
            }
            other => Ok(unsafe { self.tlab.publish(reservation, other) }),
        }
    }

    pub fn current_call_type_args(&self) -> &[bex_vm_types::RealizedTy] {
        &self.pending_call_type_args
    }

    pub(crate) fn activate_manual_span(
        &mut self,
        span: &crate::telemetry::manual::ManualSpan,
    ) -> Result<(), &'static str> {
        if span.scope != self.trace_scope || span.is_closed() {
            return Err("span is closed or belongs to another runtime");
        }
        let frame_idx = self.frames.len().saturating_sub(1);
        if self
            .manual_activations
            .last()
            .is_some_and(|active| active.frame == frame_idx)
        {
            return Err("span scope is already active");
        }
        let Some(Frame::Bytecode(frame)) = self.frames.get_mut(frame_idx) else {
            return Err("span activation requires a bytecode scope");
        };
        let context = std::mem::replace(&mut frame.context, span.context.clone());
        self.manual_activations.push(ManualActivation {
            frame: frame_idx,
            context,
            telemetry: self.telemetry.as_mut().and_then(|state| span.enter(state)),
        });
        self.trace_scope_frame = frame_idx;
        Ok(())
    }

    fn save_call_type_args(&mut self, args: Vec<bex_vm_types::RealizedTy>) {
        let outer = std::mem::replace(&mut self.pending_call_type_args, args);
        self.saved_call_type_args.push(outer);
    }

    fn restore_call_type_args(&mut self) {
        self.pending_call_type_args = self
            .saved_call_type_args
            .pop()
            .expect("a call saved its outer type arguments");
    }

    fn hold_trace(&mut self, frame_idx: usize, trace: CallTrace) {
        self.held_traces.push((frame_idx, trace));
        self.trace_scope_frame = frame_idx;
    }

    #[allow(
        clippy::inline_always,
        reason = "benchmarked return hot path keeps one comparison inline and cleanup cold"
    )]
    #[inline(always)]
    fn end_manual_activation(&mut self, frame_idx: usize) {
        if self.trace_scope_frame == frame_idx {
            self.restore_trace_scope(frame_idx);
        }
    }

    #[cold]
    #[inline(never)]
    fn restore_trace_scope(&mut self, frame_idx: usize) {
        if self
            .held_traces
            .last()
            .is_some_and(|(frame, _)| *frame == frame_idx)
        {
            self.held_traces.pop();
        }
        if let Some(previous) = self
            .manual_activations
            .pop_if(|active| active.frame == frame_idx)
        {
            self.restore_activation(previous);
        }
        self.reset_trace_scope_frame();
    }

    fn restore_activation(&mut self, previous: ManualActivation) {
        if let (Some(saved), Some(state)) = (previous.telemetry, &mut self.telemetry) {
            saved.restore(state);
        }
        if let Some(Frame::Bytecode(frame)) = self.frames.get_mut(previous.frame) {
            frame.context = previous.context;
        }
    }

    fn reset_trace_scope_frame(&mut self) {
        self.trace_scope_frame = self
            .held_traces
            .last()
            .map(|(frame, _)| *frame)
            .into_iter()
            .chain(self.manual_activations.last().map(|scope| scope.frame))
            .max()
            .unwrap_or(usize::MAX);
    }

    pub(crate) fn current_span_id(&self) -> Option<bex_vm_types::trace::SpanId> {
        self.telemetry.as_ref()?;
        self.frame_receipt(self.frames.len().checked_sub(1)?)?
            .span_id()
            .map(|local| bex_vm_types::trace::SpanId::new(self.trace_scope, local))
    }

    fn trace_attachment_error(&mut self, message: &str) -> VmError {
        VmError::thrown_fresh(self.panic_to_exception_value(VmPanic::UserPanic {
            message: message.to_owned(),
        }))
    }

    pub fn current_context(&self) -> &Context {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| match frame {
                Frame::Bytecode(frame) => Some(&frame.context),
                Frame::Native(_) => None,
            })
            .unwrap_or(&self.root_context)
    }

    pub fn hooks_suppressed(&self) -> bool {
        self.inherited_hook_suppression
            || self.pending_trace_hooks.iter().any(|hook| hook.evaluating)
    }

    pub fn inherit_hook_suppression(&mut self, suppressed: bool) {
        assert!(
            self.frames.is_empty(),
            "hook suppression must precede task entry"
        );
        self.inherited_hook_suppression = suppressed;
    }

    fn begin_trace_hook(&mut self, frame: usize, with_settings: bool) -> Result<Value, VmError> {
        if self.telemetry.is_none() || self.hooks_suppressed() {
            self.finish_trace_hook(frame, Value::NULL)?;
            return Ok(Value::NULL);
        }
        let pending = self.pending_trace_hooks.last_mut().expect("hooked entry");
        debug_assert_eq!(pending.frame, frame);
        pending.evaluating = true;
        if !with_settings {
            return Ok(Value::bool(true));
        }
        let trace = pending.trace.as_ref();
        let config = trace.map(|trace| trace.telemetry).unwrap_or_default();
        let context = trace.and_then(|trace| trace.context.clone());
        let function = unsafe { self.load_function(frame)? };
        let mut options = self.telemetry.as_ref().map_or_else(
            || crate::telemetry::ordinary_settings(function, config),
            |state| state.entry_settings(function, config),
        );
        options.context = context;
        Ok(crate::package_trace::alloc_settings(self, &options))
    }

    fn finish_trace_hook(&mut self, frame_idx: usize, result: Value) -> Result<(), VmError> {
        let returned = if result.is_null() {
            None
        } else {
            Some(self.trace_config(result)?)
        };
        self.finish_trace_hook_config(frame_idx, returned)
    }

    fn finish_trace_hook_config(
        &mut self,
        frame_idx: usize,
        returned: Option<CallTrace>,
    ) -> Result<(), VmError> {
        let mut pending = self.pending_trace_hooks.pop().expect("hooked entry");
        debug_assert_eq!(pending.frame, frame_idx);
        if let Some(returned) = returned {
            let previous = pending.trace.take();
            let reservation = previous
                .as_ref()
                .and_then(|trace| trace.reservation.clone());
            let reserved = previous
                .as_ref()
                .is_some_and(|trace| trace.telemetry.reserved_id.is_some());
            let (under, over) = if reserved {
                (
                    returned.context.as_ref(),
                    previous.as_ref().and_then(|trace| trace.context.as_ref()),
                )
            } else {
                (
                    previous.as_ref().and_then(|trace| trace.context.as_ref()),
                    returned.context.as_ref(),
                )
            };
            let context = match (under, over) {
                (Some(under), Some(over)) => {
                    let mut patch = under.as_ref().clone();
                    patch.compose(over.as_ref().clone());
                    (!patch.is_empty()).then(|| Arc::new(patch))
                }
                (Some(patch), None) | (None, Some(patch)) => Some(patch.clone()),
                (None, None) => None,
            };
            let telemetry = if reserved {
                let prior = previous.unwrap().telemetry;
                crate::telemetry::TraceConfig {
                    inputs: Some(
                        prior.inputs == Some(true) || returned.telemetry.inputs == Some(true),
                    ),
                    output: Some(
                        prior.output == Some(true) || returned.telemetry.output == Some(true),
                    ),
                    error: Some(
                        prior.error == Some(true) || returned.telemetry.error == Some(true),
                    ),
                    ..prior
                }
            } else {
                returned.telemetry
            };
            pending.trace = Some(CallTrace {
                telemetry,
                context,
                reservation,
            });
        }
        let Frame::Bytecode(frame) = &mut self.frames[frame_idx] else {
            unreachable!()
        };
        if let Some(patch) = pending
            .trace
            .as_ref()
            .and_then(|trace| trace.context.as_deref())
        {
            frame.context = frame.context.with_patch(patch);
        }
        let context = frame.context.clone();
        let passthrough = unsafe { self.load_function(frame_idx)? }.trace_passthrough;
        if passthrough {
            if let Some(state) = &mut self.telemetry {
                state.set_context(context);
            }
            self.hold_trace(frame_idx, pending.trace.unwrap_or_default());
            return Ok(());
        }
        if self.telemetry.is_none() {
            return Ok(());
        }
        let Frame::Bytecode(frame) = &self.frames[frame_idx] else {
            unreachable!()
        };
        let locals_offset = frame.locals_offset;
        let type_args = frame.type_args.clone();
        let function = unsafe { self.load_function(frame_idx)? };
        let callee = self
            .frame_function_identity(frame_idx)
            .expect("hook target identity");
        let caller_at = pending.caller.and_then(|caller| self.live_frame(caller));
        let caller = caller_at.and_then(|at| self.frame_identity(at));
        let observed = caller_at.is_some_and(|at| self.frame_receipt(at).is_some());
        let args: SmallVec<[Value; 8]> = self.stack.as_slice()
            [locals_offset.raw()..locals_offset.raw() + function.arity]
            .iter()
            .map(|value| {
                value
                    .as_object_ptr()
                    .and_then(|ptr| match self.get_object(ptr) {
                        Object::Cell(cell) => Some(cell.load()),
                        _ => None,
                    })
                    .unwrap_or(*value)
            })
            .collect();
        if let Some(state) = &mut self.telemetry {
            state.set_context(context);
            let telemetry = unsafe {
                state.enter_bytecode_with_trace(
                    function,
                    callee,
                    caller,
                    pending.caller_pc,
                    observed,
                    &args,
                    pending.trace.as_ref().map(|trace| trace.telemetry),
                    CallTypeArgs {
                        carried: &type_args,
                        passed: &[],
                    },
                    |caller, callee, late| {
                        Self::register_call_path_functions(&self.heap, caller, callee, late)
                    },
                )
            };
            let Frame::Bytecode(frame) = &mut self.frames[frame_idx] else {
                unreachable!()
            };
            frame.telemetry = telemetry;
        }
        Ok(())
    }

    pub fn set_root_context(&mut self, context: Context) {
        assert!(
            self.frames.is_empty(),
            "root context must precede invocation entry"
        );
        if let Some(telemetry) = &mut self.telemetry {
            telemetry.set_context(context.clone());
        }
        self.root_context = context;
    }

    pub fn invocation_ancestry(&self) -> Option<crate::telemetry::ThreadSpawnContext> {
        self.telemetry
            .as_ref()
            .map(TelemetryState::hidden_spawn_context)
    }

    pub fn set_entry_reservation(&mut self, reservation: &bex_vm_types::trace::ReservedSpanData) {
        self.entry_reservation = Some(reservation.clone());
    }

    pub(crate) fn passthrough_trace(&self) -> Result<CallTrace, &'static str> {
        let Some(frame) = self.frames.len().checked_sub(1) else {
            return Err("trace._passthrough requires a pass-through invocation");
        };
        self.held_traces
            .last()
            .filter(|(index, _)| *index == frame)
            .map(|(_, trace)| trace.clone())
            .ok_or("trace._passthrough requires a pass-through invocation")
    }

    pub fn set_entry_trace(
        &mut self,
        options: &bex_vm_types::trace::TraceOptionsData,
        reserved_id: Option<btel_types::TelemetryId>,
    ) {
        self.entry_trace_context.clone_from(&options.context);
        self.entry_trace = Some(crate::telemetry::TraceConfig {
            mode: options.mode,
            inputs: options.inputs,
            output: options.output,
            error: options.error,
            reserved_id,
        });
    }

    fn decode_log_event(
        &self,
        payload: Value,
    ) -> Result<(btel_records::LogLevel, Option<Arc<str>>, Value), VmInternalError> {
        use btel_records::LogLevel;
        let map = self.as_string_map(&payload)?;
        let level = map
            .get("level")
            .ok_or(VmInternalError::InvalidLogEvent("missing level"))?;
        let level = match self.as_string(level)?.as_str() {
            "info" => LogLevel::Info,
            "debug" => LogLevel::Debug,
            "warn" => LogLevel::Warn,
            "error" => LogLevel::Error,
            _ => return Err(VmInternalError::InvalidLogEvent("unknown level")),
        };
        let name = map
            .get("event_name")
            .filter(|value| !value.is_null() && !value.is_omitted())
            .map(|value| {
                self.as_string(value)
                    .map(|name| Arc::<str>::from(name.as_str()))
            })
            .transpose()?;
        let data = *map
            .get("data")
            .ok_or(VmInternalError::InvalidLogEvent("missing data"))?;
        Ok((level, name, data))
    }

    fn record_log(
        &mut self,
        frame_idx: usize,
        level: btel_records::LogLevel,
        name: Option<Arc<str>>,
        data: Value,
    ) {
        if self.telemetry.is_none() {
            return;
        }
        let Some(function) = self.frame_identity(frame_idx) else {
            return;
        };
        let function = unsafe { self.define_telemetry_function(function) }
            .expect("observed callee must support telemetry");
        let context = self.current_context().clone();
        let state = self.telemetry.as_mut().unwrap();
        state.set_context(context);
        unsafe {
            state.record_log(
                function,
                u32::try_from(self.cur_pc).unwrap_or(u32::MAX),
                level,
                name,
                data,
            );
        }
    }

    fn restore_caller_context(&mut self, frame_idx: usize) {
        let Some(state) = &mut self.telemetry else {
            return;
        };
        let context = self.frames[..frame_idx]
            .iter()
            .rev()
            .find_map(|frame| match frame {
                Frame::Bytecode(frame) => Some(&frame.context),
                Frame::Native(_) => None,
            })
            .unwrap_or(&self.root_context);
        state.select_context(context);
    }

    fn trace_selection(&self, value: Value) -> Option<TraceSelection<'_>> {
        match &self.as_rust_instance(&value).ok()?.payload {
            bex_vm_types::RustPayload::TraceOptions(options) => {
                Some(TraceSelection::Options(options))
            }
            bex_vm_types::RustPayload::ReservedSpan(reservation) => {
                Some(TraceSelection::Reservation(reservation))
            }
            _ => None,
        }
    }

    pub(crate) fn span_creation_trace(&self, value: Value) -> Result<CallTrace, &'static str> {
        let held = self.passthrough_trace()?;
        let (options, reserved_id, reservation) = match self
            .trace_selection(value)
            .ok_or("invalid trace configuration")?
        {
            TraceSelection::Options(options) => (options.clone(), None, None),
            TraceSelection::Reservation(reservation) => {
                if !held
                    .reservation
                    .as_ref()
                    .is_some_and(|claim| claim.shares_claim(reservation))
                {
                    return Err(
                        "reservation claim does not belong to this pass-through invocation",
                    );
                }
                let id = reservation.materialize(self.trace_scope)?;
                (
                    reservation.options.clone(),
                    Some(id),
                    Some(reservation.clone()),
                )
            }
        };
        Ok(CallTrace {
            telemetry: crate::telemetry::TraceConfig {
                mode: options.mode,
                inputs: options.inputs,
                output: options.output,
                error: options.error,
                reserved_id,
            },
            context: options.context,
            reservation,
        })
    }

    fn trace_config(&mut self, value: Value) -> Result<CallTrace, VmError> {
        use bex_vm_types::trace::ReservationError;

        let Some(selection) = self.trace_selection(value) else {
            return Err(
                self.trace_attachment_error("$trace expects trace.Options or trace.ReservedSpan")
            );
        };
        let (options, reserved_id, reservation) = match selection {
            TraceSelection::Options(options) => (options.clone(), None, None),
            TraceSelection::Reservation(reservation) => {
                if reservation.is_forwarded_claim()
                    && !self
                        .passthrough_trace()
                        .ok()
                        .and_then(|held| held.reservation)
                        .is_some_and(|claim| claim.shares_claim(reservation))
                {
                    return Err(self.trace_attachment_error(
                        "reservation claim can only be forwarded by its pass-through invocation",
                    ));
                }
                let local = match reservation.enter(self.trace_scope) {
                    Ok(local) => local,
                    Err(error) => {
                        return Err(self.trace_attachment_error(match error {
                            ReservationError::WrongScope => {
                                "trace.ReservedSpan belongs to a different runtime"
                            }
                            ReservationError::AlreadyAttached => {
                                "trace.ReservedSpan can only be attached once"
                            }
                        }));
                    }
                };
                (
                    reservation.options.clone(),
                    Some(local),
                    Some(reservation.clone()),
                )
            }
        };
        Ok(CallTrace {
            telemetry: crate::telemetry::TraceConfig {
                mode: options.mode,
                inputs: options.inputs,
                output: options.output,
                error: options.error,
                reserved_id,
            },
            context: options.context,
            reservation,
        })
    }

    fn type_operand_value(&mut self, value: Value) -> Result<TypeValue, VmError> {
        let direct = value.as_object_ptr().and_then(|ptr| {
            let Object::Type(type_value) = self.get_object(ptr) else {
                return None;
            };
            Some((**type_value).clone())
        });
        if let Some(type_value) = direct {
            return Ok(type_value);
        }
        Err(VmInternalError::TypeError {
            expected: Type::Object(ObjectType::Type),
            got: self.type_of(&value),
        }
        .into())
    }

    fn bound_parts(&self, bound: Value) -> Result<BoundParts, VmError> {
        if let Some(ptr) = bound.as_object_ptr()
            && let Object::Type(type_value) = self.get_object(ptr)
            && let bex_vm_types::RealizedTy::Interface(head, args, assoc) = &type_value.ty
        {
            return Ok((*head, args.clone(), assoc.clone()));
        }
        Err(VmInternalError::TypeError {
            expected: Type::Object(ObjectType::Type),
            got: self.type_of(&bound),
        }
        .into())
    }

    fn satisfies_bound(&mut self, value: Value, bound: Value) -> Result<bool, VmError> {
        let ty = self.type_operand_value(value)?.ty;
        let (head, args, assoc) = self.bound_parts(bound)?;
        Ok(self.check_bound(&ty, (head, args, assoc), Some(value)) == BoundCheck::Satisfied)
    }

    pub fn bound_admits(&self, ty: &bex_vm_types::RealizedTy) -> bool {
        baml_type::normalize::normalize(ty.as_ty(), self).is_concrete()
    }

    pub fn check_bound(
        &self,
        ty: &bex_vm_types::RealizedTy,
        (head, args, assoc): BoundParts,
        within: Option<Value>,
    ) -> BoundCheck {
        if !self.bound_admits(ty) {
            return BoundCheck::NotConcrete;
        }
        let resolver = match within {
            Some(value) => crate::package_baml::resolve::ImplResolver::for_value(self, value),
            None => crate::package_baml::resolve::ImplResolver::new(self),
        };
        if resolver.type_implements(ty, head, &args, &assoc) {
            BoundCheck::Satisfied
        } else {
            BoundCheck::NotImplemented
        }
    }

    fn take_type_args(&mut self, start: usize, count: usize) -> Result<TakenTypeArgs, VmError> {
        let end = start
            .checked_add(count)
            .filter(|end| *end <= self.stack.len())
            .ok_or(VmInternalError::NotEnoughItemsOnStack(count))?;
        if count == 0 {
            return Ok(TakenTypeArgs::default());
        }
        let mut type_args = TakenTypeArgs {
            tys: Vec::with_capacity(count),
        };
        for slot in start..end {
            let value = self.stack[StackIndex::from_raw(slot)];
            type_args.tys.push(self.type_operand_value(value)?.ty);
        }
        drop(
            self.stack
                .drain(StackIndex::from_raw(start)..StackIndex::from_raw(end)),
        );
        Ok(type_args)
    }

    fn take_type_args_below_values(
        &mut self,
        type_arg_count: usize,
        value_count: usize,
    ) -> Result<TakenTypeArgs, VmError> {
        let input_count = type_arg_count
            .checked_add(value_count)
            .expect("VM operand count fits in usize");
        let start = self
            .stack
            .len()
            .checked_sub(input_count)
            .ok_or(VmInternalError::NotEnoughItemsOnStack(input_count))?;
        self.take_type_args(start, type_arg_count)
    }

    #[inline(never)]
    fn take_plain_static_type_args(
        &mut self,
        count: usize,
        value_count: usize,
    ) -> Option<Vec<bex_vm_types::RealizedTy>> {
        let start = self.stack.len().checked_sub(count + value_count)?;
        let end = start + count;
        let mut tys = Vec::with_capacity(count);
        for slot in start..end {
            let ptr = self.stack[StackIndex::from_raw(slot)].as_object_ptr()?;
            let Object::Type(type_value) = self.get_object(ptr) else {
                return None;
            };
            if !crate::reachable::is_statically_declared(&type_value.ty) {
                return None;
            }
            tys.push(type_value.ty.clone());
        }
        drop(
            self.stack
                .drain(StackIndex::from_raw(start)..StackIndex::from_raw(end)),
        );
        Some(tys)
    }

    fn pop_type_args(&mut self, count: usize) -> Result<TakenTypeArgs, VmError> {
        self.take_type_args_below_values(count, 0)
    }

    fn context_error(&self, context: Value) -> Result<Value, VmInternalError> {
        let instance = self.as_instance(&context)?;
        Ok(crate::package_baml::view::errors::Context {
            instance: &instance,
        }
        .error())
    }

    fn context_trace(&self, context: Value) -> Result<Vec<StackFrame>, VmInternalError> {
        use crate::package_baml::view::errors;

        let instance = self.as_instance(&context)?;
        let stack_trace = errors::Context {
            instance: &instance,
        }
        .stack_trace();
        let instance = self.as_instance(&stack_trace)?;
        errors::StackTrace {
            instance: &instance,
        }
        .frames(self)
        .iter()
        .map(|frame| {
            let frame = errors::StackFrame {
                instance: &self.as_instance(frame)?,
            };
            Ok(StackFrame {
                function_name: frame.function_name(self).to_string(),
                file_path: frame.file(self).to_string(),
                error_line: usize::try_from(frame.line()).unwrap_or_default(),
            })
        })
        .collect()
    }

    fn retargeted_context(
        &mut self,
        source: Value,
        error: Value,
    ) -> Result<Value, VmInternalError> {
        let (stack_trace, cause) = {
            let instance = self.as_instance(&source)?;
            let source = crate::package_baml::view::errors::Context {
                instance: &instance,
            };
            (
                source.stack_trace(),
                source.cause(self).unwrap_or(Value::NULL),
            )
        };
        Ok(self.alloc_error_value(ErrorClass::Context, vec![error, stack_trace, cause]))
    }

    pub(crate) fn transfer_context(&mut self, source: Value, target: Value) {
        let handling = self.find_cause_context();
        if handling == Value::NULL || self.context_error(handling) != Ok(source) {
            return;
        }
        let active = self.handler_contexts::<true>();
        self.context_transfers.retain(|transfer| {
            transfer.handling != handling && active.contains(&transfer.handling)
        });
        self.context_transfers
            .push(ContextTransfer { handling, target });
    }

    fn take_context_transfer(&mut self, handling: Value, value: Value) -> Option<Value> {
        let index = self
            .context_transfers
            .iter()
            .position(|transfer| transfer.handling == handling && transfer.target == value)?;
        Some(self.context_transfers.swap_remove(index).handling)
    }

    fn handler_contexts<const ALL: bool>(&self) -> SmallVec<[Value; 1]> {
        let mut contexts = SmallVec::new();
        let mut innermost_bc = true;
        for depth in (0..self.frames.len()).rev() {
            if let Frame::Bytecode(bf) = &self.frames[depth] {
                let pc = if innermost_bc {
                    self.cur_pc
                } else {
                    bf.faulting_pc
                };
                innermost_bc = false;
                let Ok(func) = (unsafe { self.load_function(depth) }) else {
                    if ALL {
                        continue;
                    }
                    break;
                };
                let table = match &func.bytecode.compact {
                    Some(compact) => &compact.handler_context_table,
                    None => &func.bytecode.handler_context_table,
                };
                let entries = table
                    .iter()
                    .filter(|entry| pc >= entry.start_pc && pc < entry.end_pc);
                let value = |entry: &bex_vm_types::bytecode::HandlerContextEntry| {
                    self.stack[Self::local_slot_stack_index(bf.locals_offset, entry.context_slot)]
                };
                if ALL {
                    contexts.extend(entries.map(value));
                } else {
                    contexts.extend(entries.max_by_key(|entry| entry.handler_pc).map(value));
                }
            }
            if !ALL && !contexts.is_empty() {
                break;
            }
        }
        contexts
    }

    pub fn array_element_ty(&self, value: &Value) -> bex_vm_types::RealizedTy {
        value
            .as_object_ptr()
            .and_then(|ptr| match self.get_object(ptr) {
                Object::Array(arr) => Some((*arr.element_ty).clone()),
                _ => None,
            })
            .unwrap_or_else(bex_vm_types::RealizedTy::unknown)
    }

    pub fn map_key_ty(&self, value: &Value) -> bex_vm_types::RealizedTy {
        value
            .as_object_ptr()
            .and_then(|ptr| match self.get_object(ptr) {
                Object::Map(map) => Some((*map.key_ty).clone()),
                _ => None,
            })
            .unwrap_or_else(bex_vm_types::RealizedTy::unknown)
    }

    pub fn map_value_ty(&self, value: &Value) -> bex_vm_types::RealizedTy {
        value
            .as_object_ptr()
            .and_then(|ptr| match self.get_object(ptr) {
                Object::Map(map) => Some((*map.value_ty).clone()),
                _ => None,
            })
            .unwrap_or_else(bex_vm_types::RealizedTy::unknown)
    }

    pub(crate) fn realize_field_ty(
        &self,
        template: &bex_vm_types::TyTemplate,
        class_type_args: &[bex_vm_types::RealizedTy],
    ) -> bex_vm_types::RealizedTy {
        template
            .substitute(class_type_args, self)
            .unwrap_or_else(|e| {
                unreachable!(
                    "class field type template did not realize against realized class args: {e}"
                )
            })
    }

    #[inline]
    pub fn get_object(&self, ptr: HeapPtr) -> &Object {
        unsafe { ptr.get() }
    }

    #[inline]
    pub fn get_instance(&self, ptr: HeapPtr) -> Option<InstanceRef> {
        unsafe { InstanceRef::of(ptr) }
    }

    #[inline]
    pub fn field_to_value(&mut self, field: Field) -> Value {
        match field {
            Field::Value(value) => value,
            Field::Float(float) => self.float_value(float),
            Field::Int(int) => self.int_value(int),
        }
    }

    pub fn load_field_value(&mut self, instance: InstanceRef, index: usize) -> Value {
        let field = instance.load(index);
        self.field_to_value(field)
    }

    fn package(&self, pkg: &Name) -> Option<&bex_vm_types::types::Package> {
        self.get_object(self.packages.accessible(pkg)?).as_package()
    }

    fn package_for_type_in(
        &self,
        current_ptr: HeapPtr,
        qtn: &baml_type::TypeName,
    ) -> Option<&bex_vm_types::types::Package> {
        if !current_ptr.is_null() {
            let current = self.get_object(current_ptr).as_package()?;
            if qtn.is_local() {
                return Some(current);
            }
            let dependency = current.accessible(current_ptr, qtn.package())?;
            return self.get_object(dependency).as_package();
        }
        self.package(qtn.package())
    }

    pub fn lookup_type_in(
        &self,
        current_ptr: HeapPtr,
        qtn: &baml_type::TypeName,
    ) -> Option<HeapPtr> {
        let package = self.package_for_type_in(current_ptr, qtn)?;
        let local = bex_vm_types::types::LocalName {
            namespace: qtn.namespace().clone(),
            name: qtn.name().clone(),
        };
        package
            .classes
            .get(&local)
            .or_else(|| package.enums.get(&local))
            .copied()
    }

    pub fn class_media(&self, head: TypeHead) -> Option<baml_type::MediaKind> {
        match self.get_object(head.ptr()) {
            Object::Class(class) => class.media,
            _ => None,
        }
    }

    pub fn stdlib_heads(&self) -> &crate::package_load::StdlibHeads {
        &self.stdlib_heads
    }

    pub fn is_panic(&self, value: Value) -> bool {
        self.instance_class(value)
            .is_some_and(|class| matches!(self.get_object(class), Object::Class(c) if c.is_panic))
    }

    #[inline]
    pub fn instance_class(&self, value: Value) -> Option<HeapPtr> {
        self.class_instance(value.as_object_ptr()?)
            .map(|(class, _)| class)
    }

    pub fn cleanup_subject(&self, ptr: HeapPtr) -> Option<bex_vm_types::CleanupSubject> {
        unsafe { bex_vm_types::CleanupSubject::at(ptr) }
    }

    pub fn class_instance(&self, ptr: HeapPtr) -> Option<(HeapPtr, &[bex_vm_types::RealizedTy])> {
        unsafe { Object::class_instance_at(ptr) }
    }

    pub fn is_cancelled_panic(&self, value: Value) -> bool {
        self.instance_class(value).is_some_and(|class| {
            self.panic_class_ptrs.get(PanicClass::Cancelled as usize) == Some(&class)
        })
    }

    pub fn declaration_head(&self, qtn: &baml_type::TypeName) -> Option<bex_vm_types::TypeHead> {
        self.declaration_head_in(self.current_runtime_package(), qtn)
    }

    pub fn root_declaration_head(
        &self,
        qtn: &baml_type::TypeName,
    ) -> Option<bex_vm_types::TypeHead> {
        self.declaration_head_in(HeapPtr::null(), qtn)
    }

    fn declaration_head_in(
        &self,
        current_ptr: HeapPtr,
        qtn: &baml_type::TypeName,
    ) -> Option<bex_vm_types::TypeHead> {
        let ptr = self
            .lookup_type_in(current_ptr, qtn)
            .or_else(|| self.lookup_interface_in(current_ptr, qtn))
            .or_else(|| self.lookup_type_alias_ptr_in(current_ptr, qtn))?;
        let tag = match self.get_object(ptr) {
            Object::Class(class) => class.type_tag,
            Object::Enum(enm) => enm.type_tag,
            Object::Interface(iface) => iface.type_tag,
            Object::TypeAlias(alias) => alias.type_tag,
            _ => return None,
        };
        Some(bex_vm_types::TypeHead::new(ptr, tag))
    }

    pub fn lookup_interface_in(
        &self,
        current_ptr: HeapPtr,
        qtn: &baml_type::TypeName,
    ) -> Option<HeapPtr> {
        let local = bex_vm_types::types::LocalName {
            namespace: qtn.namespace().clone(),
            name: qtn.name().clone(),
        };
        self.package_for_type_in(current_ptr, qtn)?
            .interfaces
            .get(&local)
            .copied()
    }

    pub fn lang_declaration(&self, item: baml_base::LangItem) -> Option<HeapPtr> {
        self.packages.lang_declaration(item)
    }

    pub fn lang_head(&self, item: baml_base::LangItem) -> Option<bex_vm_types::TypeHead> {
        self.packages.lang_head(item)
    }

    pub fn lang_object(&self, item: baml_base::LangItem) -> HeapPtr {
        self.lang_declaration(item).unwrap_or_else(|| {
            panic!("the standard library declares `{item}`, which is not loaded")
        })
    }

    pub fn lookup_type_alias_ptr_in(
        &self,
        current_ptr: HeapPtr,
        qtn: &baml_type::TypeName,
    ) -> Option<HeapPtr> {
        let local = bex_vm_types::types::LocalName {
            namespace: qtn.namespace().clone(),
            name: qtn.name().clone(),
        };
        self.package_for_type_in(current_ptr, qtn)?
            .type_aliases
            .get(&local)
            .copied()
    }

    pub fn type_alias_definition(&self, alias: HeapPtr) -> Option<&bex_vm_types::RealizedTy> {
        match self.get_object(alias) {
            Object::TypeAlias(alias) => Some(&alias.definition),
            _ => None,
        }
    }

    #[inline]
    pub unsafe fn get_object_mut(&self, ptr: HeapPtr) -> ObjectMut<'_> {
        debug_assert!(
            !self.heap.is_compile_time_ptr(ptr),
            "Cannot mutate compile-time object"
        );
        let object = unsafe { ptr.get_mut() };
        ObjectMut {
            before: ObjectMut::footprint(object),
            finalizable_before: Finalizable::of(object),
            object,
            debt: self.tlab.alloc_debt(),
            heap: &self.heap,
        }
    }

    #[inline]
    fn settle(&mut self) {
        let materialized = bex_str::take_materialized_bytes();
        if materialized != 0 {
            self.tlab.alloc_debt().grow(materialized);
        }
        if self.tlab.alloc_debt().balance().unsigned_abs()
            >= bex_heap::SETTLE_QUANTUM.unsigned_abs()
        {
            self.tlab.flush_alloc_debt();
        }
        if self.tlab.take_budget_crossed() {
            self.early_yield.poll_soon();
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn should_early_yield(&mut self) -> bool {
        self.early_yield.tick() && self.poll_for_yield()
    }

    #[cold]
    #[inline(never)]
    fn poll_for_yield(&mut self) -> bool {
        self.tlab
            .alloc_debt()
            .grow(bex_str::take_materialized_bytes());
        self.tlab.flush_alloc_debt();
        self.tlab.take_budget_crossed();
        self.early_yield.poll()
    }

    pub(crate) fn current_runtime_package(&self) -> HeapPtr {
        self.frames
            .iter()
            .rev()
            .find_map(|frame| match frame {
                Frame::Bytecode(frame) => Some(match self.get_object(frame.function) {
                    Object::Function(function) => self.runtime_package_of(function),
                    Object::GenericFunction(function) => function.runtime_package,
                    Object::Closure(closure) => match unsafe { closure.function.get() } {
                        Object::Function(function) => self.runtime_package_of(function),
                        _ => HeapPtr::null(),
                    },
                    Object::BoundMethod(method) => match unsafe { method.function.get() } {
                        Object::Function(function) => self.runtime_package_of(function),
                        _ => HeapPtr::null(),
                    },
                    _ => HeapPtr::null(),
                }),
                Frame::Native(_) => None,
            })
            .unwrap_or_else(HeapPtr::null)
    }

    #[inline]
    fn load_global_in(&self, package: HeapPtr, index: GlobalIndex) -> Value {
        if package.as_ptr().is_null() {
            return self.globals.get(self.proof(), index);
        }
        let Object::Package(package) = self.get_object(package) else {
            unreachable!("runtime owner does not point to Object::Package")
        };
        let bex_vm_types::types::Slots::Own { cells, .. } = &package.slots else {
            unreachable!("a runtime function's owner owns its cells")
        };
        cells
            .get(index.raw())
            .map(bex_vm_types::AtomicValueSlot::load)
            .expect("runtime global index was validated by dynamic link")
    }

    fn store_global_in(
        &mut self,
        package_ptr: HeapPtr,
        index: GlobalIndex,
        value: Value,
    ) -> Result<(), VmInternalError> {
        if package_ptr.as_ptr().is_null() {
            return self
                .globals
                .set(index, value, VmInternalError::StoreGlobalAfterInit);
        }
        let Object::Package(package) = self.get_object(package_ptr) else {
            unreachable!("runtime owner does not point to Object::Package")
        };
        let bex_vm_types::types::Slots::Own { cells, initialized } = &package.slots else {
            unreachable!("a runtime function's owner owns its cells")
        };
        if *initialized {
            return Err(VmInternalError::StoreGlobalAfterInit);
        }
        let slot = cells
            .get(index.raw())
            .ok_or(VmInternalError::StoreGlobalAfterInit)?;
        slot.store(value);
        Ok(())
    }

    #[inline]
    pub fn idx_to_ptr(&self, idx: ObjectIndex) -> HeapPtr {
        let package_ptr = self.current_runtime_package();
        if package_ptr.as_ptr().is_null() {
            return self.heap.compile_time_ptr(idx.into_raw());
        }
        self.package_object(package_ptr, idx)
    }

    #[inline]
    fn object_in(&self, package: HeapPtr, idx: ObjectIndex) -> HeapPtr {
        if package.is_null() {
            self.heap.compile_time_ptr(idx.into_raw())
        } else {
            self.package_object(package, idx)
        }
    }

    #[inline(never)]
    fn variant_value(
        &mut self,
        package: HeapPtr,
        enum_idx: ObjectIndex,
        variant: Value,
    ) -> Result<Value, VmError> {
        let enum_ptr = self.object_in(package, enum_idx);
        let Object::Enum(enm) = self.get_object(enum_ptr) else {
            return Err(VmInternalError::TypeError {
                expected: ObjectType::Enum.into(),
                got: ObjectType::of(self.get_object(enum_ptr)).into(),
            }
            .into());
        };
        let Some(variant_index) = variant.as_int() else {
            return Err(VmInternalError::TypeError {
                expected: bex_vm_types::types::Type::Int,
                got: self.type_of(&variant),
            }
            .into());
        };
        let variant_count = enm.variants.len();
        let Some(variant_usize) = usize::try_from(variant_index)
            .ok()
            .filter(|&index| index < variant_count)
        else {
            return Err(VmError::thrown_fresh(self.panic_to_exception_value(
                VmPanic::IndexOutOfBounds {
                    index: variant_index,
                    length: variant_count,
                },
            )));
        };
        if let Some(&shared) = enm.shared_variants.get(variant_usize) {
            return Ok(Value::object(shared));
        }
        Ok(Value::object(self.tlab.alloc(Object::Variant(Variant {
            enm: enum_ptr,
            index: variant_usize,
        }))))
    }

    pub(crate) fn package_object(&self, package_ptr: HeapPtr, idx: ObjectIndex) -> HeapPtr {
        let Object::Package(package) = self.get_object(package_ptr) else {
            unreachable!("runtime owner does not point to Object::Package")
        };
        package
            .objects
            .own()
            .and_then(|objects| objects.get(idx.raw()))
            .copied()
            .expect("runtime object index was validated by dynamic link")
    }

    pub fn generic_function_authored_ptr(
        &self,
        generic: &bex_vm_types::GenericFunction,
    ) -> Result<HeapPtr, VmInternalError> {
        let authored_value = self.load_global_in(generic.runtime_package, generic.function);
        let authored_ptr = self.as_object_ptr(authored_value, FunctionType::Callable.into())?;
        if !matches!(self.get_object(authored_ptr), Object::Function(_)) {
            return Err(VmInternalError::TypeError {
                expected: FunctionType::Callable.into(),
                got: ObjectType::of(self.get_object(authored_ptr)).into(),
            });
        }
        Ok(authored_ptr)
    }

    #[inline]
    pub(crate) fn as_object_ptr(
        &self,
        value: Value,
        object_type: ObjectType,
    ) -> Result<HeapPtr, VmInternalError> {
        let Some(ptr) = value.as_object_ptr() else {
            return Err(VmInternalError::TypeError {
                expected: object_type.into(),
                got: self.type_of(&value),
            });
        };
        Ok(ptr)
    }

    fn ensure_pop_type(&mut self) -> Result<bex_vm_types::RealizedTy, VmInternalError> {
        let value = self.stack.ensure_pop();
        let ptr = self.as_object_ptr(value, ObjectType::Type)?;
        match self.get_object(ptr) {
            Object::Type(type_value) => Ok(type_value.ty.clone()),
            other => Err(VmInternalError::TypeError {
                expected: ObjectType::Type.into(),
                got: ObjectType::of(other).into(),
            }),
        }
    }

    pub(crate) fn tuple_at_type(
        tuple_ty: bex_vm_types::RealizedTy,
        elements: Vec<Value>,
    ) -> Result<bex_vm_types::Tuple, VmInternalError> {
        let arity = elements.len();
        match tuple_ty {
            bex_vm_types::RealizedTy::Tuple(slots) if slots.len() == arity => {
                bex_vm_types::Tuple::new(slots, elements)
                    .map_err(|_| unreachable!("slot and element counts checked above"))
            }
            other => Err(VmInternalError::TupleTypeMismatch {
                arity,
                ty: other.to_string(),
            }),
        }
    }

    #[inline]
    pub fn as_string(&self, value: &Value) -> Result<&bex_vm_types::BexStr, VmInternalError> {
        let ptr = self.as_object_ptr(*value, ObjectType::String)?;
        self.get_object(ptr).as_string()
    }

    pub fn as_bigint(
        &self,
        value: &Value,
    ) -> Result<&std::sync::Arc<num_bigint::BigInt>, VmInternalError> {
        let ptr = self.as_object_ptr(*value, ObjectType::Bigint)?;
        match self.get_object(ptr) {
            Object::Bigint(arc) => Ok(arc),
            other => Err(VmInternalError::TypeError {
                expected: ObjectType::Bigint.into(),
                got: ObjectType::of(other).into(),
            }),
        }
    }

    pub fn as_uint8array(
        &self,
        value: &Value,
    ) -> Result<bex_vm_types::Uint8ArrayReadGuard<'_>, VmInternalError> {
        let ptr = self.as_object_ptr(*value, ObjectType::Uint8Array)?;
        let obj = self.get_object(ptr);
        match obj {
            Object::Uint8Array(bytes) => Ok(bytes.lock()),
            _ => Err(VmInternalError::TypeError {
                expected: ObjectType::Uint8Array.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    pub fn as_uint8array_mut(
        &mut self,
        value: &Value,
    ) -> Result<bex_vm_types::Uint8ArrayWriteGuard<'_>, VmInternalError> {
        let ptr = self.as_object_ptr(*value, ObjectType::Uint8Array)?;
        match self.get_object(ptr) {
            Object::Uint8Array(bytes) => Ok(bytes.lock_mut(self.tlab.alloc_debt())),
            other => Err(VmInternalError::TypeError {
                expected: ObjectType::Uint8Array.into(),
                got: ObjectType::of(other).into(),
            }),
        }
    }

    pub fn is_truthy(&self, value: Value) -> bool {
        if let Some(truthiness) = Self::scalar_truthiness(value) {
            return truthiness;
        }
        let Some(ptr) = value.as_object_ptr() else {
            unreachable!("scalar_truthiness covers every value that is not an object")
        };
        match self.get_object(ptr) {
            Object::String(s) => !s.is_empty(),
            Object::Array(arr) => !arr.is_empty(),
            Object::Map(map) => !map.is_empty(),
            Object::Uint8Array(bytes) => !bytes.is_empty(),
            Object::Float(f) => *f != 0.0,
            Object::Int(i) => *i != 0,
            Object::Bigint(n) => n.sign() != num_bigint::Sign::NoSign,
            _ => true,
        }
    }

    pub fn type_of(&self, value: &Value) -> Type {
        Type::of(value, |ptr| ObjectType::of(self.get_object(ptr)))
    }

    fn value_matches_type_constant(
        &self,
        frame_idx: usize,
        value: Value,
        raw_const: &ConstValue,
        resolved_const: Value,
    ) -> Result<bool, VmInternalError> {
        let frame_type_args = match &self.frames[frame_idx] {
            Frame::Bytecode(frame) => frame.type_args.as_slice(),
            Frame::Native(_) => &[],
        };
        self.value_matches_type_constant_with_type_args(
            frame_type_args,
            value,
            raw_const,
            resolved_const,
        )
    }

    fn value_matches_type_constant_with_type_args(
        &self,
        frame_type_args: &[bex_vm_types::RealizedTy],
        value: Value,
        raw_const: &ConstValue,
        resolved_const: Value,
    ) -> Result<bool, VmInternalError> {
        match raw_const {
            ConstValue::Type(template) => {
                crate::type_match::value_matches_template(self, value, template, frame_type_args)
            }
            ConstValue::Literal(literal) => Ok(self.value_is_literal(value, literal)),
            ConstValue::ClassWithTypeArgs {
                class_obj,
                type_args_templates,
            } => {
                let class_ptr = self.idx_to_ptr(*class_obj);
                match value
                    .as_object_ptr()
                    .and_then(|ptr| self.class_instance(ptr))
                {
                    Some((instance_class, class_type_args)) if instance_class == class_ptr => {
                        debug_assert_eq!(
                            type_args_templates.len(),
                            class_type_args.len(),
                            "Class should have consistent number of generic parameters",
                        );
                        if type_args_templates.len() != class_type_args.len() {
                            return Ok(false);
                        }
                        for (template, actual) in type_args_templates.iter().zip(class_type_args) {
                            if !crate::type_match::class_type_arg_matches(
                                self,
                                template,
                                frame_type_args,
                                actual.as_ty(),
                            )? {
                                return Ok(false);
                            }
                        }
                        Ok(true)
                    }
                    Some(_) | None => Ok(false),
                }
            }
            _ => {
                if let Some(expected_ptr) = resolved_const.as_object_ptr() {
                    Ok(match value.as_object_ptr() {
                        Some(val_ptr) => match self.class_instance(val_ptr) {
                            Some((class, _)) => class == expected_ptr,
                            None => matches!(
                                self.get_object(val_ptr),
                                Object::Variant(variant) if variant.enm == expected_ptr
                            ),
                        },
                        None => false,
                    })
                } else if let Some(tag) = resolved_const.as_int() {
                    if tag == baml_type::typetag::PANIC {
                        return Ok(self.is_panic(value));
                    }
                    Ok(value_type_tag(value) == tag)
                } else {
                    Ok(false)
                }
            }
        }
    }

    pub(crate) fn callable_signature(&self, value: Value) -> Option<CallableSignature> {
        match self.get_object(value.as_object_ptr()?) {
            Object::Closure(closure) => {
                match unsafe { closure.function.get() } {
                    Object::Function(f) => {
                        function_callable_signature(self, f, &closure.captured_type_args, false)
                            .ok()
                    }
                    _ => None,
                }
            }
            Object::GenericFunction(gf) => {
                let target = self.generic_function_authored_ptr(gf).ok()?;
                match self.get_object(target) {
                    Object::Function(f) => {
                        function_callable_signature(self, f, &gf.type_args, false).ok()
                    }
                    _ => None,
                }
            }
            Object::BoundMethod(bm) => {
                match unsafe { bm.function.get() } {
                    Object::Function(f) => {
                        function_callable_signature(self, f, &bm.type_args, true).ok()
                    }
                    _ => None,
                }
            }
            Object::HostClosure(hc) => Some(CallableSignature {
                name: None,
                params: (*hc.params).clone().into(),
                throws: (*hc.throws_ty).clone(),
                ret: (*hc.ret_ty).clone(),
                docstring: None,
            }),
            _ => None,
        }
    }

    #[allow(clippy::float_cmp)]
    pub(crate) fn value_is_literal(&self, value: Value, literal: &baml_type::Literal) -> bool {
        match literal {
            baml_type::Literal::Int(n) => value.as_int() == Some(*n),
            baml_type::Literal::Bool(b) => value.as_bool() == Some(*b),
            baml_type::Literal::String(s) => match value.as_object_ptr() {
                Some(ptr) => matches!(self.get_object(ptr), Object::String(v) if **v == **s),
                None => false,
            },
            baml_type::Literal::Bigint(n) => match value.as_object_ptr() {
                Some(ptr) => matches!(self.get_object(ptr), Object::Bigint(v) if **v == *n),
                None => false,
            },
            baml_type::Literal::Float(repr) => value
                .as_float()
                .is_some_and(|v| repr.parse::<f64>().is_ok_and(|expected| v == expected)),
        }
    }

    pub(crate) fn value_singleton_ty(&self, value: Value) -> Option<bex_vm_types::RealizedTy> {
        use baml_type::Freshness;
        use bex_vm_types::RealizedTy;
        let literal = |lit| RealizedTy::Literal(lit, Freshness::Regular);
        if let Some(n) = value.as_int() {
            return Some(literal(baml_type::Literal::Int(n)));
        }
        if let Some(b) = value.as_bool() {
            return Some(literal(baml_type::Literal::Bool(b)));
        }
        if let Some(ptr) = value.as_object_ptr() {
            match self.get_object(ptr) {
                Object::String(s) => {
                    return Some(literal(baml_type::Literal::String((**s).to_owned())));
                }
                Object::Bigint(n) => {
                    return Some(literal(baml_type::Literal::Bigint((**n).clone())));
                }
                Object::Variant(variant) => match self.get_object(variant.enm) {
                    Object::Enum(enm) => {
                        return Some(RealizedTy::EnumVariant(
                            bex_vm_types::TypeHead::new(variant.enm, enm.type_tag),
                            baml_type::Name::new(&enm.variants[variant.index].name),
                        ));
                    }
                    other => unreachable!(
                        "Variant.enm must point to an Enum, found {:?}",
                        ObjectType::of(other)
                    ),
                },
                _ => {}
            }
        }
        Some(self.value_concrete_ty(value)?.into())
    }

    pub(crate) fn callable_function_and_type_args(
        &self,
        value: Value,
    ) -> Option<(&Function, &[bex_vm_types::RealizedTy])> {
        match self.get_object(value.as_object_ptr()?) {
            Object::Closure(closure) => match unsafe { closure.function.get() } {
                Object::Function(function) => Some((function, &closure.captured_type_args)),
                _ => None,
            },
            Object::GenericFunction(generic) => {
                let target = self.generic_function_authored_ptr(generic).ok()?;
                match self.get_object(target) {
                    Object::Function(function) => Some((function, &generic.type_args)),
                    _ => None,
                }
            }
            Object::BoundMethod(method) => match unsafe { method.function.get() } {
                Object::Function(function) => Some((function, &method.type_args)),
                _ => None,
            },
            _ => None,
        }
    }

    fn callable_display_name(function: &Function) -> String {
        function
            .declared_name()
            .map_or_else(|| function.name(), ToString::to_string)
    }

    pub(crate) fn unspecialized_generic_callable_name(&self, value: Value) -> Option<String> {
        let (function, type_args) = self.callable_function_and_type_args(value)?;
        (type_args.len() < function.generic_param_bounds.len())
            .then(|| Self::callable_display_name(function))
    }

    pub(crate) fn generic_callable_body_needs_type_args(&self, value: Value) -> Option<String> {
        let (function, type_args) = self.callable_function_and_type_args(value)?;
        if type_args.len() >= function.generic_param_bounds.len() {
            return None;
        }
        let unrealizable = |template: &bex_vm_types::TyTemplate| {
            matches!(
                template.substitute(type_args, self),
                Err(baml_type::SubstituteError::TypeArgRefOutOfRange { .. })
            )
        };
        let needs_arguments = function.param_types.iter().any(&unrealizable)
            || unrealizable(&function.return_type)
            || unrealizable(&function.throws_type)
            || function.bytecode.constants.iter().any(
                |constant| matches!(constant, ConstValue::Type(template) if unrealizable(template)),
            );
        needs_arguments.then(|| Self::callable_display_name(function))
    }

    fn resolve_virtual_method(
        &self,
        world_anchor: Value,
        self_ty: &bex_vm_types::RealizedTy,
        iface_value: Value,
        method_name: &str,
        method_type_args: TakenTypeArgs,
    ) -> Result<(HeapPtr, Vec<bex_vm_types::RealizedTy>), VmError> {
        let (iface_head, iface_args) = {
            let iface_ptr = self.as_object_ptr(iface_value, ObjectType::Type)?;
            match self.get_object(iface_ptr) {
                Object::Type(type_value) => match &type_value.ty {
                    bex_vm_types::RealizedTy::Interface(head, args, _assoc) => {
                        (*head, args.clone())
                    }
                    other => unreachable!(
                        "virtual-method interface operand must be an Interface type, \
                         found {other:?}"
                    ),
                },
                other => unreachable!(
                    "as_object_ptr(Type) guarantees a Type object, found {:?}",
                    ObjectType::of(other)
                ),
            }
        };
        let resolver = crate::package_baml::ImplResolver::for_value(self, world_anchor);
        let implementation = resolver
            .resolve_implementation(self_ty, iface_head, &iface_args)
            .ok_or_else(|| VmInternalError::UnresolvedVirtualCall {
                method: method_name.to_string(),
            })?;
        let (callee, mut frame) = resolver.implementation_method(&implementation, method_name)?;
        frame.extend(method_type_args.tys);
        Ok((callee, frame))
    }

    pub fn value_concrete_ty(&self, value: Value) -> Option<bex_vm_types::ConcreteRealizedTy> {
        use bex_vm_types::ConcreteRealizedTy;
        if value.as_int().is_some() {
            return Some(ConcreteRealizedTy::Int);
        }
        if value.as_bool().is_some() {
            return Some(ConcreteRealizedTy::Bool);
        }
        if value.is_null() {
            return Some(ConcreteRealizedTy::Null);
        }
        if value.is_inline_float() {
            return Some(ConcreteRealizedTy::Float);
        }
        Some(match self.get_object(value.as_object_ptr()?) {
            Object::Float(_) => ConcreteRealizedTy::Float,
            Object::Int(_) => ConcreteRealizedTy::Int,
            Object::Bigint(_) => ConcreteRealizedTy::Bigint,
            Object::String(_) => ConcreteRealizedTy::String,
            Object::Uint8Array(_) => ConcreteRealizedTy::Uint8Array,
            Object::Instance => {
                let inst = self.get_instance(value.as_object_ptr()?)?;
                let class = inst.class_object();
                debug_assert_eq!(inst.type_args().len(), class.generic_param_count);
                ConcreteRealizedTy::Class(
                    bex_vm_types::TypeHead::new(inst.class(), class.type_tag),
                    inst.type_args().into(),
                )
            }
            Object::Variant(v) => match self.get_object(v.enm) {
                Object::Enum(e) => {
                    ConcreteRealizedTy::Enum(bex_vm_types::TypeHead::new(v.enm, e.type_tag))
                }
                other => unreachable!(
                    "Variant.enm must point to an Enum, found {:?}",
                    ObjectType::of(other)
                ),
            },
            Object::RustInstance(instance) => match self.get_object(instance.class) {
                Object::Class(class) => {
                    debug_assert_eq!(instance.class_type_args.len(), class.generic_param_count);
                    ConcreteRealizedTy::Class(
                        bex_vm_types::TypeHead::new(instance.class, class.type_tag),
                        Box::from(instance.class_type_args.as_slice()),
                    )
                }
                other => unreachable!(
                    "RustInstance.class must point to a Class, found {:?}",
                    ObjectType::of(other)
                ),
            },
            Object::Type(_) => ConcreteRealizedTy::Type,
            Object::Array(arr) => ConcreteRealizedTy::List(Box::new((*arr.element_ty).clone())),
            Object::Map(map) => ConcreteRealizedTy::Map {
                key: Box::new((*map.key_ty).clone()),
                value: Box::new((*map.value_ty).clone()),
            },
            Object::Tuple(tuple) => ConcreteRealizedTy::Tuple(tuple.element_tys.clone()),
            Object::Cell(cell) => return self.value_concrete_ty(cell.load()),

            Object::Closure(closure) => {
                match unsafe { closure.function.get() } {
                    Object::Function(f) => {
                        function_object_ty(self, f, &closure.captured_type_args, false).ok()?
                    }
                    _ => return None,
                }
            }
            Object::GenericFunction(gf) => {
                let target = self.generic_function_authored_ptr(gf).ok()?;
                match self.get_object(target) {
                    Object::Function(f) => {
                        function_object_ty(self, f, &gf.type_args, false).ok()?
                    }
                    _ => return None,
                }
            }
            Object::HostClosure(hc) => ConcreteRealizedTy::Function {
                params: (*hc.params).clone().into(),
                ret: Box::new((*hc.ret_ty).clone()),
                throws: Box::new((*hc.throws_ty).clone()),
            },
            Object::BoundMethod(bm) => {
                match unsafe { bm.function.get() } {
                    Object::Function(f) => function_object_ty(self, f, &bm.type_args, true).ok()?,
                    _ => return None,
                }
            }

            Object::Function(_)
            | Object::Package(_)
            | Object::Class(_)
            | Object::Enum(_)
            | Object::TypeAlias(_)
            | Object::Interface(_)
            | Object::ImplRule(_) => return None,

            Object::Future(fut) => ConcreteRealizedTy::Future(
                Box::new(fut.returns().clone()),
                Box::new(fut.throws().clone()),
            ),

            Object::Tombstone => Object::tombstone_reached(),

            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => return None,
        })
    }

    fn virtual_receiver_query<'a>(
        &'a self,
        value: Value,
        scratch: &'a mut Option<bex_vm_types::RealizedTy>,
    ) -> Option<VirtualReceiverQuery<'a>> {
        if let Some(ptr) = value.as_object_ptr()
            && let Some(instance) = self.get_instance(ptr)
            && self.heap.is_compile_time_ptr(instance.class())
        {
            return Some(VirtualReceiverQuery::Class {
                type_tag: instance.class_object().type_tag.as_i64(),
                type_args: instance.type_args(),
            });
        }
        *scratch = self
            .value_concrete_ty(value)
            .map(bex_vm_types::RealizedTy::from);
        let scratch: &'a Option<bex_vm_types::RealizedTy> = scratch;
        scratch.as_ref().map(VirtualReceiverQuery::Other)
    }

    fn virtual_site_query<'a>(
        &'a self,
        caller: Option<usize>,
        receiver: Value,
        iface_ptr: HeapPtr,
        scratch: &'a mut Option<bex_vm_types::RealizedTy>,
    ) -> Option<VirtualSiteQuery<'a>> {
        let caller_function_addr = caller?;
        let (interface_head, interface_args) = self.interface_operand_parts(iface_ptr);
        Some(VirtualSiteQuery {
            caller_function_addr,
            call_pc: self.cur_pc,
            receiver: self.virtual_receiver_query(receiver, scratch)?,
            interface_head,
            interface_args,
        })
    }

    fn interface_operand_parts(
        &self,
        iface_ptr: HeapPtr,
    ) -> (bex_vm_types::TypeHead, &[bex_vm_types::RealizedTy]) {
        match self.get_object(iface_ptr) {
            Object::Type(type_value) => match &type_value.ty {
                bex_vm_types::RealizedTy::Interface(head, args, _assoc) => (*head, args),
                other => unreachable!(
                    "virtual operation interface operand must be an Interface type, found {other:?}"
                ),
            },
            other => unreachable!(
                "as_object_ptr(Type) guarantees a Type object, found {:?}",
                ObjectType::of(other)
            ),
        }
    }

    #[inline]
    fn static_cache_identity(
        &self,
        function: &Function,
        runtime_package: HeapPtr,
        frame_idx: usize,
    ) -> Option<usize> {
        if runtime_package.is_null() {
            Some(std::ptr::from_ref(function) as usize)
        } else {
            self.runtime_cache_function_addr(self.frames[frame_idx].function())
        }
    }

    #[inline(never)]
    fn runtime_cache_function_addr(&self, callable: HeapPtr) -> Option<usize> {
        let function_object = match self.get_object(callable) {
            Object::Function(_) => callable,
            Object::Closure(closure) => closure.function,
            Object::BoundMethod(method) => method.function,
            Object::GenericFunction(function) => {
                self.generic_function_authored_ptr(function).ok()?
            }
            _ => return None,
        };
        matches!(self.get_object(function_object), Object::Function(_))
            .then_some(function_object.as_ptr() as usize | 1)
    }

    #[inline]
    fn cached_load_type(
        &self,
        identity: usize,
        constant: usize,
        frame_idx: usize,
    ) -> Option<HeapPtr> {
        match self.static_load_type_cache.get(&(identity, constant))? {
            LoadTypeSite::Realized(ty) => Some(ty.ptr()),
            LoadTypeSite::Generic(bindings) => {
                let Frame::Bytecode(frame) = &self.frames[frame_idx] else {
                    return None;
                };
                bindings
                    .iter()
                    .find(|(args, _)| args[..] == frame.type_args[..])
                    .map(|(_, ty)| ty.ptr())
            }
            LoadTypeSite::Projection => None,
        }
    }

    #[inline(never)]
    fn load_type_uncached(
        &mut self,
        function: &'static Function,
        identity: Option<usize>,
        constant: usize,
        frame_idx: usize,
    ) -> Result<Value, VmError> {
        let ConstValue::Type(template) = &function.bytecode.constants[constant] else {
            return Err(VmInternalError::UnexpectedConstantKind.into());
        };
        let realized = <&bex_vm_types::RealizedTy>::try_from(template).ok();
        let ty = match realized {
            Some(realized) => realized.clone(),
            None => {
                let frame_type_args: &[bex_vm_types::RealizedTy] = match &self.frames[frame_idx] {
                    Frame::Bytecode(frame) => &frame.type_args,
                    Frame::Native(_) => &[],
                };
                template.substitute(frame_type_args, self).map_err(|e| {
                    VmInternalError::TypeSubstitution {
                        message: e.to_string(),
                    }
                })?
            }
        };
        let ptr = self.tlab.alloc_type(TypeValue::new(ty));
        let Some(identity) = identity else {
            return Ok(Value::object(ptr));
        };
        let key = (identity, constant);
        if realized.is_some() {
            self.static_load_type_cache
                .insert(key, LoadTypeSite::Realized(Weak::new(ptr)));
        } else if template.has_projection() {
            self.static_load_type_cache
                .insert(key, LoadTypeSite::Projection);
        } else {
            let args: Box<[bex_vm_types::RealizedTy]> = match &self.frames[frame_idx] {
                Frame::Bytecode(frame) => frame.type_args.as_slice().into(),
                Frame::Native(_) => Box::default(),
            };
            let site = self
                .static_load_type_cache
                .entry(key)
                .or_insert_with(|| LoadTypeSite::Generic(SmallVec::new()));
            match site {
                LoadTypeSite::Generic(bindings) => {
                    if bindings.len() >= LOAD_TYPE_SITE_BINDINGS {
                        bindings.remove(0);
                    }
                    bindings.push((args, Weak::new(ptr)));
                }
                LoadTypeSite::Realized(_) | LoadTypeSite::Projection => {
                    unreachable!("a constant's template does not change kind")
                }
            }
        }
        Ok(Value::object(ptr))
    }

    pub(crate) fn runtime_owner(&self, owner: HeapPtr) -> Option<HeapPtr> {
        (!owner.is_null() && !self.heap.is_compile_time_ptr(owner)).then_some(owner)
    }

    #[inline]
    pub(crate) fn runtime_package_of(&self, function: &Function) -> HeapPtr {
        self.runtime_owner(function.owner)
            .unwrap_or_else(HeapPtr::null)
    }

    pub(crate) fn hotswap_enabled(&self) -> bool {
        self.hotswap_enabled
    }

    #[inline]
    fn hotswap_redirects(&self, callee: &Function) -> bool {
        self.hotswap_enabled
            && (callee.hotswap_redirect.get().is_some() || self.hotswap_prepared.is_some())
    }

    fn hotswap_entry(&self, callee: HeapPtr) -> HeapPtr {
        let function_ptr = match self.get_object(callee) {
            Object::BoundMethod(method) => method.function,
            Object::Closure(closure) => closure.function,
            Object::GenericFunction(generic) => self
                .generic_function_authored_ptr(generic)
                .unwrap_or(callee),
            _ => callee,
        };
        let Object::Function(function) = self.get_object(function_ptr) else {
            return callee;
        };
        let installed = function.hotswap_redirect.get();
        let installed = match &self.hotswap_prepared {
            Some(prepared) => prepared.preview(function_ptr, installed),
            None => installed,
        };
        installed.unwrap_or(callee)
    }

    pub(crate) fn value_runtime_package(&self, value: Value) -> HeapPtr {
        let Some(ptr) = value.as_object_ptr() else {
            return HeapPtr::null();
        };
        let owner = match self.get_object(ptr) {
            Object::Instance => self
                .get_instance(ptr)
                .and_then(|instance| instance.class_object().owner.package()),
            Object::RustInstance(instance) => match self.get_object(instance.class) {
                Object::Class(class) => class.owner.package(),
                _ => None,
            },
            Object::Variant(variant) => match self.get_object(variant.enm) {
                Object::Enum(enm) => enm.owner.package(),
                _ => None,
            },
            Object::Type(value) => match &value.ty {
                bex_vm_types::RealizedTy::Class(head, ..)
                | bex_vm_types::RealizedTy::Enum(head, ..)
                | bex_vm_types::RealizedTy::Interface(head, ..)
                | bex_vm_types::RealizedTy::TypeAlias(head, ..)
                    if head.is_resolved() =>
                {
                    match self.get_object(head.ptr()) {
                        Object::Class(class) => class.owner.package(),
                        Object::Enum(enm) => enm.owner.package(),
                        Object::Interface(interface) => Some(interface.owner),
                        Object::TypeAlias(alias) => Some(alias.owner),
                        _ => None,
                    }
                }
                _ => None,
            },
            Object::Function(function) => Some(self.runtime_package_of(function)),
            Object::GenericFunction(function) => Some(function.runtime_package),
            Object::Closure(closure) => match unsafe { closure.function.get() } {
                Object::Function(function) => Some(self.runtime_package_of(function)),
                _ => None,
            },
            Object::BoundMethod(method) => match unsafe { method.function.get() } {
                Object::Function(function) => Some(self.runtime_package_of(function)),
                _ => None,
            },
            Object::Cell(cell) => return self.value_runtime_package(cell.load()),
            _ => None,
        };
        owner
            .and_then(|owner| self.runtime_owner(owner))
            .unwrap_or_else(HeapPtr::null)
    }

    #[inline]
    pub fn as_array(
        &self,
        value: &Value,
    ) -> Result<bex_vm_types::ArrayReadGuard<'_>, VmInternalError> {
        unsafe { self.as_array_in::<false>(*value) }
    }

    #[inline]
    pub fn as_array_mut(
        &mut self,
        value: &Value,
    ) -> Result<bex_vm_types::ArrayWriteGuard<'_>, VmInternalError> {
        unsafe { self.as_array_mut_in::<false>(*value) }
    }

    #[inline]
    pub unsafe fn as_array_local(
        &self,
        value: &Value,
    ) -> Result<bex_vm_types::ArrayReadGuard<'_>, VmInternalError> {
        unsafe { self.as_array_in::<true>(*value) }
    }

    #[inline]
    pub unsafe fn as_array_mut_local(
        &mut self,
        value: &Value,
    ) -> Result<bex_vm_types::ArrayWriteGuard<'_>, VmInternalError> {
        unsafe { self.as_array_mut_in::<true>(*value) }
    }

    #[inline]
    pub fn as_map(&self, value: &Value) -> Result<bex_vm_types::MapReadGuard<'_>, VmInternalError> {
        unsafe { self.as_map_in::<false>(*value) }
    }

    pub fn as_string_map(
        &self,
        value: &Value,
    ) -> Result<IndexMap<bex_vm_types::BexStr, Value>, VmInternalError> {
        self.as_map(value)?
            .iter()
            .map(|(key, value)| Ok((self.as_string(key)?.clone(), *value)))
            .collect()
    }

    #[inline]
    pub fn as_map_mut(
        &mut self,
        value: &Value,
    ) -> Result<bex_vm_types::MapWriteGuard<'_>, VmInternalError> {
        unsafe { self.as_map_mut_in::<false>(*value) }
    }

    #[inline]
    pub unsafe fn as_map_local(
        &self,
        value: &Value,
    ) -> Result<bex_vm_types::MapReadGuard<'_>, VmInternalError> {
        unsafe { self.as_map_in::<true>(*value) }
    }

    #[inline]
    pub unsafe fn as_map_mut_local(
        &mut self,
        value: &Value,
    ) -> Result<bex_vm_types::MapWriteGuard<'_>, VmInternalError> {
        unsafe { self.as_map_mut_in::<true>(*value) }
    }

    #[inline]
    unsafe fn as_array_in<const THREAD_LOCAL: bool>(
        &self,
        value: Value,
    ) -> Result<bex_vm_types::ArrayReadGuard<'_>, VmInternalError> {
        let ptr = self.as_object_ptr(value, ObjectType::Array)?;
        match self.get_object(ptr) {
            Object::Array(container) => Ok(if THREAD_LOCAL {
                unsafe { container.lock_thread_local() }
            } else {
                container.lock()
            }),
            obj => Err(VmInternalError::TypeError {
                expected: ObjectType::Array.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    #[inline]
    unsafe fn as_array_mut_in<const THREAD_LOCAL: bool>(
        &mut self,
        value: Value,
    ) -> Result<bex_vm_types::ArrayWriteGuard<'_>, VmInternalError> {
        let ptr = self.as_object_ptr(value, ObjectType::Array)?;
        match self.get_object(ptr) {
            Object::Array(container) => Ok(if THREAD_LOCAL {
                unsafe { container.lock_mut_thread_local(self.tlab.alloc_debt()) }
            } else {
                container.lock_mut(self.tlab.alloc_debt())
            }),
            obj => Err(VmInternalError::TypeError {
                expected: ObjectType::Array.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    #[inline]
    unsafe fn as_map_in<const THREAD_LOCAL: bool>(
        &self,
        value: Value,
    ) -> Result<bex_vm_types::MapReadGuard<'_>, VmInternalError> {
        let ptr = self.as_object_ptr(value, ObjectType::Map)?;
        match self.get_object(ptr) {
            Object::Map(container) => Ok(if THREAD_LOCAL {
                unsafe { container.lock_thread_local() }
            } else {
                container.lock()
            }),
            obj => Err(VmInternalError::TypeError {
                expected: ObjectType::Map.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    #[inline]
    unsafe fn as_map_mut_in<const THREAD_LOCAL: bool>(
        &mut self,
        value: Value,
    ) -> Result<bex_vm_types::MapWriteGuard<'_>, VmInternalError> {
        let ptr = self.as_object_ptr(value, ObjectType::Map)?;
        match self.get_object(ptr) {
            Object::Map(container) => Ok(if THREAD_LOCAL {
                unsafe { container.lock_mut_thread_local(self.tlab.alloc_debt()) }
            } else {
                container.lock_mut(self.tlab.alloc_debt())
            }),
            obj => Err(VmInternalError::TypeError {
                expected: ObjectType::Map.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    #[allow(dead_code)]
    pub fn as_value_mut(&mut self, value: &Value) -> Result<&mut Value, VmInternalError> {
        let Some(ptr) = value.as_object_ptr() else {
            return Err(VmInternalError::InvalidObjectRef(0));
        };
        Err(VmInternalError::InvalidObjectRef(ptr.as_ptr() as usize))
    }

    pub fn from_program(
        program: bex_vm_types::Program,
        #[cfg(not(target_arch = "wasm32"))] park_requested: Arc<AtomicBool>,
    ) -> Result<Self, VmInternalError> {
        let bytecode = convert_program_for_load(program, true)?;

        let mut compile_time_objects: Vec<Object> = bytecode.objects.into_iter().collect();

        let boxed_constants = bex_vm_types::types::box_compile_time_constants(
            &mut compile_time_objects,
            &bytecode.globals,
        );
        prepare_compact_code(&mut compile_time_objects, &bytecode.globals)?;

        let (heap, package_index) = crate::package_load::build_heap_with_packages(
            compile_time_objects,
            &bytecode.packages,
            bytecode.root,
            bex_heap::gc_policy::GcSettings::default(),
        );

        let globals_vec: Vec<Value> = bytecode
            .globals
            .into_iter()
            .map(|cv| match boxed_constants.index_of(&cv) {
                Some(idx) => Value::object(heap.compile_time_ptr(idx)),
                None => cv.to_value(|idx| heap.compile_time_ptr(idx.into_raw())),
            })
            .collect();
        let globals = VmGlobals::Owned(bex_vm_types::GlobalPool::from_vec(globals_vec));

        let StdlibTables {
            error_class_ptrs,
            panic_class_ptrs,
            heads: stdlib_heads,
        } = StdlibTables::resolve(&package_index)?;
        Ok(Self::new(
            heap,
            globals,
            #[cfg(not(target_arch = "wasm32"))]
            park_requested,
            Arc::from(Vec::<String>::new()),
            Arc::new(package_index),
            Arc::new(crate::package_load::DynDispatchTables::default()),
            error_class_ptrs,
            panic_class_ptrs,
            stdlib_heads,
            Arc::default(),
            NonZeroU64::MIN,
            Some(TelemetryState::new_root(
                Arc::new(crate::telemetry::TelemetryPolicies::new()),
                btel_clock::ClockRuntime::new(btel_clock::ClockMode::Monotonic).start_run(),
                #[cfg(not(target_arch = "wasm32"))]
                btel_processor::TelemetryRuntime::new().map_err(|error| {
                    VmInternalError::BridgeFailure {
                        message: format!("telemetry processor startup: {error}"),
                    }
                })?,
            )),
            btel_types::new_recording_id(),
        ))
    }

    pub fn set_entry_point(&mut self, function: HeapPtr, args: &[Value]) {
        if let Object::BoundMethod(bound) = self.get_object(function) {
            let inner = bound.function;
            let type_args = bound.type_args.to_vec();
            let args: Vec<Value> = std::iter::once(bound.receiver)
                .chain(args.iter().copied())
                .collect();
            self.set_entry_point_positional(inner, &args, type_args);
            return;
        }
        let positional = match self.get_object(function) {
            Object::Function(_) => vec![],
            Object::Closure(closure) => closure.captured_type_args.to_vec(),
            Object::GenericFunction(gf) => gf.type_args.to_vec(),
            Object::HostClosure(_) => vec![],
            other => panic!("expect callable as entry point, got {other:?}"),
        };
        self.set_entry_point_positional(function, args, positional);
    }

    fn set_entry_point_positional(
        &mut self,
        function: HeapPtr,
        args: &[Value],
        positional: Vec<bex_vm_types::RealizedTy>,
    ) {
        let param_names = self.entry_point_generic_param_names(function);
        let type_args: IndexMap<String, bex_vm_types::RealizedTy> = positional
            .into_iter()
            .enumerate()
            .map(|(i, ty)| {
                (
                    param_names.get(i).cloned().unwrap_or_else(|| i.to_string()),
                    ty,
                )
            })
            .collect();
        self.set_entry_point_with_type_args(function, args, type_args);
    }

    pub fn set_entry_point_with_type_args(
        &mut self,
        function: HeapPtr,
        args: &[Value],
        type_args: IndexMap<String, bex_vm_types::RealizedTy>,
    ) {
        let carried_type_args = match self.get_object(function) {
            Object::GenericFunction(generic) if self.hotswap_enabled => {
                Some(generic.type_args.to_vec())
            }
            _ => None,
        };
        let function = if self.hotswap_enabled {
            self.hotswap_entry(function)
        } else {
            function
        };
        #[cfg(not(target_arch = "wasm32"))]
        self.stop_disabled_telemetry();
        #[cfg(not(target_arch = "wasm32"))]
        let _telemetry_scope = self.telemetry.as_ref().map(TelemetryState::execution_scope);
        debug_assert!(
            matches!(
                self.get_object(function),
                Object::Function(_)
                    | Object::Closure(_)
                    | Object::GenericFunction(_)
                    | Object::HostClosure(_)
            ),
            "expect callable as entry point, got {:?}",
            self.get_object(function)
        );

        if let Err(panic) = self.frames.reserve_one() {
            self.pending_entry_frame_panic = Some(panic);
            return;
        }
        self.pending_entry_frame_panic = None;

        let args = self
            .lay_over_callee_slots(function, args.to_vec())
            .unwrap_or_else(|error| {
                unreachable!("an entry point is started with arguments that fit it: {error}")
            });
        let args = args.as_slice();

        if self.frames.is_empty() {
            self.name_root_thread(function);
            if let Some(telemetry) = &mut self.telemetry {
                telemetry.set_context(self.root_context.clone());
                telemetry.start_thread();
                telemetry.clear_error_book();
            }
            self.context_transfers.clear();
        }

        let param_names = self.entry_point_generic_param_names(function);
        let type_args = lower_named_type_args(&param_names, type_args);

        if matches!(self.get_object(function), Object::HostClosure(_)) {
            debug_assert!(type_args.is_empty(), "host closures have no type arguments");
            if let Some(patch) = self.entry_trace_context.take() {
                self.root_context = self.root_context.with_patch(&patch);
                if let Some(state) = &mut self.telemetry {
                    state.set_context(self.root_context.clone());
                }
            }
            if let Err(panic) = self.push_host_closure_trampoline_frame(function, args) {
                self.pending_entry_frame_panic = Some(panic);
            }
            return;
        }

        let mut dispatch_ptr = function;
        let mut effective_type_args = type_args;
        let callable_kind = match self.get_object(function) {
            Object::Function(f) => f.kind,
            Object::Closure(closure) => {
                let func_obj = unsafe { closure.function.get() };
                match func_obj {
                    Object::Function(f) => f.kind,
                    other => unreachable!("expect closure function, got {other:?}"),
                }
            }
            Object::GenericFunction(gf) => {
                effective_type_args = gf.type_args.to_vec();
                dispatch_ptr = self
                    .generic_function_authored_ptr(gf)
                    .expect("generic function global resolves to a function");
                match unsafe { dispatch_ptr.get() } {
                    Object::Function(f) => f.kind,
                    other => unreachable!("expect generic function inner, got {other:?}"),
                }
            }
            other => unreachable!("expect function or closure as entry point, got {other:?}"),
        };
        if let Some(carried) = carried_type_args {
            effective_type_args = carried;
        }

        let hooked_entry = self
            .get_object(dispatch_ptr)
            .as_callable()
            .is_ok_and(|callee| {
                callee
                    .bytecode
                    .compact
                    .as_ref()
                    .is_some_and(|code| code.trace_hook_finish_pc.is_some())
            });
        let passthrough_entry = self
            .get_object(dispatch_ptr)
            .as_callable()
            .is_ok_and(|callee| callee.trace_passthrough);
        if !hooked_entry && !passthrough_entry {
            self.entry_reservation = None;
        }
        if !hooked_entry && passthrough_entry {
            let trace = CallTrace {
                telemetry: self.entry_trace.take().unwrap_or_default(),
                context: self.entry_trace_context.clone(),
                reservation: self.entry_reservation.take(),
            };
            self.hold_trace(self.frames.len(), trace);
        }
        if !hooked_entry && let Some(patch) = self.entry_trace_context.take() {
            self.root_context = self.root_context.with_patch(&patch);
            if let Some(state) = &mut self.telemetry {
                state.set_context(self.root_context.clone());
            }
        }
        match callable_kind {
            FunctionKind::Bytecode => {
                let callee = self
                    .frame_function_for(dispatch_ptr)
                    .expect("entry point must be a valid function frame");
                let locals = callee.real_local_count;
                let reserve = args
                    .len()
                    .checked_add(callee.frame_reserve())
                    .ok_or(VmPanic::StackOverflow)
                    .and_then(|additional| self.stack.try_reserve(additional));
                if let Err(panic) = reserve {
                    self.pending_entry_frame_panic = Some(panic);
                    return;
                }
                let hooked = hooked_entry;
                if hooked {
                    self.pending_trace_hooks.push(PendingTraceHook {
                        frame: self.frames.len(),
                        caller: None,
                        caller_pc: 0,
                        trace: self.entry_trace.take().map(|telemetry| CallTrace {
                            telemetry,
                            context: self.entry_trace_context.take(),
                            reservation: self.entry_reservation.take(),
                        }),
                        evaluating: false,
                    });
                }
                let frame_telemetry = if !hooked && self.telemetry.is_some() {
                    let (function_ref, function_identity) = match unsafe { dispatch_ptr.get() } {
                        Object::Function(function) => (function.as_ref(), dispatch_ptr),
                        Object::Closure(closure) => match unsafe { closure.function.get() } {
                            Object::Function(function) => (function.as_ref(), closure.function),
                            other => {
                                unreachable!(
                                    "closure entry must reference a function, got {other:?}"
                                )
                            }
                        },
                        other => unreachable!("bytecode entry must be callable, got {other:?}"),
                    };
                    self.telemetry.as_mut().and_then(|telemetry| unsafe {
                        telemetry.enter_bytecode_with_trace(
                            function_ref,
                            function_identity,
                            None,
                            0,
                            false,
                            args,
                            self.entry_trace.take(),
                            CallTypeArgs {
                                carried: &effective_type_args,
                                passed: &[],
                            },
                            |caller, callee, late| {
                                Self::register_call_path_functions(&self.heap, caller, callee, late)
                            },
                        )
                    })
                } else {
                    None
                };
                self.pending_call_type_args.clone_from(&effective_type_args);
                self.stack
                    .try_extend(args.iter().copied())
                    .expect("entry values were reserved");
                let room = callee
                    .bytecode
                    .compact
                    .as_ref()
                    .and_then(|code| {
                        Self::frame_room_within(self.stack.capacity(), self.stack.len(), code)
                    })
                    .expect("the entry frame's room was reserved");
                self.frames.push_reserved(Frame::Bytecode(BytecodeFrame {
                    function: dispatch_ptr,
                    instruction_ptr: 0,
                    locals_offset: StackIndex::from_raw(0),
                    type_args: effective_type_args.into(),
                    faulting_pc: 0,
                    telemetry: frame_telemetry,
                    context: self.root_context.clone(),
                    room,
                }));

                self.stack
                    .try_resize(self.stack.len() + locals, Value::NULL)
                    .expect("entry locals were reserved");
            }
            FunctionKind::Native(..) | FunctionKind::SysOp(_) => {
                if let Err(panic) = self.push_trampoline_frame(
                    dispatch_ptr,
                    args,
                    effective_type_args,
                    callable_kind,
                ) {
                    self.pending_entry_frame_panic = Some(panic);
                }
            }
            FunctionKind::NativeUnresolved => {
                unreachable!("entry point kind is not directly invokable: {callable_kind:?}");
            }
        }
    }

    fn entry_point_generic_param_names(&self, function: HeapPtr) -> Vec<String> {
        let display_type_params = match self.get_object(function) {
            Object::Function(f) => Some(&f.display_type_params),
            Object::Closure(closure) => match unsafe { closure.function.get() } {
                Object::Function(f) => Some(&f.display_type_params),
                _ => None,
            },
            Object::GenericFunction(gf) => {
                let target = self.generic_function_authored_ptr(gf).ok();
                match target.map(|p| unsafe { p.get() }) {
                    Some(Object::Function(f)) => Some(&f.display_type_params),
                    _ => None,
                }
            }
            _ => None,
        };
        display_type_params
            .map(|params| {
                params
                    .iter()
                    .map(|p| p.split_whitespace().next().unwrap_or(p).to_string())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn global_index_for_function_ptr(&self, function: HeapPtr) -> Option<GlobalIndex> {
        self.globals
            .as_slice(self.proof())
            .iter()
            .position(|value| value.as_object_ptr() == Some(function))
            .map(GlobalIndex::from_raw)
    }

    fn push_trampoline_frame(
        &mut self,
        function: HeapPtr,
        args: &[Value],
        type_args: Vec<bex_vm_types::RealizedTy>,
        callable_kind: FunctionKind,
    ) -> Result<(), VmPanic> {
        let additional = args
            .len()
            .checked_add(type_args.len())
            .ok_or(VmPanic::StackOverflow)?;
        self.stack.try_reserve(additional)?;
        let callee_global = self
            .global_index_for_function_ptr(function)
            .expect("entry point must be present in globals");
        let ntypeargs = u16::try_from(type_args.len()).expect("entry type args fit in u16");

        let (callee_name, return_type, throws_type) = match self.get_object(function) {
            Object::Function(f) => (f.name(), f.return_type.clone(), f.throws_type.clone()),
            other => unreachable!("expect function as entry point, got {other:?}"),
        };

        self.pending_call_type_args.clear();
        match callable_kind {
            FunctionKind::Native(..) => {
                for ty in type_args {
                    let ty_ptr = self.alloc_type(bex_vm_types::types::TypeValue::new(ty));
                    self.stack.try_push(Value::object(ty_ptr))?;
                }
                self.stack.try_extend(args.iter().copied())?;
            }
            FunctionKind::SysOp(_) => {
                self.stack.try_extend(args.iter().copied())?;
            }
            FunctionKind::Bytecode | FunctionKind::NativeUnresolved => {
                unreachable!("trampoline frame requires Native or SysOp")
            }
        }

        let instructions = match callable_kind {
            FunctionKind::Native(..) => vec![
                Instruction::Call {
                    callee: callee_global,
                    ntypeargs,
                },
                Instruction::Return,
            ],
            FunctionKind::SysOp(_) => vec![Instruction::SysOp(callee_global), Instruction::Return],
            FunctionKind::Bytecode | FunctionKind::NativeUnresolved => {
                unreachable!("trampoline frame requires Native or SysOp")
            }
        };
        let mut bytecode = bytecode::Bytecode {
            instructions,
            ..bytecode::Bytecode::default()
        };
        let pushed_type_args = if matches!(callable_kind, FunctionKind::Native(..)) {
            usize::from(ntypeargs)
        } else {
            0
        };
        let arity = |_: GlobalIndex| Some(args.len());
        let ctx = bex_vm_types::stack_effect::StackContext {
            entry_depth: args.len() + pushed_type_args,
            global_arity: &arity,
            indirect_args: None,
        };
        let compact = bytecode
            .lower_verified(&ctx, 0)
            .expect("a trampoline's call takes the values it is entered with");
        self.stack
            .try_reserve(compact.frame_slots.saturating_sub(ctx.entry_depth))?;
        let room = Self::frame_room_within(
            self.stack.capacity(),
            self.stack.len() - ctx.entry_depth,
            &compact,
        )
        .ok_or(VmPanic::StackOverflow)?;
        bytecode.compact = Some(compact);

        let display_return_type = return_type.to_string();
        let entry_function = Function {
            identity: bex_vm_types::types::FunctionIdentity::Entry(callee_name.into_boxed_str()),
            source_file: String::new(),
            docstring: None,
            arity: 0,
            real_local_count: 0,
            bytecode,
            kind: FunctionKind::Bytecode,
            telemetry_function_id: None,
            telemetry_registration: bex_vm_types::FunctionRegistration::default(),
            telemetry_policy_id: btel_types::TelemetryPolicyId::none(),
            hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
            local_names: Vec::new(),
            debug_locals: Vec::new(),
            span: baml_type::Span::fake(),
            return_type,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type,
            throws_type,
            origin: FunctionOrigin::Internal,
            native_key: None,
            body_meta: None,
            trace_passthrough: false,
            owner: HeapPtr::null(),
        };
        let explicit_trace = self.entry_trace.is_some();
        let entry_ptr = if explicit_trace {
            self.tlab
                .alloc_function(Box::new(entry_function))
                .expect("entry telemetry function identity")
        } else {
            self.tlab.alloc(Object::Function(Box::new(entry_function)))
        };
        let frame_telemetry = self.entry_trace.take().and_then(|trace| {
            let Object::Function(function) = (unsafe { entry_ptr.get() }) else {
                unreachable!()
            };
            self.telemetry.as_mut().and_then(|telemetry| unsafe {
                telemetry.enter_bytecode_with_trace(
                    function,
                    entry_ptr,
                    None,
                    0,
                    false,
                    args,
                    Some(trace),
                    CallTypeArgs::default(),
                    |caller, callee, late| {
                        Self::register_call_path_functions(&self.heap, caller, callee, late)
                    },
                )
            })
        });

        self.frames.push_reserved(Frame::Bytecode(BytecodeFrame {
            function: entry_ptr,
            instruction_ptr: 0,
            locals_offset: StackIndex::from_raw(0),
            type_args: FrameTypeArgs::default(),
            faulting_pc: 0,
            telemetry: frame_telemetry,
            context: self.root_context.clone(),
            room,
        }));
        Ok(())
    }

    fn push_host_closure_trampoline_frame(
        &mut self,
        closure: HeapPtr,
        args: &[Value],
    ) -> Result<(), VmPanic> {
        self.stack
            .try_reserve(args.len().checked_add(1).ok_or(VmPanic::StackOverflow)?)?;
        let (arity, return_type, throws_type) = match self.get_object(closure) {
            Object::HostClosure(hc) => {
                (
                    hc.arity,
                    bex_vm_types::TyTemplate::from((*hc.ret_ty).clone()),
                    bex_vm_types::TyTemplate::from((*hc.throws_ty).clone()),
                )
            }
            other => unreachable!("expect host closure as entry point, got {other:?}"),
        };
        debug_assert_eq!(
            args.len(),
            arity,
            "host closure entry point received the wrong number of arguments"
        );

        self.pending_call_type_args.clear();
        self.stack.try_extend(args.iter().copied())?;
        self.stack.try_push(Value::object(closure))?;

        let mut bytecode = bytecode::Bytecode {
            instructions: vec![Instruction::CallIndirect, Instruction::Return],
            ..bytecode::Bytecode::default()
        };
        let no_globals = |_: GlobalIndex| None;
        let ctx = bex_vm_types::stack_effect::StackContext {
            entry_depth: args.len() + 1,
            global_arity: &no_globals,
            indirect_args: Some(args.len()),
        };
        let compact = bytecode
            .lower_verified(&ctx, 0)
            .expect("a trampoline's call takes the values it is entered with");
        self.stack
            .try_reserve(compact.frame_slots.saturating_sub(ctx.entry_depth))?;
        let room = Self::frame_room_within(
            self.stack.capacity(),
            self.stack.len() - ctx.entry_depth,
            &compact,
        )
        .ok_or(VmPanic::StackOverflow)?;
        bytecode.compact = Some(compact);

        let display_return_type = return_type.to_string();
        let entry_function = Function {
            identity: bex_vm_types::types::FunctionIdentity::Entry("<host-callable>".into()),
            source_file: String::new(),
            docstring: None,
            arity: 0,
            real_local_count: 0,
            bytecode,
            kind: FunctionKind::Bytecode,
            telemetry_function_id: None,
            telemetry_registration: bex_vm_types::FunctionRegistration::default(),
            telemetry_policy_id: btel_types::TelemetryPolicyId::none(),
            hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
            local_names: Vec::new(),
            debug_locals: Vec::new(),
            span: baml_type::Span::fake(),
            return_type,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type,
            throws_type,
            origin: FunctionOrigin::Internal,
            native_key: None,
            body_meta: None,
            trace_passthrough: false,
            owner: HeapPtr::null(),
        };
        let explicit_trace = self.entry_trace.is_some();
        let entry_ptr = if explicit_trace {
            self.tlab
                .alloc_function(Box::new(entry_function))
                .expect("entry telemetry function identity")
        } else {
            self.tlab.alloc(Object::Function(Box::new(entry_function)))
        };
        let frame_telemetry = self.entry_trace.take().and_then(|trace| {
            let Object::Function(function) = (unsafe { entry_ptr.get() }) else {
                unreachable!()
            };
            self.telemetry.as_mut().and_then(|telemetry| unsafe {
                telemetry.enter_bytecode_with_trace(
                    function,
                    entry_ptr,
                    None,
                    0,
                    false,
                    args,
                    Some(trace),
                    CallTypeArgs::default(),
                    |caller, callee, late| {
                        Self::register_call_path_functions(&self.heap, caller, callee, late)
                    },
                )
            })
        });
        self.frames.push_reserved(Frame::Bytecode(BytecodeFrame {
            function: entry_ptr,
            instruction_ptr: 0,
            locals_offset: StackIndex::from_raw(0),
            type_args: FrameTypeArgs::default(),
            faulting_pc: 0,
            telemetry: frame_telemetry,
            context: self.root_context.clone(),
            room,
        }));
        Ok(())
    }

    pub fn alloc_bigint(
        &mut self,
        arc: std::sync::Arc<num_bigint::BigInt>,
    ) -> Result<Value, VmError> {
        match self.try_alloc_bigint(arc) {
            Ok(v) => Ok(v),
            Err(panic) => Err(VmError::thrown_fresh(self.panic_to_exception_value(panic))),
        }
    }

    fn pop_bigint_operand(&mut self) -> BigintOperand {
        let v = self.stack.ensure_pop();
        if let Some(n) = v.as_int() {
            BigintOperand::Int(n)
        } else if let Some(ptr) = v.as_object_ptr() {
            debug_assert!(
                matches!(self.get_object(ptr), Object::Bigint(_)),
                "pop_bigint_operand: object operand is not a Bigint (specialization bug)"
            );
            BigintOperand::Heap(ptr)
        } else {
            verifier_unreachable!()
        }
    }

    fn bigint_operand_of(&self, v: Value) -> Option<BigintOperand> {
        if let Some(n) = v.as_int() {
            Some(BigintOperand::Int(n))
        } else if let Some(ptr) = v.as_object_ptr() {
            matches!(self.get_object(ptr), Object::Bigint(_)).then_some(BigintOperand::Heap(ptr))
        } else {
            None
        }
    }

    fn bigint_operand(&self, op: BigintOperand) -> std::borrow::Cow<'_, num_bigint::BigInt> {
        match op {
            BigintOperand::Heap(ptr) => match self.get_object(ptr) {
                Object::Bigint(arc) => std::borrow::Cow::Borrowed(arc.as_ref()),
                _ => verifier_unreachable!(),
            },
            BigintOperand::Int(n) => std::borrow::Cow::Owned(num_bigint::BigInt::from(n)),
        }
    }

    fn value_as_bigint_cow(&self, v: Value) -> Option<std::borrow::Cow<'_, num_bigint::BigInt>> {
        if let Some(n) = v.as_int() {
            Some(std::borrow::Cow::Owned(num_bigint::BigInt::from(n)))
        } else if let Some(ptr) = v.as_object_ptr() {
            match self.get_object(ptr) {
                Object::Bigint(arc) => Some(std::borrow::Cow::Borrowed(arc.as_ref())),
                _ => None,
            }
        } else {
            None
        }
    }

    fn bigint_operand_value(&mut self, op: BigintOperand) -> Value {
        match op {
            BigintOperand::Heap(ptr) => Value::object(ptr),
            BigintOperand::Int(n) => self.int_value(n),
        }
    }

    fn bigint_binop(
        &mut self,
        op: BinOp,
        l: BigintOperand,
        r: BigintOperand,
    ) -> Result<Value, VmError> {
        let outcome: Result<num_bigint::BigInt, VmPanic> = {
            match op {
                BinOp::Add => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    Ok(&*lb + &*rb)
                }
                BinOp::Sub => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    Ok(&*lb - &*rb)
                }
                BinOp::Mul => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    let estimated_bits = lb.bits().saturating_add(rb.bits());
                    if estimated_bits > crate::package_baml::bigint::MAX_BIGINT_BITS {
                        Err(VmPanic::AllocFailure {
                            message: format!(
                                "bigint mul: result of bigint multiplication would require ~{estimated_bits} bits (limit: {})",
                                crate::package_baml::bigint::MAX_BIGINT_BITS
                            ),
                        })
                    } else {
                        Ok(&*lb * &*rb)
                    }
                }
                BinOp::Div => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    if *rb == num_bigint::BigInt::ZERO {
                        drop((lb, rb));
                        Err(VmPanic::DivisionByZero {
                            left: self.bigint_operand_value(l),
                            right: self.bigint_operand_value(r),
                        })
                    } else {
                        Ok(&*lb / &*rb)
                    }
                }
                BinOp::Mod => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    if *rb == num_bigint::BigInt::ZERO {
                        drop((lb, rb));
                        Err(VmPanic::DivisionByZero {
                            left: self.bigint_operand_value(l),
                            right: self.bigint_operand_value(r),
                        })
                    } else {
                        Ok(&*lb % &*rb)
                    }
                }
                BinOp::BitAnd => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    Ok(&*lb & &*rb)
                }
                BinOp::BitOr => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    Ok(&*lb | &*rb)
                }
                BinOp::BitXor => {
                    let lb = self.bigint_operand(l);
                    let rb = self.bigint_operand(r);
                    Ok(&*lb ^ &*rb)
                }
                BinOp::Shl => {
                    let shift: Result<usize, VmPanic> = match r {
                        BigintOperand::Int(n) => {
                            if n < 0 {
                                Err(VmPanic::NegativeBitShift {
                                    message: format!("bigint shl: negative shift count ({n})"),
                                })
                            } else {
                                usize::try_from(n).map_err(|_| VmPanic::AllocFailure {
                                    message: format!(
                                        "bigint shl: shift count ({n}) does not fit in usize"
                                    ),
                                })
                            }
                        }
                        BigintOperand::Heap(_) => {
                            let rb = self.bigint_operand(r);
                            if rb.sign() == num_bigint::Sign::Minus {
                                Err(VmPanic::NegativeBitShift {
                                    message: format!("bigint shl: negative shift count ({rb})"),
                                })
                            } else {
                                usize::try_from(rb.as_ref()).map_err(|_| VmPanic::AllocFailure {
                                    message: format!(
                                        "bigint shl: shift count ({rb}) does not fit in usize"
                                    ),
                                })
                            }
                        }
                    };
                    match shift {
                        Err(panic) => Err(panic),
                        Ok(shift) => {
                            let lb = self.bigint_operand(l);
                            let estimated_bits = lb.bits().saturating_add(shift as u64);
                            if estimated_bits > crate::package_baml::bigint::MAX_BIGINT_BITS {
                                Err(VmPanic::AllocFailure {
                                    message: format!(
                                        "bigint shl: result of {lb} << {shift} would require ~{estimated_bits} bits (limit: {})",
                                        crate::package_baml::bigint::MAX_BIGINT_BITS
                                    ),
                                })
                            } else {
                                Ok(&*lb << shift)
                            }
                        }
                    }
                }
                BinOp::Shr => {
                    let shift_opt: Result<Option<usize>, VmPanic> = match r {
                        BigintOperand::Int(n) => {
                            if n < 0 {
                                Err(VmPanic::NegativeBitShift {
                                    message: format!("bigint shr: negative shift count ({n})"),
                                })
                            } else {
                                Ok(usize::try_from(n).ok())
                            }
                        }
                        BigintOperand::Heap(_) => {
                            let rb = self.bigint_operand(r);
                            if rb.sign() == num_bigint::Sign::Minus {
                                Err(VmPanic::NegativeBitShift {
                                    message: format!("bigint shr: negative shift count ({rb})"),
                                })
                            } else {
                                Ok(usize::try_from(rb.as_ref()).ok())
                            }
                        }
                    };
                    match shift_opt {
                        Err(panic) => Err(panic),
                        Ok(shift_opt) => {
                            let lb = self.bigint_operand(l);
                            Ok(match shift_opt {
                                Some(shift) => &*lb >> shift,
                                None if lb.sign() == num_bigint::Sign::Minus => {
                                    num_bigint::BigInt::from(-1)
                                }
                                None => num_bigint::BigInt::ZERO,
                            })
                        }
                    }
                }
            }
        };
        match outcome {
            Ok(result) => self.alloc_bigint(std::sync::Arc::new(result)),
            Err(panic) => Err(VmError::thrown_fresh(self.panic_to_exception_value(panic))),
        }
    }

    fn bigint_cmp(&self, op: CmpOp, l: BigintOperand, r: BigintOperand) -> bool {
        let lb = self.bigint_operand(l);
        let rb = self.bigint_operand(r);
        match op {
            CmpOp::Eq => *lb == *rb,
            CmpOp::NotEq => *lb != *rb,
            CmpOp::Lt => *lb < *rb,
            CmpOp::LtEq => *lb <= *rb,
            CmpOp::Gt => *lb > *rb,
            CmpOp::GtEq => *lb >= *rb,
        }
    }

    pub fn try_alloc_bigint(
        &mut self,
        arc: std::sync::Arc<num_bigint::BigInt>,
    ) -> Result<Value, VmPanic> {
        let bits = arc.bits();
        if bits > crate::package_baml::bigint::MAX_BIGINT_BITS {
            return Err(VmPanic::AllocFailure {
                message: format!(
                    "bigint allocation requires {bits} bits (limit: {})",
                    crate::package_baml::bigint::MAX_BIGINT_BITS
                ),
            });
        }
        Ok(Value::object(self.tlab.alloc(Object::Bigint(arc))))
    }

    pub fn foreign_payload<T: bex_vm_types::BexRustData>(
        &self,
        value: &Value,
    ) -> Result<Arc<T>, VmInternalError> {
        let payload = &self.as_rust_instance(value)?.payload;
        let mismatch = || VmInternalError::RustTypeError {
            expected: TypeId::of::<T>(),
            got: payload.payload_type_id(),
        };
        match payload {
            bex_vm_types::RustPayload::Foreign(data) => Arc::clone(data)
                .downcast_payload::<T>()
                .map_err(|_| mismatch()),
            bex_vm_types::RustPayload::DefaultHasher(_)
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
            | bex_vm_types::RustPayload::Prompt(_) => Err(mismatch()),
        }
    }

    pub fn as_rust_instance(
        &self,
        value: &Value,
    ) -> Result<&bex_vm_types::RustInstance, VmInternalError> {
        let mismatch = || VmInternalError::TypeError {
            expected: Type::Object(ObjectType::RustInstance),
            got: self.type_of(value),
        };
        let ptr = value.as_object_ptr().ok_or_else(mismatch)?;
        match self.get_object(ptr) {
            Object::RustInstance(instance) => Ok(instance),
            _ => Err(mismatch()),
        }
    }

    pub fn alloc_rust_instance(
        &mut self,
        class: HeapPtr,
        class_type_args: bex_vm_types::ThinVec<bex_vm_types::RealizedTy>,
        payload: bex_vm_types::RustPayload,
    ) -> Value {
        Value::object(
            self.tlab
                .alloc(Object::RustInstance(bex_vm_types::RustInstance::new(
                    class,
                    class_type_args,
                    payload,
                ))),
        )
    }

    pub fn alloc_media(&mut self, media: &bex_vm_types::MediaValue) -> Value {
        let class = self.lang_object(media.kind.wrapper_class());
        let Object::Class(declared) = self.get_object(class) else {
            unreachable!("a media class is a class");
        };
        let names = crate::package_baml::media::field_names(declared);
        let fields = crate::package_baml::media::media_fields(&names, media, self);
        Value::object(self.tlab.alloc_instance(class, fields))
    }

    pub fn alloc_prompt(&mut self, prompt: bex_vm_types::payload::Prompt) -> Value {
        let class = self.lang_object(crate::lang_items::AI_PROMPT);
        self.alloc_rust_instance(
            class,
            bex_vm_types::ThinVec::new(),
            bex_vm_types::RustPayload::Prompt(prompt),
        )
    }

    pub fn as_instance(&self, value: &Value) -> Result<InstanceRef, VmInternalError> {
        value
            .as_object_ptr()
            .and_then(|ptr| self.get_instance(ptr))
            .ok_or_else(|| VmInternalError::TypeError {
                expected: Type::Object(ObjectType::Instance),
                got: self.type_of(value),
            })
    }

    fn frame_function_for(
        &mut self,
        function_ptr: HeapPtr,
    ) -> Result<&'static Function, VmInternalError> {
        let obj: &'static Object = unsafe { function_ptr.get() };
        let frame_function = match obj {
            Object::Function(function) => function.as_ref(),
            Object::Closure(closure) => {
                let func_obj = unsafe { closure.function.get() };
                match func_obj {
                    Object::Function(f) => f.as_ref(),
                    _ => {
                        return Err(VmInternalError::TypeError {
                            expected: Type::Object(ObjectType::Function(FunctionType::Any)),
                            got: Type::Object(ObjectType::of(func_obj)),
                        });
                    }
                }
            }
            Object::BoundMethod(bm) => {
                let func_obj = unsafe { bm.function.get() };
                match func_obj {
                    Object::Function(f) => f.as_ref(),
                    _ => {
                        return Err(VmInternalError::TypeError {
                            expected: Type::Object(ObjectType::Function(FunctionType::Any)),
                            got: Type::Object(ObjectType::of(func_obj)),
                        });
                    }
                }
            }
            Object::GenericFunction(gf) => {
                let func_ptr = self.generic_function_authored_ptr(gf)?;
                let func_obj = unsafe { func_ptr.get() };
                match func_obj {
                    Object::Function(f) => f.as_ref(),
                    _ => {
                        return Err(VmInternalError::TypeError {
                            expected: Type::Object(ObjectType::Function(FunctionType::Any)),
                            got: Type::Object(ObjectType::of(func_obj)),
                        });
                    }
                }
            }
            _ => {
                return Err(VmInternalError::TypeError {
                    expected: Type::Object(ObjectType::Any),
                    got: Type::Object(ObjectType::of(obj)),
                });
            }
        };

        Ok(frame_function)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn dispatch_frame_context(&self, frame_idx: usize) -> &Context {
        debug_assert_eq!(frame_idx + 1, self.frames.len());
        let Some(Frame::Bytecode(frame)) = self.frames.get(frame_idx) else {
            verifier_unreachable!()
        };
        &frame.context
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn pop_finished_bytecode_frame(&mut self) {
        match self.frames.pop() {
            Some(Frame::Bytecode(BytecodeFrame {
                type_args, context, ..
            })) => {
                drop(type_args);
                drop(context);
            }
            other => drop(other),
        }
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    fn pop_frame_sharing_caller_context(&mut self) {
        let popped = std::mem::ManuallyDrop::new(self.frames.pop());
        if let Some(Frame::Bytecode(frame)) = &*popped {
            debug_assert!(frame.type_args.owns_nothing());
            drop(unsafe { std::ptr::read(&raw const frame.context) });
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn frame_locals_base(&self, frame_idx: usize) -> usize {
        let Some(Frame::Bytecode(frame)) = self.frames.get(frame_idx) else {
            verifier_unreachable!()
        };
        frame.locals_offset.raw().wrapping_sub(1)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn local_at(locals_base: usize, slot: usize) -> StackIndex {
        debug_assert!(
            slot > 0,
            "local slot 0 is reserved and should never be materialized on stack"
        );
        StackIndex::from_raw(locals_base.wrapping_add(slot))
    }

    #[inline]
    fn local_slot_stack_index(locals_offset: StackIndex, slot: usize) -> StackIndex {
        debug_assert!(
            slot > 0,
            "local slot 0 is reserved and should never be materialized on stack"
        );
        StackIndex::from_raw(locals_offset.raw() + slot - 1)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn store_local_value(&mut self, local_var_index: StackIndex, value: Value) {
        self.stack.set_at(local_var_index, value);
    }

    pub fn error_to_exception_value(&mut self, error: VmBamlError) -> Value {
        let (class, fields) = match error {
            VmBamlError::InvalidArgument { message } => (
                ErrorClass::InvalidArgument,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::ParseError { message } => (
                ErrorClass::ParseError,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::Io { message } => (
                ErrorClass::Io,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::Timeout {
                message,
                duration,
                timeout_type,
            } => {
                let duration = duration.map_or(Value::NULL, |d| self.alloc_duration(d));
                (
                    ErrorClass::Timeout,
                    vec![
                        Value::object(self.alloc_string(message)),
                        duration,
                        Value::object(self.alloc_string(timeout_type)),
                    ],
                )
            }
            VmBamlError::Unsupported { message } => (
                ErrorClass::Unsupported,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::AccessError { message } => (
                ErrorClass::AccessError,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::RenderPrompt { message } => (
                ErrorClass::RenderPrompt,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::LlmClient { message } => (
                ErrorClass::LlmClient,
                vec![Value::object(self.alloc_string(message))],
            ),
            VmBamlError::HostCallable {
                class_name,
                message,
                traceback,
                language,
                handle,
            } => {
                let message_val = Value::object(self.alloc_string(message));
                let class_name_val = Value::object(self.alloc_string(class_name));
                let language_val = Value::object(self.alloc_string(language.unwrap_or_default()));
                let traceback_val =
                    traceback.map_or(Value::NULL, |t| Value::object(self.alloc_string(t)));
                let host_value = self.lang_object(crate::lang_items::BAML_HOST_VALUE);
                let handle_val = Value::object(self.tlab.alloc(Object::RustInstance(
                    bex_vm_types::RustInstance::new(
                        host_value,
                        bex_vm_types::ThinVec::new(),
                        bex_vm_types::RustPayload::HostValue(handle),
                    ),
                )));
                (
                    ErrorClass::HostCallable,
                    vec![
                        message_val,
                        class_name_val,
                        language_val,
                        traceback_val,
                        handle_val,
                    ],
                )
            }
        };
        self.alloc_error_value(class, fields)
    }

    fn alloc_duration(&mut self, duration: std::time::Duration) -> Value {
        let Some(class_ptr) = self
            .error_class_ptrs
            .get(DURATION_CLASS_PTR_INDEX)
            .copied()
            .filter(|ptr| !ptr.is_null())
        else {
            return Value::NULL;
        };
        let nanos = Value::object(self.tlab.alloc(Object::Bigint(std::sync::Arc::new(
            num_bigint::BigInt::from(duration.as_nanos()),
        ))));
        Value::object(self.tlab.alloc_instance(class_ptr, vec![nanos]))
    }

    pub(crate) fn alloc_error_value(&mut self, class: ErrorClass, fields: Vec<Value>) -> Value {
        let class_ptr = self.error_class_ptrs[class as usize];
        Value::object(self.tlab.alloc_instance(class_ptr, fields))
    }

    pub(crate) fn alloc_stack_trace(&mut self, trace: &[StackFrame]) -> Value {
        let frames: Vec<Value> = trace
            .iter()
            .map(|loc| {
                let file = Value::object(self.alloc_string(loc.file_path.clone()));
                #[allow(clippy::cast_possible_wrap)]
                let line = Value::int(loc.error_line as i64);
                let function_name = Value::object(self.alloc_string(loc.function_name.clone()));
                self.alloc_error_value(ErrorClass::StackFrame, vec![file, line, function_name])
            })
            .collect();

        let frames_array = Value::object(
            self.tlab
                .alloc_array(bex_vm_types::RealizedTy::unknown(), frames),
        );
        self.alloc_error_value(ErrorClass::StackTrace, vec![frames_array])
    }

    pub(crate) fn alloc_error_context(
        &mut self,
        error: Value,
        trace: &[StackFrame],
        cause: Value,
    ) -> Value {
        let stack_trace = self.alloc_stack_trace(trace);
        self.alloc_error_value(ErrorClass::Context, vec![error, stack_trace, cause])
    }

    pub fn panic_to_exception_value(&mut self, panic: VmPanic) -> Value {
        let (class, fields) = match panic {
            VmPanic::DivisionByZero { left, .. } => (PanicClass::DivisionByZero, vec![left]),
            VmPanic::IndexOutOfBounds { index, length } =>
            {
                #[allow(clippy::cast_possible_wrap)]
                (
                    PanicClass::IndexOutOfBounds,
                    vec![self.int_value(index), Value::int(length as i64)],
                )
            }
            VmPanic::InvalidFieldAccess {
                field_index,
                field_count,
            } =>
            {
                #[allow(clippy::cast_possible_wrap)]
                (
                    PanicClass::InvalidFieldAccess,
                    vec![
                        Value::int(field_index as i64),
                        Value::int(field_count as i64),
                    ],
                )
            }
            VmPanic::MapKeyNotFound => {
                let key = Value::object(self.alloc_string("(unknown)".to_string()));
                (PanicClass::MapKeyNotFound, vec![key])
            }
            VmPanic::StackOverflow => {
                let msg = Value::object(self.alloc_string("stack overflow".to_string()));
                (PanicClass::StackOverflow, vec![msg])
            }
            VmPanic::AssertionFailed => {
                let msg = Value::object(self.alloc_string("assertion failed".to_string()));
                (PanicClass::AssertionFailed, vec![msg])
            }
            VmPanic::Unreachable => {
                let msg = Value::object(self.alloc_string("unreachable code executed".to_string()));
                (PanicClass::Unreachable, vec![msg])
            }
            VmPanic::Cancelled => {
                let msg = Value::object(self.alloc_string("operation cancelled".to_string()));
                (PanicClass::Cancelled, vec![msg])
            }
            VmPanic::UserPanic { message } => {
                let msg = Value::object(self.alloc_string(message));
                (PanicClass::UserPanic, vec![msg])
            }
            VmPanic::Exit { code } => (PanicClass::Exit, vec![self.int_value(code)]),
            VmPanic::AllocFailure { message } => {
                let msg = Value::object(self.alloc_string(message));
                (PanicClass::AllocFailure, vec![msg])
            }
            VmPanic::HostUnavailable { resource, message } => {
                let resource = Value::object(self.alloc_string(resource));
                let message = Value::object(self.alloc_string(message));
                (PanicClass::HostUnavailable, vec![resource, message])
            }
            VmPanic::NegativeBitShift { message } => {
                let msg = Value::object(self.alloc_string(message));
                (PanicClass::NegativeBitShift, vec![msg])
            }
            VmPanic::HostContractViolation {
                message,
                class_name,
                language,
            } => {
                let msg = Value::object(self.alloc_string(message));
                let class_name_val =
                    class_name.map_or(Value::NULL, |c| Value::object(self.alloc_string(c)));
                let language_val =
                    language.map_or(Value::NULL, |l| Value::object(self.alloc_string(l)));
                (
                    PanicClass::HostContractViolation,
                    vec![msg, class_name_val, language_val],
                )
            }
        };
        self.alloc_panic_value(class, fields)
    }

    #[allow(clippy::inline_always, reason = "the generic field read's fast path")]
    #[inline(always)]
    pub(crate) fn load_instance_field(
        &mut self,
        value: Value,
        index: usize,
        thread_local: bool,
    ) -> Result<Value, VmError> {
        match self.shaped_load(value, index, thread_local) {
            Some(loaded) => Ok(loaded),
            None => self.load_instance_field_slow(value, index, thread_local),
        }
    }

    #[cold]
    #[inline(never)]
    fn load_instance_field_slow(
        &mut self,
        value: Value,
        index: usize,
        thread_local: bool,
    ) -> Result<Value, VmError> {
        let field = self
            .checked_field(value, index)?
            .load(load_order(thread_local));
        Ok(self.field_to_value(field))
    }

    #[allow(clippy::inline_always, reason = "the generic field store's fast path")]
    #[inline(always)]
    pub(crate) fn store_instance_field(
        &mut self,
        value: Value,
        index: usize,
        new_value: Value,
        thread_local: bool,
    ) -> Result<(), VmError> {
        if self.shaped_store(value, index, new_value, thread_local) {
            return Ok(());
        }
        self.store_instance_field_slow(value, index, new_value, thread_local)
    }

    #[cold]
    #[inline(never)]
    fn store_instance_field_slow(
        &mut self,
        value: Value,
        index: usize,
        new_value: Value,
        thread_local: bool,
    ) -> Result<(), VmError> {
        self.checked_field(value, index)?
            .store(new_value, store_order(thread_local))
            .map_err(|mismatch| self.slot_kind_error(mismatch).into())
    }

    #[allow(clippy::inline_always, reason = "every interpreted field read")]
    #[inline(always)]
    fn site_load(
        &self,
        function: &Function,
        site: usize,
        value: Value,
        index: usize,
        thread_local: bool,
    ) -> Option<Value> {
        let (instance, class) = unsafe { InstanceRef::with_class_bits(value.as_object_ptr()?) }?;
        let entry = Self::field_site(function, site);
        if let Some(entry) = entry
            && let Some(code) = FieldSites::hit(entry.load(Ordering::Relaxed), class)
        {
            let bits = unsafe { instance.word(1 + index) }.load(load_order(thread_local));
            return ClassShape::decode(code, bits);
        }
        self.site_load_miss(entry, value, index, thread_local)
    }

    #[cold]
    #[inline(never)]
    fn site_load_miss(
        &self,
        entry: Option<&AtomicU64>,
        value: Value,
        index: usize,
        thread_local: bool,
    ) -> Option<Value> {
        self.remember_field_site(entry, value, index);
        self.shaped_load(value, index, thread_local)
    }

    #[allow(clippy::inline_always, reason = "every interpreted field write")]
    #[inline(always)]
    fn site_store(
        &self,
        function: &Function,
        site: usize,
        value: Value,
        index: usize,
        new_value: Value,
        thread_local: bool,
    ) -> bool {
        let Some((instance, class)) = value
            .as_object_ptr()
            .and_then(|ptr| unsafe { InstanceRef::with_class_bits(ptr) })
        else {
            return false;
        };
        let entry = Self::field_site(function, site);
        if let Some(entry) = entry
            && let Some(code) = FieldSites::hit(entry.load(Ordering::Relaxed), class)
        {
            let bits = match code {
                3 => Some(new_value.bits()),
                0 => new_value.as_int().map(i64::cast_unsigned),
                2 => new_value.as_bool().map(u64::from),
                _ => new_value.as_float().map(f64::to_bits),
            };
            let Some(bits) = bits else {
                return false;
            };
            unsafe { instance.word(1 + index) }.store(bits, store_order(thread_local));
            return true;
        }
        self.site_store_miss(entry, value, index, new_value, thread_local)
    }

    #[cold]
    #[inline(never)]
    fn site_store_miss(
        &self,
        entry: Option<&AtomicU64>,
        value: Value,
        index: usize,
        new_value: Value,
        thread_local: bool,
    ) -> bool {
        self.remember_field_site(entry, value, index);
        self.shaped_store(value, index, new_value, thread_local)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn field_site(function: &Function, site: usize) -> Option<&AtomicU64> {
        function.bytecode.compact.as_ref()?.field_sites.get(site)
    }

    fn remember_field_site(&self, entry: Option<&AtomicU64>, value: Value, index: usize) {
        let Some(entry) = entry else {
            return;
        };
        let Some(ptr) = value.as_object_ptr() else {
            return;
        };
        let Some((instance, class)) = (unsafe { InstanceRef::with_class_bits(ptr) }) else {
            return;
        };
        let Some((_, shape)) = (unsafe { self.shapes.shape(ptr) }) else {
            return;
        };
        if index < shape.field_count() && self.heap.is_compile_time_ptr(instance.class()) {
            FieldSites::remember(entry, class, shape.kind_code(index));
        }
    }

    #[allow(clippy::inline_always, reason = "every interpreted field read")]
    #[inline(always)]
    fn shaped_load(&self, value: Value, index: usize, thread_local: bool) -> Option<Value> {
        let (instance, shape) = unsafe { self.shapes.shape(value.as_object_ptr()?) }?;
        if index >= shape.field_count() {
            return None;
        }
        let bits = unsafe { instance.word(1 + index) }.load(load_order(thread_local));
        shape.value_of(index, bits)
    }

    #[allow(clippy::inline_always, reason = "every interpreted field write")]
    #[inline(always)]
    fn shaped_store(
        &self,
        value: Value,
        index: usize,
        new_value: Value,
        thread_local: bool,
    ) -> bool {
        let Some((instance, shape)) = value
            .as_object_ptr()
            .and_then(|ptr| unsafe { self.shapes.shape(ptr) })
        else {
            return false;
        };
        if index >= shape.field_count() {
            return false;
        }
        let kind = shape.kind(index);
        let bits = if kind == SlotKind::Value {
            Some(new_value.bits())
        } else if kind == SlotKind::Int {
            new_value.as_int().map(i64::cast_unsigned)
        } else if kind == SlotKind::Bool {
            new_value.as_bool().map(u64::from)
        } else {
            new_value.as_float().map(f64::to_bits)
        };
        let Some(bits) = bits else {
            return false;
        };
        unsafe { instance.word(1 + index) }.store(bits, store_order(thread_local));
        true
    }

    fn checked_field(&mut self, value: Value, index: usize) -> Result<FieldRef, VmError> {
        let Some(instance) = value.as_object_ptr().and_then(|ptr| self.get_instance(ptr)) else {
            return Err(self.not_an_instance(value));
        };
        instance
            .field(index)
            .ok_or_else(|| self.invalid_field_access_error(index, instance.field_len()))
    }

    #[cold]
    #[inline(never)]
    fn not_an_instance(&self, value: Value) -> VmError {
        VmInternalError::TypeError {
            expected: Type::Object(ObjectType::Instance),
            got: self.type_of(&value),
        }
        .into()
    }

    pub(crate) fn slot_kind_error(&self, mismatch: SlotKindMismatch) -> VmInternalError {
        let expected = match mismatch.kind {
            SlotKind::Int => Type::Int,
            SlotKind::Float => Type::Float,
            SlotKind::Bool => Type::Bool,
            SlotKind::Value => unreachable!("a value slot takes any value"),
        };
        VmInternalError::TypeError {
            expected,
            got: self.type_of(&mismatch.value),
        }
    }

    #[cold]
    #[inline(never)]
    fn invalid_field_access_error(&mut self, field_index: usize, field_count: usize) -> VmError {
        VmError::thrown_fresh(self.panic_to_exception_value(VmPanic::InvalidFieldAccess {
            field_index,
            field_count,
        }))
    }

    fn virtual_field_slot(
        &mut self,
        caller: Option<usize>,
        receiver: Value,
        iface_value: Value,
        field_index: usize,
    ) -> Result<usize, VmError> {
        let iface_ptr = self.as_object_ptr(iface_value, ObjectType::Type)?;
        let cache_key = {
            let mut scratch = None;
            match self.virtual_site_query(caller, receiver, iface_ptr, &mut scratch) {
                Some(query) => match self.static_virtual_field_cache.get(&query) {
                    Some(slot) => return Ok(*slot),
                    None => Some(query.to_key()),
                },
                None => None,
            }
        };
        let (iface_head, iface_args) = self.interface_operand_parts(iface_ptr);
        let (slot, is_static) = self.resolve_virtual_field_slot_and_origin(
            receiver,
            iface_head,
            iface_args,
            field_index,
        )?;
        if is_static && let Some(cache_key) = cache_key {
            self.static_virtual_field_cache.insert(cache_key, slot);
        }
        Ok(slot)
    }

    fn resolve_virtual_field_slot_and_origin(
        &self,
        receiver: Value,
        iface_head: bex_vm_types::TypeHead,
        iface_args: &[bex_vm_types::RealizedTy],
        field_index: usize,
    ) -> Result<(usize, bool), VmError> {
        let self_ty =
            bex_vm_types::RealizedTy::from(self.value_concrete_ty(receiver).unwrap_or_else(|| {
                unreachable!(
                    "value of kind {:?} cannot be a virtual field-access receiver",
                    self.type_of(&receiver)
                )
            }));
        let slot = crate::package_baml::ImplResolver::for_value(self, receiver)
            .resolve_implements_rule(&self_ty, iface_head, iface_args)
            .and_then(|(rule, _bound_args)| {
                let slot = rule.field_links.get(field_index).copied()?;
                Some((slot as usize, rule.is_static()))
            });
        slot.ok_or_else(|| {
            VmInternalError::UnresolvedVirtualFieldAccess {
                interface: baml_type::HeadDisplay::head_display_name(&iface_head),
                field_index,
            }
            .into()
        })
    }

    #[cold]
    #[inline(never)]
    fn int_add_sub_slow(&mut self, l: Value, op: char, r: Value) -> Value {
        let (Some(l), Some(r)) = (l.as_int(), r.as_int()) else {
            verifier_unreachable!()
        };
        self.int_value(if op == '+' {
            l.wrapping_add(r)
        } else {
            l.wrapping_sub(r)
        })
    }

    #[cold]
    #[inline(never)]
    fn int_mul_div_rem_slow(&mut self, l: Value, op: char, r: Value) -> Result<Value, VmError> {
        let (Some(l), Some(r)) = (l.as_int(), r.as_int()) else {
            verifier_unreachable!()
        };
        let v = match op {
            '*' => l.wrapping_mul(r),
            _ if r == 0 => return Err(self.division_by_zero(l, r)),
            '/' => l.wrapping_div(r),
            _ => l.wrapping_rem(r),
        };
        Ok(self.int_value(v))
    }

    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn float_value(&mut self, f: f64) -> Value {
        self.tlab.float_value(f)
    }

    fn int_to_float(&mut self, val: Value) -> Result<Value, VmError> {
        match val.as_int() {
            #[allow(clippy::cast_precision_loss)]
            Some(n) => Ok(self.float_value(n as f64)),
            None => Err(VmInternalError::TypeError {
                expected: bex_vm_types::types::Type::Int,
                got: self.type_of(&val),
            }
            .into()),
        }
    }

    #[inline(always)]
    #[allow(clippy::inline_always)]
    pub fn int_value(&mut self, i: i64) -> Value {
        self.tlab.int_value(i)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn division_by_zero(&mut self, l: i64, r: i64) -> VmError {
        let left = self.int_value(l);
        VmError::thrown_fresh(self.panic_to_exception_value(VmPanic::DivisionByZero {
            left,
            right: Value::int(r),
        }))
    }

    #[cold]
    #[inline(never)]
    fn negative_bit_shift(&mut self, count: i64) -> VmError {
        VmError::thrown_fresh(self.panic_to_exception_value(VmPanic::NegativeBitShift {
            message: format!("bit shift count is negative: {count}"),
        }))
    }

    #[inline]
    fn int_shl(&mut self, l: i64, r: i64) -> Result<Value, VmError> {
        match baml_type::int::shl(l, r) {
            Ok(value) => Ok(self.int_value(value)),
            Err(IntShiftError::NegativeCount(count)) => Err(self.negative_bit_shift(count)),
        }
    }

    #[inline]
    fn int_shr(&mut self, l: i64, r: i64) -> Result<Value, VmError> {
        match baml_type::int::shr(l, r) {
            Ok(value) => Ok(self.int_value(value)),
            Err(IntShiftError::NegativeCount(count)) => Err(self.negative_bit_shift(count)),
        }
    }

    pub fn alloc_panic_value(&mut self, class: PanicClass, fields: Vec<Value>) -> Value {
        let class_ptr = self.panic_class_ptrs[class as usize];
        Value::object(self.tlab.alloc_instance(class_ptr, fields))
    }

    pub fn current_function_name(&self) -> Option<String> {
        let frame = self.frames.last()?;
        let func = self.callable_function(frame.function())?;
        Some(func.name())
    }

    fn callable_function(&self, callable: HeapPtr) -> Option<&Function> {
        match self.get_object(callable) {
            Object::GenericFunction(generic) => {
                let authored = self.generic_function_authored_ptr(generic).ok()?;
                self.get_object(authored).as_function().ok()
            }
            object => object.as_callable().ok(),
        }
    }

    pub(crate) fn global_is_pending(&self, slot: bex_vm_types::GlobalIndex) -> bool {
        self.pending_globals
            .as_ref()
            .is_some_and(|pending| pending.get(slot.raw()) == Some(&true))
    }

    pub fn stack_trace(&self) -> Vec<StackFrame> {
        self.capture_stack_trace()
    }

    fn capture_stack_trace(&self) -> Vec<StackFrame> {
        let top_bc = self.live_bytecode_frame();
        let mut trace = Vec::new();
        for frame in 0..self.frames.len() {
            if self
                .pending_trace_hooks
                .iter()
                .any(|hook| hook.frame == frame && hook.evaluating)
            {
                continue;
            }
            let Some(func) = self.callable_function(self.frames[frame].function()) else {
                continue;
            };
            if !self.frame_is_bytecode(frame) {
                trace.push(StackFrame {
                    function_name: func.name(),
                    file_path: func.source_file.clone(),
                    error_line: 0,
                });
                continue;
            }
            let pc = self.frame_pc(frame, top_bc).unwrap_or(0);
            let (error_line, inlined) = if let Some(compact) = &func.bytecode.compact {
                (
                    compact.source_line_for_pc(pc),
                    compact.inline_frame_for_pc(pc),
                )
            } else {
                (
                    func.bytecode.source_line_for_pc(pc),
                    func.bytecode.inline_frame_for_pc(pc),
                )
            };
            for (inlined, error_line) in func.bytecode.inline_stack(inlined, error_line) {
                trace.push(match inlined {
                    Some(inlined) => StackFrame {
                        function_name: func.inlined_name(inlined),
                        file_path: inlined.source_file.clone(),
                        error_line,
                    },
                    None => StackFrame {
                        function_name: func.name(),
                        file_path: func.source_file.clone(),
                        error_line,
                    },
                });
            }
        }
        trace
    }

    fn capture_user_stack_trace(&self) -> Vec<StackFrame> {
        self.capture_stack_trace()
            .into_iter()
            .filter(|frame| !frame.is_builtin())
            .collect()
    }

    fn in_flight_context(
        &mut self,
        carried: Option<Value>,
        exception_value: Value,
    ) -> Result<(InFlightContext, bool), VmError> {
        Ok(match carried {
            Some(context) if self.context_error(context)? == exception_value => {
                (InFlightContext::Carried(context), false)
            }
            Some(_) | None => {
                let cause = self.find_cause_context();
                match self.take_context_transfer(cause, exception_value) {
                    Some(handled) => (
                        InFlightContext::Carried(
                            self.retargeted_context(handled, exception_value)?,
                        ),
                        true,
                    ),
                    None => (
                        InFlightContext::Fresh {
                            trace: Arc::from(self.capture_user_stack_trace()),
                            cause,
                        },
                        false,
                    ),
                }
            }
        })
    }

    fn restore_native_call_site_pc(&mut self) {
        let caller_pc = (0..self.frames.len())
            .rev()
            .find_map(|depth| match &self.frames[depth] {
                Frame::Bytecode(caller) => Some(caller.faulting_pc),
                Frame::Native(_) => None,
            });
        if let Some(caller_pc) = caller_pc {
            self.cur_pc = caller_pc;
        }
    }

    fn try_unwind_exception(
        &mut self,
        frame_idx: &mut usize,
        function: &mut &'static Function,
        thrown: VmThrown,
    ) -> Result<(), VmError> {
        self.unwind_exception(frame_idx, function, thrown, RaiseEntry::Vm)
    }

    fn unwind_exception(
        &mut self,
        frame_idx: &mut usize,
        function: &mut &'static Function,
        thrown: VmThrown,
        entry: RaiseEntry,
    ) -> Result<(), VmError> {
        self.with_telemetry_unwind(|vm| {
            vm.unwind_exception_frames(frame_idx, function, thrown, entry)
        })
    }

    fn with_telemetry_unwind<T>(&mut self, unwind: impl FnOnce(&mut Self) -> T) -> T {
        let enclosing = self
            .telemetry
            .as_mut()
            .and_then(crate::telemetry::TelemetryState::begin_unwind);
        let result = unwind(self);
        if let Some(state) = self.telemetry.as_mut() {
            state.end_unwind(enclosing);
        }
        result
    }

    fn unwind_exception_frames(
        &mut self,
        frame_idx: &mut usize,
        function: &mut &'static Function,
        thrown: VmThrown,
        entry: RaiseEntry,
    ) -> Result<(), VmError> {
        let exception_value = thrown.value;
        let telemetry_outcome = self.telemetry_outcome_for_exception(exception_value);

        let (mut context, mut evidence) =
            self.exception_evidence(&thrown, entry, Some((*frame_idx, *function)))?;

        let mut innermost_bc = true;

        loop {
            debug_assert!(
                !self.frames.is_empty(),
                "try_unwind_exception called with no frames"
            );
            let depth = self.frames.len() - 1;
            let frame = &self.frames[depth];

            if matches!(frame, Frame::Native(_)) {
                if self.frames.len() <= 1 {
                    if let Some(evidence) = evidence.take() {
                        self.error_not_caught(
                            evidence,
                            btel_records::UnwindResult::EscapedToNative,
                        );
                    }
                    return Err(VmError::thrown_fresh(exception_value));
                }
                self.frames.pop();
                continue;
            }

            let Frame::Bytecode(frame) = frame else {
                unreachable!("non-Native frames already handled above");
            };
            let (frame_faulting_pc, frame_locals_offset) = (frame.faulting_pc, frame.locals_offset);
            let faulting_pc = if innermost_bc {
                self.cur_pc
            } else {
                frame_faulting_pc
            };
            innermost_bc = false;

            let frame_function = match unsafe { self.load_function(depth) } {
                Ok(frame_function) => frame_function,
                Err(error) => {
                    if let Some(evidence) = evidence.take() {
                        self.error_not_caught(evidence, btel_records::UnwindResult::Aborted);
                    }
                    return Err(error.into());
                }
            };

            if self
                .pending_trace_hooks
                .last()
                .is_some_and(|hook| hook.frame == depth && hook.evaluating)
            {
                let cancelled = self.as_instance(&exception_value).is_ok_and(|instance| {
                    instance.class() == self.panic_class_ptrs[PanicClass::Cancelled as usize]
                });
                if !cancelled {
                    let finish = frame_function
                        .bytecode
                        .compact
                        .as_ref()
                        .and_then(|code| code.trace_hook_finish_pc)
                        .expect("hook finish PC");
                    self.stack.truncate(
                        frame_locals_offset.raw()
                            + frame_function.arity
                            + frame_function.real_local_count,
                    );
                    self.push_stack(Value::NULL)?;
                    let Frame::Bytecode(frame) = &mut self.frames[depth] else {
                        unreachable!()
                    };
                    frame.instruction_ptr = finish;
                    if let Some(evidence) = evidence.take() {
                        self.error_hook_fallback(evidence);
                    }
                    self.restore_caller_context(depth);
                    *frame_idx = depth;
                    *function = frame_function;
                    return Ok(());
                }
            }

            let handler_entry = if let Some(compact) = &frame_function.bytecode.compact {
                compact
                    .exception_handlers_for_pc(faulting_pc)
                    .max_by(|a, b| {
                        a.start_pc
                            .cmp(&b.start_pc)
                            .then_with(|| b.end_pc.cmp(&a.end_pc))
                    })
                    .cloned()
            } else {
                frame_function
                    .bytecode
                    .exception_handlers_for_pc(faulting_pc)
                    .max_by(|a, b| {
                        a.start_pc
                            .cmp(&b.start_pc)
                            .then_with(|| b.end_pc.cmp(&a.end_pc))
                    })
                    .cloned()
            };
            if let Some(entry) = handler_entry {
                let locals_offset = frame_locals_offset;
                let locals_end =
                    locals_offset.raw() + frame_function.arity + frame_function.real_local_count;
                self.stack.truncate(locals_end);

                let error_stack_slot =
                    Self::local_slot_stack_index(locals_offset, entry.error_slot);
                self.stack[error_stack_slot] = exception_value;

                let ctx_value = match &context {
                    InFlightContext::Carried(context) => *context,
                    InFlightContext::Fresh { trace, cause } => {
                        self.alloc_error_context(exception_value, trace, *cause)
                    }
                };
                let ctx_slot = Self::local_slot_stack_index(locals_offset, entry.context_slot);
                self.stack[ctx_slot] = ctx_value;

                if let Some(evidence) = evidence.take() {
                    self.error_caught(
                        evidence,
                        depth,
                        frame_function,
                        entry.context_slot,
                        ctx_slot.raw(),
                        entry.handler_pc,
                    );
                }

                let Frame::Bytecode(bf) = &mut self.frames[depth] else {
                    unreachable!("frame at depth is Bytecode");
                };
                bf.instruction_ptr = entry.handler_pc;

                *frame_idx = depth;
                *function = frame_function;
                return Ok(());
            }

            let recorded = if self.frame_wants_error_capture(depth, frame_function) {
                self.recorded_context(&mut context, exception_value)
            } else {
                exception_value
            };
            self.complete_unwound_frame(
                depth,
                frame_function,
                telemetry_outcome,
                recorded,
                evidence.as_mut(),
            );
            if let Some(evidence) = &mut evidence {
                self.error_frame_unwound(evidence, depth);
            }
            if self.frames.len() <= 1 {
                if let Some(evidence) = evidence.take() {
                    self.error_not_caught(evidence, btel_records::UnwindResult::Unhandled);
                }
                if self.telemetry.is_some() {
                    let recorded = self.recorded_context(&mut context, exception_value);
                    if let Some(state) = self.telemetry.as_mut() {
                        unsafe { state.record_thread_error(recorded) };
                    }
                }
                let trace = match &context {
                    InFlightContext::Carried(context) => self.context_trace(*context)?,
                    InFlightContext::Fresh { trace, .. } => trace.to_vec(),
                };
                return Err(VmError::ThrownUnhandled {
                    value: exception_value,
                    trace,
                });
            }

            let popped = self.frames.pop().expect("frame stack is not empty");
            self.pending_trace_hooks.retain(|hook| hook.frame < depth);
            match popped {
                Frame::Bytecode(bf) => {
                    self.stack.drain(bf.locals_offset..);
                }
                Frame::Native(_) => {}
            }
        }
    }

    fn find_cause_context(&self) -> Value {
        self.handler_contexts::<false>()
            .first()
            .copied()
            .unwrap_or(Value::NULL)
    }

    fn resolve_callable_target(
        &self,
        callee_value: Value,
    ) -> Result<(HeapPtr, usize), VmInternalError> {
        let expected_type = FunctionType::Callable;
        let callee_ptr = self.as_object_ptr(callee_value, expected_type.into())?;
        let obj = self.get_object(callee_ptr);
        match obj {
            Object::Function(callee_fn) => Ok((callee_ptr, callee_fn.arity)),
            Object::Closure(closure) => {
                let func_obj = unsafe { closure.function.get() };
                match func_obj {
                    Object::Function(callee_fn) => Ok((callee_ptr, callee_fn.arity)),
                    _ => Err(VmInternalError::TypeError {
                        expected: expected_type.into(),
                        got: ObjectType::of(func_obj).into(),
                    }),
                }
            }
            Object::BoundMethod(bm) => {
                let func_obj = unsafe { bm.function.get() };
                match func_obj {
                    Object::Function(callee_fn) => Ok((callee_ptr, callee_fn.arity)),
                    _ => Err(VmInternalError::TypeError {
                        expected: expected_type.into(),
                        got: ObjectType::of(func_obj).into(),
                    }),
                }
            }
            Object::GenericFunction(gf) => {
                let func_ptr = self.generic_function_authored_ptr(gf)?;
                let func_obj = unsafe { func_ptr.get() };
                match func_obj {
                    Object::Function(callee_fn) => Ok((callee_ptr, callee_fn.arity)),
                    _ => Err(VmInternalError::TypeError {
                        expected: expected_type.into(),
                        got: ObjectType::of(func_obj).into(),
                    }),
                }
            }
            _ => Err(VmInternalError::TypeError {
                expected: expected_type.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    fn callee_params(&self, callee: HeapPtr) -> Result<CalleeParams<'_>, VmInternalError> {
        let function = match self.get_object(callee) {
            Object::Function(function) => return Ok(CalleeParams::Function(function)),
            Object::HostClosure(host) => return Ok(CalleeParams::Host(host)),
            Object::Closure(closure) => closure.function,
            Object::BoundMethod(method) => method.function,
            Object::GenericFunction(generic) => self.generic_function_authored_ptr(generic)?,
            other => {
                return Err(VmInternalError::TypeError {
                    expected: FunctionType::Callable.into(),
                    got: ObjectType::of(other).into(),
                });
            }
        };
        match self.get_object(function) {
            Object::Function(function) => Ok(CalleeParams::Function(function)),
            other => Err(VmInternalError::TypeError {
                expected: FunctionType::Callable.into(),
                got: ObjectType::of(other).into(),
            }),
        }
    }

    fn recorded_call_layout(
        function: &'static Function,
        pc: usize,
    ) -> Option<&'static baml_type::CallLayout> {
        function.bytecode.compact.as_ref()?.call_layouts.get(&pc)
    }

    fn remap_call_arguments(
        &mut self,
        caller: &baml_type::CallLayout,
        callee: HeapPtr,
    ) -> Result<usize, VmError> {
        let params = self.callee_params(callee)?;
        if params.layout_is(caller) {
            return Ok(caller.len());
        }
        let target = params.layout();
        let mapping = caller
            .map_to(&target)
            .map_err(VmInternalError::CallLayout)?;
        let offset = self
            .stack
            .len()
            .checked_sub(caller.len())
            .ok_or(VmInternalError::NotEnoughItemsOnStack(caller.len()))?;
        let values: Vec<Value> = self.stack.drain(StackIndex::from_raw(offset)..).collect();
        self.extend_stack(
            mapping
                .into_iter()
                .map(|slot| slot.map_or(Value::OMITTED_ARG, |index| values[index])),
        )?;
        Ok(target.len())
    }

    fn resolve_bound_method_callee(
        &self,
        callee: HeapPtr,
        args: &mut Vec<Value>,
    ) -> Result<HeapPtr, VmInternalError> {
        if let Object::BoundMethod(bm) = self.get_object(callee) {
            args.insert(0, bm.receiver);
        }
        *args = self.lay_over_callee_slots(callee, std::mem::take(args))?;
        Ok(callee)
    }

    fn lay_over_callee_slots(
        &self,
        callee: HeapPtr,
        args: Vec<Value>,
    ) -> Result<Vec<Value>, VmInternalError> {
        let params = self.callee_params(callee)?;
        if args.len() == params.arity() {
            return Ok(args);
        }
        let mapping = baml_type::CallLayout::positional(args.len())
            .map_to(&params.layout())
            .map_err(VmInternalError::CallLayout)?;
        Ok(mapping
            .into_iter()
            .map(|slot| slot.map_or(Value::OMITTED_ARG, |index| args[index]))
            .collect())
    }

    pub(crate) fn receiver_type_args(
        &self,
        receiver: Value,
    ) -> Result<Box<[bex_vm_types::RealizedTy]>, VmInternalError> {
        use bex_vm_types::ConcreteRealizedTy as Concrete;
        let Some(concrete) = self.value_concrete_ty(receiver) else {
            return Err(VmInternalError::TypeSubstitution {
                message: format!(
                    "a bound method's receiver of kind {:?} has no realized concrete type",
                    self.type_of(&receiver)
                ),
            });
        };
        Ok(match concrete {
            Concrete::Class(_, args) => args,
            Concrete::List(element) => Box::new([*element]),
            Concrete::Map { key, value } => Box::new([*key, *value]),
            Concrete::Future(value, error) => Box::new([*value, *error]),
            Concrete::Int
            | Concrete::Bigint
            | Concrete::Float
            | Concrete::String
            | Concrete::Bool
            | Concrete::Null
            | Concrete::Uint8Array
            | Concrete::Enum(_)
            | Concrete::Tuple(_)
            | Concrete::Function { .. }
            | Concrete::Type
            | Concrete::Resource
            | Concrete::PromptAst
            | Concrete::Never => Box::new([]),
        })
    }

    fn event_source_location_for_line_entry(
        entry: &bytecode::LineTableEntry,
    ) -> VmEventSourceLocation {
        VmEventSourceLocation {
            file_id: entry.span.file_id.as_u32(),
            line: u32::try_from(entry.line).unwrap_or(u32::MAX),
            column: 0,
            start_offset: u32::from(entry.span.range.start()),
            end_offset: u32::from(entry.span.range.end()),
        }
    }

    fn host_closure_call_sysop(
        &mut self,
        closure_ptr: HeapPtr,
        user_args: Vec<Value>,
        trace: Option<CallTrace>,
    ) -> VmExecState {
        self.pending_host_trace = trace;
        let (arity, ret_ty, throws_ty, params) = match self.get_object(closure_ptr) {
            Object::HostClosure(hc) => (
                hc.arity,
                hc.ret_ty.as_ref().clone(),
                hc.throws_ty.as_ref().clone(),
                hc.params.as_ref().clone(),
            ),
            _ => unreachable!("host_closure_call_sysop requires an Object::HostClosure"),
        };
        debug_assert_eq!(
            user_args.len(),
            arity,
            "HostClosure call: drained {} args but declared arity is {arity}",
            user_args.len(),
        );
        let mut positional: Vec<Value> = Vec::new();
        let mut optional: IndexMap<bex_vm_types::BexStr, Value> = IndexMap::new();
        for (i, val) in user_args.into_iter().enumerate() {
            match params.get(i) {
                Some(p) if p.is_optional() => {
                    if val.is_omitted() {
                        continue;
                    }
                    let name = p
                        .name
                        .as_ref()
                        .map(|n| n.as_str().to_string())
                        .unwrap_or_else(|| format!("arg{i}"));
                    optional.insert(bex_vm_types::BexStr::from(name), val);
                }
                _ => positional.push(val),
            }
        }
        let positional_ptr = self
            .tlab
            .alloc_array(bex_vm_types::RealizedTy::unknown(), positional);
        let optional_ptr = self.tlab.alloc_map(
            bex_vm_types::RealizedTy::string(),
            bex_vm_types::RealizedTy::unknown(),
            optional,
        );
        let args_array_ptr = self.tlab.alloc_array(
            bex_vm_types::RealizedTy::unknown(),
            vec![Value::object(positional_ptr), Value::object(optional_ptr)],
        );
        let ret_ty_ptr = self.alloc_type(bex_vm_types::types::TypeValue::new(ret_ty.clone()));
        let throws_ty_ptr = self.alloc_type(bex_vm_types::types::TypeValue::new(throws_ty.clone()));
        VmExecState::SysOp {
            operation: bex_vm_types::SysOp::BamlHostCallHostValue,
            args: vec![
                Value::object(closure_ptr),
                Value::object(args_array_ptr),
                Value::object(ret_ty_ptr),
                Value::object(throws_ty_ptr),
            ],
            return_type: ret_ty,
            throws_type: throws_ty,
        }
    }

    pub fn take_host_call_options(&mut self) -> bex_vm_types::trace::HostCallOptions {
        let Some(trace) = self.pending_host_trace.take() else {
            return bex_vm_types::trace::HostCallOptions::default();
        };
        bex_vm_types::trace::HostCallOptions {
            options: bex_vm_types::trace::TraceOptionsData {
                mode: trace.telemetry.mode,
                inputs: trace.telemetry.inputs,
                output: trace.telemetry.output,
                error: trace.telemetry.error,
                context: trace.context,
            },
            reserved_id: trace.telemetry.reserved_id,
        }
    }

    fn dispatch_sysop_yield(&mut self, callee_fn_ptr: HeapPtr) -> Result<VmExecState, VmError> {
        let (sys_op, arity, return_type, throws_type) = {
            let obj = self.get_object(callee_fn_ptr);
            let Object::Function(f) = obj else {
                return Err(VmInternalError::TypeError {
                    expected: FunctionType::SysOp.into(),
                    got: ObjectType::of(obj).into(),
                }
                .into());
            };
            let FunctionKind::SysOp(sys_op) = f.kind else {
                return Err(VmInternalError::TypeError {
                    expected: FunctionType::SysOp.into(),
                    got: FunctionType::from(&f.kind).into(),
                }
                .into());
            };
            let realize = |template: &bex_vm_types::TyTemplate, what: &str| {
                template
                    .substitute(&[], self)
                    .map_err(|e| VmInternalError::TypeSubstitution {
                        message: format!(
                            "sys-op `{sys_op}` has a {what} type that does not realize: {e}"
                        ),
                    })
            };
            let return_type = realize(&f.return_type, "return")?;
            let throws_type = realize(&f.throws_type, "throws")?;
            (sys_op, f.arity, return_type, throws_type)
        };
        let args_offset = self
            .stack
            .len()
            .checked_sub(arity)
            .ok_or(VmInternalError::NotEnoughItemsOnStack(arity))?;
        let args_offset = StackIndex::from_raw(args_offset);
        let call_args: Vec<Value> = self.stack.drain(args_offset..).collect();

        Ok(VmExecState::SysOp {
            operation: sys_op,
            args: call_args,
            return_type,
            throws_type,
        })
    }

    #[inline(never)]
    fn enter_indirect_bytecode_call(
        &mut self,
        callee_ptr: HeapPtr,
        frame_idx: usize,
        caller: &'static Function,
    ) -> Result<Option<&'static Function>, VmError> {
        if self.pending_call_trace.is_some() || !self.pending_call_type_args.is_empty() {
            return Ok(None);
        }
        let (callee, callee_fn_ptr, captured_type_args) = match unsafe { callee_ptr.get() } {
            Object::Function(callee) => (callee, callee_ptr, &[][..]),
            Object::Closure(closure) => match unsafe { closure.function.get() } {
                Object::Function(callee) => {
                    (callee, closure.function, &closure.captured_type_args[..])
                }
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        if !matches!(callee.kind, FunctionKind::Bytecode)
            || self.hotswap_redirects(callee)
            || callee.trace_passthrough
            || callee
                .bytecode
                .compact
                .as_ref()
                .is_none_or(|code| code.trace_hook_finish_pc.is_some())
            || Self::recorded_call_layout(caller, self.cur_pc)
                .is_some_and(|layout| !callee.argument_layout_is(layout))
        {
            return Ok(None);
        }

        let _popped_callee = self.stack.ensure_pop();
        #[expect(clippy::unnecessary_lazy_evaluations)]
        let locals_offset = StackIndex::from_raw(
            self.stack
                .len()
                .checked_sub(callee.arity)
                .ok_or_else(|| VmInternalError::NotEnoughItemsOnStack(callee.arity))?,
        );
        let Frame::Bytecode(caller_frame) = &mut self.frames[frame_idx] else {
            verifier_unreachable!()
        };
        caller_frame.faulting_pc = self.cur_pc;
        self.reserve_call_frame()?;
        let room = self.reserve_frame_room(callee)?;
        let context = self.dispatch_frame_context(frame_idx).clone();
        if let Some(telemetry) = &mut self.telemetry {
            telemetry.set_context(context.clone());
        }
        let frame_telemetry = if self.telemetry.is_some() {
            self.enter_indirect_bytecode_telemetry(
                frame_idx,
                callee,
                callee_fn_ptr,
                locals_offset,
                captured_type_args,
            )
        } else {
            None
        };
        self.frames.push_reserved_with(|| {
            Frame::Bytecode(BytecodeFrame {
                function: callee_ptr,
                instruction_ptr: 0,
                locals_offset,
                type_args: captured_type_args.to_vec().into(),
                faulting_pc: 0,
                telemetry: frame_telemetry,
                context,
                room,
            })
        });
        if callee.real_local_count != 0 {
            let new_len = self.stack.len() + callee.real_local_count;
            self.resize_stack(new_len, Value::NULL)?;
        }
        Ok(Some(callee))
    }

    #[inline(never)]
    fn enter_cached_virtual_call(
        &mut self,
        [nargs, ntypeargs, self_arg]: [usize; 3],
        frame_idx: usize,
        caller: &'static Function,
        runtime_package: HeapPtr,
        return_pc: usize,
    ) -> Result<Option<&'static Function>, VmError> {
        if ntypeargs != 0
            || self.telemetry.is_some()
            || self.pending_call_trace.is_some()
            || !self.pending_call_type_args.is_empty()
        {
            return Ok(None);
        }
        let len = self.stack.len();
        let Some(args_offset) = len.checked_sub(nargs + 2) else {
            return Ok(None);
        };
        let receiver = self.stack[StackIndex::from_raw(args_offset + self_arg)];
        let Some(iface_ptr) = self.stack[StackIndex::from_raw(len - 2)].as_object_ptr() else {
            return Ok(None);
        };
        if !matches!(self.get_object(iface_ptr), Object::Type(_)) {
            return Ok(None);
        }
        let Some(identity) = self.static_cache_identity(caller, runtime_package, frame_idx) else {
            return Ok(None);
        };
        let pc = self.cur_pc;
        let receiver_addr = receiver
            .as_object_ptr()
            .map_or(0, |ptr| ptr.as_ptr() as usize);
        let iface_addr = iface_ptr.as_ptr() as usize;
        let slot = ((identity >> 4) ^ pc) & (VIRTUAL_CALL_MEMO_SLOTS - 1);
        let memo = &mut self.virtual_call_memo[slot];
        let same_site = memo.caller == identity && memo.pc == pc;
        let (callee_ptr, shared) = if same_site
            && memo.receiver == receiver_addr
            && memo.iface == iface_addr
        {
            memo.answered = true;
            let entry = memo.entry;
            let Some((_, target)) = self.static_virtual_call_cache.get_index(entry) else {
                verifier_unreachable!()
            };
            (target.callee.ptr(), target.shared_frame_type_args.clone())
        } else {
            let remember = if same_site && !memo.answered {
                memo.passed_over += 1;
                memo.passed_over >= VIRTUAL_CALL_MEMO_RETRY
            } else {
                true
            };
            let mut scratch = None;
            let Some(query) =
                self.virtual_site_query(Some(identity), receiver, iface_ptr, &mut scratch)
            else {
                return Ok(None);
            };
            let remember = remember && matches!(query.receiver, VirtualReceiverQuery::Class { .. });
            let Some((entry, _, target)) = self.static_virtual_call_cache.get_full(&query) else {
                return Ok(None);
            };
            if target.arg_count != Some(nargs)
                || (!target.frame_type_args.is_empty() && target.shared_frame_type_args.is_none())
                || !Self::enters_as_plain_bytecode(target.callee.ptr(), nargs)
            {
                return Ok(None);
            }
            let found = (target.callee.ptr(), target.shared_frame_type_args.clone());
            if remember {
                self.virtual_call_memo[slot] = VirtualCallMemo {
                    caller: identity,
                    pc,
                    receiver: receiver_addr,
                    iface: iface_addr,
                    entry,
                    answered: false,
                    passed_over: 0,
                };
            }
            found
        };
        let type_args = shared.map_or_else(FrameTypeArgs::default, FrameTypeArgs::shared);
        let Object::Function(callee) = (unsafe { callee_ptr.get() }) else {
            verifier_unreachable!()
        };
        if self.hotswap_redirects(callee) {
            return Ok(None);
        }

        self.stack.truncate(len - 2);
        let Frame::Bytecode(caller_frame) = &mut self.frames[frame_idx] else {
            verifier_unreachable!()
        };
        caller_frame.instruction_ptr = return_pc;
        caller_frame.faulting_pc = self.cur_pc;
        self.reserve_call_frame()?;
        let room = self.reserve_frame_room(callee)?;
        let context = self.dispatch_frame_context(frame_idx).clone();
        self.frames.push_reserved_with(|| {
            Frame::Bytecode(BytecodeFrame {
                function: callee_ptr,
                instruction_ptr: 0,
                locals_offset: StackIndex::from_raw(args_offset),
                type_args,
                faulting_pc: 0,
                telemetry: None,
                context,
                room,
            })
        });
        if callee.real_local_count != 0 {
            let new_len = self.stack.len() + callee.real_local_count;
            self.resize_stack(new_len, Value::NULL)?;
        }
        Ok(Some(callee))
    }

    fn enters_as_plain_bytecode(callee_ptr: HeapPtr, nargs: usize) -> bool {
        let Object::Function(callee) = (unsafe { callee_ptr.get() }) else {
            return false;
        };
        matches!(callee.kind, FunctionKind::Bytecode)
            && !callee.trace_passthrough
            && callee.arity == nargs
            && callee
                .bytecode
                .compact
                .as_ref()
                .is_some_and(|code| code.trace_hook_finish_pc.is_none())
    }

    fn shareable_frame_type_args(
        &self,
        args: &[bex_vm_types::RealizedTy],
    ) -> Option<Arc<[bex_vm_types::RealizedTy]>> {
        if args.is_empty() {
            return None;
        }
        let mut runtime = false;
        for ty in args {
            ty.visit_heads(&mut |head| {
                runtime |= head.is_resolved() && !self.heap.is_compile_time_ptr(head.ptr());
            });
        }
        (!runtime).then(|| Arc::from(args))
    }

    #[inline(never)]
    fn enter_indirect_bytecode_telemetry(
        &mut self,
        frame_idx: usize,
        callee: &Function,
        callee_fn_ptr: HeapPtr,
        locals_offset: StackIndex,
        carried: &[bex_vm_types::RealizedTy],
    ) -> Option<FrameTelemetry> {
        let caller = self.bytecode_caller(frame_idx);
        let actual_caller = self
            .visible_bytecode_caller(frame_idx)
            .and_then(|at| self.frame_identity(at));
        let caller_is_observed = self.frame_receipt(caller).is_some();
        let caller_pc = self.caller_pc(caller, frame_idx, self.cur_pc);
        let args = &self.stack.as_slice()
            [locals_offset.raw()..locals_offset.raw().saturating_add(callee.arity)];
        self.telemetry.as_mut().and_then(|telemetry| unsafe {
            telemetry.enter_bytecode_with_trace(
                callee,
                callee_fn_ptr,
                actual_caller,
                caller_pc,
                caller_is_observed,
                args,
                None,
                CallTypeArgs {
                    carried,
                    passed: &[],
                },
                |caller, callee, late| {
                    Self::register_call_path_functions(&self.heap, caller, callee, late)
                },
            )
        })
    }

    fn execute_call_from_locals_offset(
        &mut self,
        callee_ptr: HeapPtr,
        locals_offset: StackIndex,
        arg_count: usize,
        frame_idx: &mut usize,
        function: &mut &'static Function,
    ) -> Result<Option<VmExecState>, VmError> {
        let trace = self.pending_call_trace.take();
        let thread_local = std::mem::take(&mut self.thread_local_call);
        let passes_type_args = std::mem::take(&mut self.pending_call_passes_type_args);
        let call_site = self.cur_pc;

        if let Some(Frame::Bytecode(bf)) = self.frames.get_mut(*frame_idx) {
            bf.faulting_pc = call_site;
        }

        let callee_object: &'static Object = unsafe { callee_ptr.get() };

        if matches!(callee_object, Object::HostClosure(_)) {
            let user_args: Vec<Value> = self.stack.drain(locals_offset..).collect();
            let state = self.host_closure_call_sysop(callee_ptr, user_args, trace);
            return Ok(Some(state));
        }

        let carried_type_args: &[bex_vm_types::RealizedTy] = match callee_object {
            Object::Closure(c) => &c.captured_type_args,
            Object::BoundMethod(bm) => &bm.type_args,
            Object::GenericFunction(gf) => &gf.type_args,
            _ => &[],
        };

        let callee_ptr = if self.hotswap_enabled {
            self.hotswap_entry(callee_ptr)
        } else {
            callee_ptr
        };
        let callee_object: &'static Object = unsafe { callee_ptr.get() };

        let (callee, callee_fn_ptr) = match callee_object {
            Object::Function(f) => (f, callee_ptr),
            Object::Closure(c) => {
                let func_obj: &'static Object = unsafe { c.function.get() };
                match func_obj {
                    Object::Function(f) => (f, c.function),
                    _ => {
                        return Err(VmInternalError::TypeError {
                            expected: FunctionType::Callable.into(),
                            got: ObjectType::of(func_obj).into(),
                        }
                        .into());
                    }
                }
            }
            Object::BoundMethod(bm) => {
                let func_obj: &'static Object = unsafe { bm.function.get() };
                match func_obj {
                    Object::Function(f) => (f, bm.function),
                    _ => {
                        return Err(VmInternalError::TypeError {
                            expected: FunctionType::Callable.into(),
                            got: ObjectType::of(func_obj).into(),
                        }
                        .into());
                    }
                }
            }
            Object::GenericFunction(gf) => {
                let func_ptr = self.generic_function_authored_ptr(gf)?;
                let func_obj: &'static Object = unsafe { func_ptr.get() };
                match func_obj {
                    Object::Function(f) => (f, func_ptr),
                    _ => {
                        return Err(VmInternalError::TypeError {
                            expected: FunctionType::Callable.into(),
                            got: ObjectType::of(func_obj).into(),
                        }
                        .into());
                    }
                }
            }
            other => {
                return Err(VmInternalError::TypeError {
                    expected: FunctionType::Callable.into(),
                    got: ObjectType::of(other).into(),
                }
                .into());
            }
        };

        let callee_arity = callee.arity;
        let callee_kind = callee.kind;
        if trace
            .as_ref()
            .and_then(|trace| trace.reservation.as_ref())
            .is_some_and(bex_vm_types::trace::ReservedSpanData::is_forwarded_claim)
            && !callee.trace_passthrough
        {
            return Err(self.trace_attachment_error(
                "reservation claim can only continue into a pass-through function",
            ));
        }
        if trace.is_some() && !matches!(callee_kind, FunctionKind::Bytecode) {
            return Err(self.trace_attachment_error(
                "$trace is not supported on native functions or system operations",
            ));
        }
        if arg_count != callee_arity {
            return Err(VmInternalError::InvalidArgumentCount {
                expected: callee_arity,
                got: arg_count,
            }
            .into());
        }
        match callee_kind {
            FunctionKind::Native(func_ptr, local) => {
                let func_ptr = match local {
                    Some(local) if thread_local => local,
                    _ => func_ptr,
                };
                let func = unsafe { std::mem::transmute::<*const (), NativeFunction>(func_ptr) };

                let args: SmallVec<[Value; 4]> = self.stack.drain(locals_offset..).collect();

                let restore_pending = !carried_type_args.is_empty();
                if restore_pending {
                    self.save_call_type_args(carried_type_args.to_vec());
                }
                let native_result = func(self, &args);
                if restore_pending {
                    self.restore_call_type_args();
                }
                self.settle();

                match native_result {
                    NativeCallResult::Done(v) => {
                        self.push_stack(v)?;
                    }
                    other => {
                        return self.finish_native_call(other, callee_ptr, frame_idx, function);
                    }
                }
            }

            FunctionKind::Bytecode => {
                self.reserve_call_frame()?;
                let room = self.reserve_frame_room(callee)?;
                let hooked = callee
                    .bytecode
                    .compact
                    .as_ref()
                    .is_some_and(|code| code.trace_hook_finish_pc.is_some());
                let caller_pc = if hooked {
                    self.caller_pc(self.bytecode_caller(*frame_idx), *frame_idx, call_site)
                } else {
                    0
                };
                let inherited = self.current_context();
                let context = (!hooked)
                    .then_some(trace.as_ref())
                    .flatten()
                    .as_ref()
                    .and_then(|trace| trace.context.as_deref())
                    .map_or_else(|| inherited.clone(), |patch| inherited.with_patch(patch));
                if let Some(telemetry) = &mut self.telemetry {
                    telemetry.set_context(context.clone());
                }
                let frame_telemetry = if !hooked && self.telemetry.is_some() {
                    let caller = self.bytecode_caller(*frame_idx);
                    let actual_caller = self
                        .visible_bytecode_caller(*frame_idx)
                        .and_then(|at| self.frame_identity(at));
                    let caller_is_observed = self.frame_receipt(caller).is_some();
                    let caller_pc = self.caller_pc(caller, *frame_idx, call_site);
                    let args = &self.stack.as_slice()
                        [locals_offset.raw()..locals_offset.raw().saturating_add(arg_count)];
                    let type_args = CallTypeArgs {
                        carried: carried_type_args,
                        passed: if passes_type_args {
                            &self.pending_call_type_args
                        } else {
                            &[]
                        },
                    };
                    self.telemetry.as_mut().and_then(|telemetry| unsafe {
                        telemetry.enter_bytecode_with_trace(
                            callee,
                            callee_fn_ptr,
                            actual_caller,
                            caller_pc,
                            caller_is_observed,
                            args,
                            trace.as_ref().map(|trace| trace.telemetry),
                            type_args,
                            |caller, callee, late| {
                                Self::register_call_path_functions(&self.heap, caller, callee, late)
                            },
                        )
                    })
                } else {
                    None
                };
                if !hooked && callee.trace_passthrough {
                    self.hold_trace(self.frames.len(), trace.clone().unwrap_or_default());
                }
                if hooked {
                    self.pending_trace_hooks.push(PendingTraceHook {
                        frame: self.frames.len(),
                        caller: self.visible_bytecode_caller(*frame_idx),
                        caller_pc,
                        trace,
                        evaluating: false,
                    });
                }
                self.frames.push_reserved_with(|| {
                    Frame::Bytecode(BytecodeFrame {
                        function: callee_ptr,
                        instruction_ptr: 0,
                        locals_offset,
                        type_args: carried_type_args.to_vec().into(),
                        faulting_pc: 0,
                        telemetry: frame_telemetry,
                        context,
                        room,
                    })
                });
                *frame_idx = self.frames.len() - 1;

                *function = callee;

                let new_len = self.stack.len() + callee.real_local_count;
                self.resize_stack(new_len, Value::NULL)?;
            }

            FunctionKind::SysOp(_) => {
                debug_assert_eq!(
                    self.stack.len().checked_sub(callee_arity),
                    Some(locals_offset.raw()),
                    "sysop dispatch: args must be the top {callee_arity} stack slots \
                     (len {}, locals_offset {})",
                    self.stack.len(),
                    locals_offset.raw(),
                );
                debug_assert!(
                    carried_type_args.is_empty(),
                    "sysop dispatch received type args, which it cannot thread to the op",
                );
                let state = self.dispatch_sysop_yield(callee_fn_ptr)?;
                return Ok(Some(state));
            }

            FunctionKind::NativeUnresolved => {
                let callee_name = callee.name();
                panic!(
                    "Unresolved native function '{callee_name}' - did you forget to call attach_builtins()?"
                );
            }
        }

        if self.should_early_yield() {
            return Ok(Some(VmExecState::EarlyYield));
        }
        Ok(None)
    }

    fn finish_native_call(
        &mut self,
        native_result: NativeCallResult,
        callee_ptr: HeapPtr,
        frame_idx: &mut usize,
        function: &mut &'static Function,
    ) -> Result<Option<VmExecState>, VmError> {
        match native_result {
            NativeCallResult::Done(v) => {
                self.push_stack(v)?;
                Ok(None)
            }
            NativeCallResult::Error(e) => Err(self.native_error_to_vm_error(e)),
            NativeCallResult::YieldToCall {
                callee,
                args: mut callback_args,
                type_args: callback_type_args,
                continuation,
            } => {
                self.reserve_call_frame()?;
                self.frames.push_reserved(Frame::Native(NativeFrame {
                    function: callee_ptr,
                    continuation,
                    bytecode_caller: self.bytecode_caller(*frame_idx),
                }));

                let real_callee = self.resolve_bound_method_callee(callee, &mut callback_args)?;

                let arg_count = callback_args.len();
                let cb_locals = StackIndex::from_raw(self.stack.len());
                self.extend_stack(callback_args)?;

                let result = self.execute_call_from_locals_offset_with_type_args(
                    real_callee,
                    cb_locals,
                    arg_count,
                    CallOptions {
                        type_args: &callback_type_args,
                    },
                    frame_idx,
                    function,
                );

                if !self.frames.is_empty() {
                    *frame_idx = self.frames.len() - 1;
                }

                result
            }
            NativeCallResult::Park {
                state,
                continuation,
            } => {
                self.reserve_call_frame()?;
                self.frames.push_reserved(Frame::Native(NativeFrame {
                    function: callee_ptr,
                    continuation,
                    bytecode_caller: self.bytecode_caller(*frame_idx),
                }));
                self.push_stack(Value::NULL)?;
                if matches!(state, VmExecState::AwaitAny(_)) {
                    self.begin_telemetry_wait(*frame_idx);
                }
                Ok(Some(state))
            }
        }
    }

    #[inline(never)]
    fn call_native_direct(
        &mut self,
        callee_value: Value,
        thread_local: bool,
        ntypeargs: usize,
        frame_idx: &mut usize,
        function: &mut &'static Function,
        return_pc: usize,
    ) -> Result<NativeDirect, VmError> {
        let Some(callee_ptr) = callee_value.as_object_ptr() else {
            return Ok(NativeDirect::NotTaken);
        };
        let Object::Function(callee) = (unsafe { callee_ptr.get() }) else {
            return Ok(NativeDirect::NotTaken);
        };
        let FunctionKind::Native(native, local) = callee.kind else {
            return Ok(NativeDirect::NotTaken);
        };
        if self.pending_call_trace.is_some() || !self.pending_call_type_args.is_empty() {
            return Ok(NativeDirect::NotTaken);
        }
        if Self::recorded_call_layout(function, self.cur_pc)
            .is_some_and(|layout| !callee.argument_layout_is(layout))
        {
            return Ok(NativeDirect::NotTaken);
        }
        let operand_count = callee.arity + ntypeargs;
        let type_start = self
            .stack
            .len()
            .checked_sub(operand_count)
            .ok_or(VmInternalError::NotEnoughItemsOnStack(operand_count))?;
        self.thread_local_call = false;

        let Frame::Bytecode(caller) = &mut self.frames[*frame_idx] else {
            verifier_unreachable!()
        };
        caller.instruction_ptr = return_pc;
        caller.faulting_pc = self.cur_pc;

        if ntypeargs != 0 {
            let mut type_args = std::mem::take(&mut self.pending_call_type_args);
            for slot in type_start..type_start + ntypeargs {
                let value = self.stack[StackIndex::from_raw(slot)];
                let ty = match value.as_object_ptr().map(|ptr| self.get_object(ptr)) {
                    Some(Object::Type(type_value)) => type_value.ty.clone(),
                    _ => self.type_operand_value(value)?.ty,
                };
                type_args.push(ty);
            }
            self.pending_call_type_args = type_args;
        }

        let args: SmallVec<[Value; 4]> = self.stack.as_slice()[type_start + ntypeargs..]
            .iter()
            .copied()
            .collect();
        self.stack.truncate(type_start);

        let func_ptr = match local {
            Some(local) if thread_local => local,
            _ => native,
        };
        let func = unsafe { std::mem::transmute::<*const (), NativeFunction>(func_ptr) };
        let native_result = func(self, &args);
        self.pending_call_type_args.clear();
        self.settle();

        match native_result {
            NativeCallResult::Done(value) => {
                self.push_stack(value)?;
                Ok(NativeDirect::Ran(
                    self.should_early_yield().then_some(VmExecState::EarlyYield),
                ))
            }
            other => self
                .finish_native_call(other, callee_ptr, frame_idx, function)
                .map(NativeDirect::Ran),
        }
    }

    fn native_error_to_vm_error(&mut self, err: VmRustFnError) -> VmError {
        match err {
            VmRustFnError::Panic(panic) => {
                VmError::thrown_fresh(self.panic_to_exception_value(panic))
            }
            VmRustFnError::BamlError(err) => {
                VmError::thrown_fresh(self.error_to_exception_value(err))
            }
            VmRustFnError::InternalError(err) => VmError::InternalError(err),
            VmRustFnError::Thrown { value, throw_kind } => VmError::Thrown(VmThrown {
                value,
                throw_kind,
                context: None,
            }),
        }
    }

    fn execute_call_from_locals_offset_with_type_args(
        &mut self,
        callee_ptr: HeapPtr,
        locals_offset: StackIndex,
        arg_count: usize,
        options: CallOptions<'_>,
        frame_idx: &mut usize,
        function: &mut &'static Function,
    ) -> Result<Option<VmExecState>, VmError> {
        self.execute_call_from_locals_offset_with_owned_type_args(
            callee_ptr,
            locals_offset,
            arg_count,
            options.type_args.to_vec(),
            frame_idx,
            function,
        )
    }

    fn execute_call_from_locals_offset_with_owned_type_args(
        &mut self,
        callee_ptr: HeapPtr,
        locals_offset: StackIndex,
        arg_count: usize,
        type_args: Vec<bex_vm_types::RealizedTy>,
        frame_idx: &mut usize,
        function: &mut &'static Function,
    ) -> Result<Option<VmExecState>, VmError> {
        let passes_type_args = !type_args.is_empty();
        self.save_call_type_args(type_args);
        let frames_before = self.frames.len();
        self.pending_call_passes_type_args = passes_type_args;
        let result = self.execute_call_from_locals_offset(
            callee_ptr,
            locals_offset,
            arg_count,
            frame_idx,
            function,
        );
        if !self.pending_call_type_args.is_empty()
            && self.frames.len() == frames_before + 1
            && *frame_idx == frames_before
            && let Some(Frame::Bytecode(frame)) = self.frames.get_mut(frames_before)
        {
            if frame.type_args.is_empty() {
                frame.type_args = std::mem::take(&mut self.pending_call_type_args).into();
            } else {
                frame
                    .type_args
                    .to_mut()
                    .extend_from_slice(&self.pending_call_type_args);
            }
        }
        self.restore_call_type_args();
        result
    }

    #[inline]
    fn seed_frame_type_args(
        frame: &[bex_vm_types::RealizedTy],
        method: Option<&TakenTypeArgs>,
    ) -> Vec<bex_vm_types::RealizedTy> {
        let method = method.map_or(&[][..], |method| &method.tys[..]);
        let mut type_args = Vec::with_capacity(frame.len() + method.len());
        type_args.extend_from_slice(frame);
        type_args.extend_from_slice(method);
        type_args
    }

    fn init_spread(
        &mut self,
        dest_value: Value,
        source_value: Value,
        field_copy_set: &bytecode::FieldCopySet,
    ) -> Result<(), VmError> {
        let mut copied_fields = Vec::with_capacity(field_copy_set.fields.len());
        for copy in &field_copy_set.fields {
            self.checked_field(dest_value, copy.dest)?;
            let value = self.load_instance_field(source_value, copy.source, false)?;
            copied_fields.push((copy.dest, value));
        }
        for (dest_field, value) in copied_fields {
            self.store_instance_field(dest_value, dest_field, value, false)?;
        }
        Ok(())
    }

    fn alloc_initialized_instance(
        &mut self,
        plan: &bytecode::ClassInitPlan,
    ) -> Result<Value, VmError> {
        let class_ptr = self.idx_to_ptr(plan.class_obj);
        if !matches!(self.get_object(class_ptr), Object::Class(_)) {
            return Err(VmInternalError::TypeError {
                expected: ObjectType::Class.into(),
                got: ObjectType::of(self.get_object(class_ptr)).into(),
            }
            .into());
        }
        let field_value_count = plan.fields.len();
        let ntypeargs = plan.ntypeargs as usize;
        let total_inputs = field_value_count + ntypeargs;
        let base = self
            .stack
            .len()
            .checked_sub(total_inputs)
            .ok_or(VmInternalError::NotEnoughItemsOnStack(total_inputs))?;

        let class_type_args: Box<[bex_vm_types::RealizedTy]> = if ntypeargs == 0 {
            Box::default()
        } else {
            self.take_type_args(base + field_value_count, ntypeargs)?
                .tys
                .into()
        };
        let values: Vec<Value> = self.stack.drain(StackIndex::from_raw(base)..).collect();

        let instance = self.tlab.alloc_instance_zeroed(class_ptr, class_type_args);
        for (&field, value) in plan.fields.iter().zip(values) {
            instance
                .store_relaxed(field, value)
                .map_err(|mismatch| self.slot_kind_error(mismatch))?;
        }
        Ok(Value::object(self.tlab.instance_ptr(instance)))
    }

    #[inline]
    unsafe fn load_function(&self, frame_idx: usize) -> Result<&'static Function, VmInternalError> {
        unsafe { self.load_callable(self.frames[frame_idx].function()) }
    }

    #[inline]
    pub(crate) unsafe fn load_callable(
        &self,
        ptr: HeapPtr,
    ) -> Result<&'static Function, VmInternalError> {
        let obj: &'static Object = unsafe { ptr.get() };
        match obj {
            Object::Function(f) => Ok(f),
            Object::Closure(closure) => {
                let func_obj: &'static Object = unsafe { closure.function.get() };
                func_obj.as_function()
            }
            Object::BoundMethod(bm) => {
                let func_obj: &'static Object = unsafe { bm.function.get() };
                func_obj.as_function()
            }
            Object::GenericFunction(gf) => {
                let func_ptr = self.generic_function_authored_ptr(gf)?;
                let func_obj: &'static Object = unsafe { func_ptr.get() };
                func_obj.as_function()
            }
            _ => Err(VmInternalError::TypeError {
                expected: FunctionType::Callable.into(),
                got: ObjectType::of(obj).into(),
            }),
        }
    }

    unsafe fn register_call_path_functions(
        heap: &BexHeap,
        caller: Option<HeapPtr>,
        callee: HeapPtr,
        late: &mut crate::telemetry::LateDefinitions,
    ) -> (Option<btel_types::FunctionId>, btel_types::FunctionId) {
        let mut register = |ptr: HeapPtr| unsafe { Self::register_defining(heap, ptr, late) };
        let caller = caller.and_then(&mut register);
        let callee = register(callee).expect("observed callee must support telemetry");
        (caller, callee)
    }

    unsafe fn register_defining(
        heap: &BexHeap,
        ptr: HeapPtr,
        late: &mut crate::telemetry::LateDefinitions,
    ) -> Option<btel_types::FunctionId> {
        let id = unsafe { heap.register_telemetry_function(ptr) }?;
        if !heap.is_compile_time_ptr(ptr) {
            late.define(id, || {
                let Object::Function(function) = (unsafe { ptr.get() }) else {
                    return None;
                };
                function.runtime_metadata()
            });
        }
        Some(id)
    }

    pub(crate) unsafe fn define_telemetry_function(
        &mut self,
        ptr: HeapPtr,
    ) -> Option<btel_types::FunctionId> {
        let heap = &self.heap;
        match &mut self.telemetry {
            Some(state) => {
                state.define_late(|late| unsafe { Self::register_defining(heap, ptr, late) })
            }
            None => unsafe { heap.register_telemetry_function(ptr) },
        }
    }

    fn frame_function_identity(&self, frame_idx: usize) -> Option<HeapPtr> {
        self.callable_function_identity(self.frames.get(frame_idx)?.function())
    }

    pub(crate) fn callable_function_identity(&self, ptr: HeapPtr) -> Option<HeapPtr> {
        match unsafe { ptr.get() } {
            Object::Function(function) => function.telemetry_function_id.map(|_| ptr),
            Object::Closure(closure) => Some(closure.function),
            Object::BoundMethod(method) => Some(method.function),
            Object::GenericFunction(function) => self.generic_function_authored_ptr(function).ok(),
            _ => None,
        }
    }

    fn complete_bytecode_invocation(
        &mut self,
        frame_idx: usize,
        outcome: InvocationOutcome,
        value: Option<Value>,
    ) {
        self.end_manual_activation(frame_idx);
        let telemetry = match self.frames.get_mut(frame_idx) {
            Some(Frame::Bytecode(frame)) => frame.telemetry.take(),
            _ => None,
        };
        let Some(telemetry) = telemetry else {
            self.restore_caller_context(frame_idx);
            return;
        };
        let function = unsafe { self.load_function(frame_idx) }
            .expect("bytecode frame must retain its function through completion");
        self.complete_bytecode_invocation_with_function(
            frame_idx, function, telemetry, outcome, value,
        );
    }

    fn complete_unwound_frame(
        &mut self,
        frame: usize,
        function: &Function,
        outcome: InvocationOutcome,
        value: Value,
        evidence: Option<&mut error_evidence::UnwindEvidence>,
    ) {
        self.end_manual_activation(frame);
        let telemetry = match &mut self.frames[frame] {
            Frame::Bytecode(frame) => frame.telemetry.take(),
            Frame::Native(_) => None,
        };
        let Some(telemetry) = telemetry else {
            self.restore_caller_context(frame);
            return;
        };
        let exited_at = evidence.map(|evidence| {
            if evidence.holds_raise()
                && (telemetry.is_span()
                    || function.telemetry_policy_id.load() != btel_types::TelemetryPolicyId::NONE)
            {
                self.release_held_raise(evidence);
            }
            evidence.raised_at()
        });
        let state = self
            .telemetry
            .as_mut()
            .expect("observed invocation has telemetry");
        if let Frame::Bytecode(frame) = &self.frames[frame] {
            state.set_context(frame.context.clone());
        }
        unsafe {
            match exited_at {
                Some(exited_at) => state.complete_invocation_at(
                    telemetry,
                    function,
                    outcome,
                    Some(value),
                    exited_at,
                ),
                None => state.complete_invocation(telemetry, function, outcome, Some(value)),
            }
        }
        self.restore_caller_context(frame);
    }

    #[allow(clippy::inline_always, reason = "measured producer return fast path")]
    #[inline(always)]
    fn complete_bytecode_invocation_with_function(
        &mut self,
        frame_idx: usize,
        function: &Function,
        telemetry: FrameTelemetry,
        outcome: InvocationOutcome,
        value: Option<Value>,
    ) {
        self.end_manual_activation(frame_idx);
        let state = self
            .telemetry
            .as_mut()
            .expect("observed invocation has telemetry");
        if let Frame::Bytecode(frame) = &self.frames[frame_idx] {
            state.select_context(&frame.context);
        }
        unsafe {
            self.telemetry
                .as_mut()
                .expect("observed invocation has telemetry")
                .complete_invocation(telemetry, function, outcome, value);
        }
        self.restore_caller_context(frame_idx);
    }

    fn frame_wants_error_capture(&self, frame: usize, function: &Function) -> bool {
        let Some(state) = self.telemetry.as_ref() else {
            return false;
        };
        self.frame_receipt(frame)
            .is_some_and(|telemetry| state.wants_error_capture(&telemetry, function))
    }

    fn error_context_classes_loaded(&self) -> bool {
        [
            ErrorClass::Context,
            ErrorClass::StackTrace,
            ErrorClass::StackFrame,
        ]
        .iter()
        .all(|class| {
            self.error_class_ptrs
                .get(*class as usize)
                .is_some_and(|ptr| !ptr.is_null())
        })
    }

    fn error_context_value(&mut self, error: Value, trace: &[StackFrame], cause: Value) -> Value {
        if self.error_context_classes_loaded() {
            self.alloc_error_context(error, trace, cause)
        } else {
            error
        }
    }

    fn recorded_context(&mut self, context: &mut InFlightContext, error: Value) -> Value {
        match context {
            InFlightContext::Carried(carried) => *carried,
            InFlightContext::Fresh { .. } if !self.error_context_classes_loaded() => error,
            InFlightContext::Fresh { trace, cause } => {
                let built = self.alloc_error_context(error, trace, *cause);
                *context = InFlightContext::Carried(built);
                built
            }
        }
    }

    pub fn record_sysop_time(&mut self, elapsed: ClockDuration) {
        if elapsed == ClockDuration::ZERO {
            return;
        }
        if let Some(telemetry) = self.telemetry.as_mut() {
            telemetry.record_sysop_time(elapsed);
        }
    }

    pub fn open_network_span(
        &mut self,
        request: &sys_types::network::NetworkRequest,
    ) -> Option<btel_types::TelemetryId> {
        self.telemetry.as_ref()?;
        let context = self.current_context().clone();
        let state = self.telemetry.as_mut()?;
        state.set_context(context);
        state.open_network_span(request)
    }

    pub fn complete_network_io(
        &mut self,
        span: btel_types::TelemetryId,
        at: ClockInstant,
        error: Option<&sys_types::network::NetworkError>,
    ) {
        if let Some(state) = self.telemetry.as_mut() {
            state.complete_network_io(span, at, error);
        }
    }

    pub fn network_event(
        &mut self,
        span: btel_types::TelemetryId,
        at: ClockInstant,
        event: &sys_types::network::NetworkEventKind,
    ) {
        if let Some(telemetry) = self.telemetry.as_mut() {
            telemetry.network_event(span, at, event);
        }
    }

    pub fn close_network_span(
        &mut self,
        span: btel_types::TelemetryId,
        at: ClockInstant,
        outcome: InvocationOutcome,
        error: Option<Value>,
        raw_urls: &[&str],
    ) {
        if self.telemetry.is_none() {
            return;
        }
        let error = error.map(|error| self.error_context_value(error, &[], Value::NULL));
        let state = self.telemetry.as_mut().unwrap();
        unsafe { state.close_network_span(span, at, outcome, error, raw_urls) };
    }

    fn name_root_thread(&mut self, callable: HeapPtr) {
        let metadata = self
            .callable_function_identity(callable)
            .and_then(|function| {
                match unsafe { function.get() } {
                    Object::Function(function) => function.runtime_metadata(),
                    _ => None,
                }
            });
        if let (Some(state), Some(metadata)) = (&mut self.telemetry, metadata) {
            state.name_root_thread(&metadata.fqn);
        }
    }

    pub fn set_telemetry_thread_name(&mut self, name: &str) {
        if let Some(telemetry) = self.telemetry.as_mut() {
            telemetry.set_thread_name(name);
        }
    }

    pub(crate) fn is_error_context(&self, value: Value) -> bool {
        self.as_instance(&value).is_ok_and(|instance| {
            self.error_class_ptrs
                .get(ErrorClass::Context as usize)
                .is_some_and(|class| *class == instance.class())
        })
    }

    pub fn telemetry_outcome_for_exception(&self, value: Value) -> InvocationOutcome {
        let Some(ptr) = value.as_object_ptr() else {
            return InvocationOutcome::Errored;
        };
        let Some(class) = self.get_instance(ptr).map(InstanceRef::class) else {
            return InvocationOutcome::Errored;
        };
        let is = |panic: PanicClass| {
            self.panic_class_ptrs
                .get(panic as usize)
                .is_some_and(|panic_class| *panic_class == class)
        };
        if is(PanicClass::Cancelled) || is(PanicClass::Exit) {
            InvocationOutcome::Cancelled
        } else if matches!(self.get_object(class), Object::Class(c) if c.is_panic) {
            InvocationOutcome::Panicked
        } else {
            InvocationOutcome::Errored
        }
    }

    fn bytecode_caller(&self, frame_idx: usize) -> usize {
        let at = match &self.frames[frame_idx] {
            Frame::Bytecode(_) => frame_idx,
            Frame::Native(frame) => self.live_frame(frame.bytecode_caller).unwrap_or(frame_idx),
        };
        if let Some(pending) = self
            .pending_trace_hooks
            .iter()
            .find(|pending| pending.frame == at && pending.evaluating)
        {
            return pending
                .caller
                .and_then(|caller| self.live_frame(caller))
                .unwrap_or(at);
        }
        at
    }

    fn live_frame(&self, frame: usize) -> Option<usize> {
        (frame < self.frames.len()).then_some(frame)
    }

    fn visible_bytecode_caller(&self, frame_idx: usize) -> Option<usize> {
        let at = self.bytecode_caller(frame_idx);
        if let Some(pending) = self
            .pending_trace_hooks
            .iter()
            .find(|pending| pending.frame == at && pending.evaluating)
        {
            return pending.caller.and_then(|caller| self.live_frame(caller));
        }
        Some(at)
    }

    pub(crate) fn frame_identity(&self, frame: usize) -> Option<HeapPtr> {
        self.callable_function_identity(self.frames[frame].function())
    }

    fn frame_is_bytecode(&self, frame: usize) -> bool {
        matches!(self.frames[frame], Frame::Bytecode(_))
    }

    fn frame_receipt(&self, frame: usize) -> Option<FrameTelemetry> {
        match &self.frames[frame] {
            Frame::Bytecode(frame) => frame.telemetry,
            Frame::Native(_) => None,
        }
    }

    #[must_use]
    pub fn live_bytecode_frame(&self) -> Option<usize> {
        self.frames
            .iter()
            .rposition(|frame| matches!(frame, Frame::Bytecode(_)))
    }

    #[must_use]
    pub fn frame_pc(&self, idx: usize, live: Option<usize>) -> Option<usize> {
        let Frame::Bytecode(frame) = &self.frames[idx] else {
            return None;
        };
        Some(if Some(idx) == live {
            self.cur_pc
        } else {
            frame.faulting_pc
        })
    }

    pub fn any_frame_position(&self, mut predicate: impl FnMut(HeapPtr, usize) -> bool) -> bool {
        let live = self.live_bytecode_frame();
        self.frames.iter().enumerate().rev().any(|(idx, frame)| {
            let Frame::Bytecode(frame) = frame else {
                return false;
            };
            let pc = if Some(idx) == live {
                self.cur_pc
            } else {
                frame.faulting_pc
            };
            predicate(frame.function, pc)
        })
    }

    fn caller_pc(&self, caller: usize, frame_idx: usize, call_site: usize) -> u32 {
        let Frame::Bytecode(frame) = &self.frames[caller] else {
            unreachable!("a native continuation retains its bytecode caller");
        };
        let pc = if caller == frame_idx {
            call_site
        } else {
            frame.faulting_pc
        };
        u32::try_from(pc).unwrap_or(u32::MAX)
    }

    pub fn begin_sys_op_telemetry_wait(&mut self) {
        if let Some(frame_idx) = self.frames.len().checked_sub(1) {
            self.begin_telemetry_wait(frame_idx);
        }
    }

    #[allow(clippy::inline_always, reason = "semantic wait producer fast path")]
    #[inline(always)]
    fn begin_telemetry_wait(&mut self, frame_idx: usize) {
        let owner = self.bytecode_caller(frame_idx);
        if self.frame_receipt(owner).is_some()
            || self
                .manual_activations
                .last()
                .is_some_and(|active| active.telemetry.is_some())
        {
            debug_assert!(self.pending_telemetry_wait.is_none());
            self.pending_telemetry_wait = Some((
                owner,
                self.telemetry
                    .as_ref()
                    .expect("observed wait has telemetry")
                    .clock()
                    .read(),
            ));
        }
    }

    pub fn pass_checkpoint(&mut self) {
        self.checkpoint_passed = true;
    }

    pub(crate) fn take_checkpoint_passed(&mut self) -> bool {
        std::mem::take(&mut self.checkpoint_passed)
    }

    pub fn take_telemetry_wait(&mut self) -> Option<(usize, ClockInstant)> {
        self.pending_telemetry_wait.take()
    }

    fn finish_pending_telemetry_wait(&mut self) {
        if let Some((frame_idx, start)) = self.take_telemetry_wait() {
            let elapsed = start.elapsed_until(
                self.telemetry
                    .as_ref()
                    .expect("observed wait has telemetry")
                    .clock()
                    .read(),
            );
            self.record_telemetry_wait(Some(frame_idx), elapsed);
        }
    }

    pub fn record_telemetry_wait(&mut self, frame_idx: Option<usize>, elapsed: ClockDuration) {
        if frame_idx.is_some()
            && let Some(scope) = self
                .manual_activations
                .last()
                .and_then(|active| active.telemetry.as_ref())
        {
            scope.add_await(
                elapsed,
                self.telemetry
                    .as_ref()
                    .expect("active telemetry scope")
                    .clock(),
            );
        }
        if let Some(Frame::Bytecode(owner)) = frame_idx.and_then(|frame| self.frames.get_mut(frame))
            && let Some(telemetry) = &mut owner.telemetry
        {
            telemetry.add_await(elapsed);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline(never)]
    fn flush_telemetry_timing(&mut self) {
        if let Some(telemetry) = self.telemetry.as_mut() {
            telemetry.flush_timing();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn stop_disabled_telemetry(&mut self) {
        if self
            .telemetry
            .as_ref()
            .is_some_and(TelemetryState::is_disabled)
        {
            self.drop_telemetry();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn disable_telemetry(&mut self) {
        if self.telemetry.is_some() {
            self.drop_telemetry();
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn drop_telemetry(&mut self) {
        self.telemetry.take().unwrap().abandon();
        self.pending_telemetry_wait = None;
        for frame in &mut self.frames {
            if let Frame::Bytecode(frame) = frame {
                frame.telemetry = None;
            }
        }
        for active in &mut self.manual_activations {
            active.telemetry = None;
        }
    }

    pub fn mark_telemetry_running(&mut self) {
        if self.telemetry.is_none() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.stop_disabled_telemetry();
        #[cfg(not(target_arch = "wasm32"))]
        let _telemetry_scope = self.telemetry.as_ref().map(TelemetryState::execution_scope);
        self.restamp_entry_as_running();
    }

    fn restamp_entry_as_running(&mut self) {
        let Some(at) = self
            .telemetry
            .as_mut()
            .and_then(TelemetryState::mark_running)
        else {
            return;
        };
        self.restamp_entry(at);
    }

    fn restamp_entry(&mut self, at: btel_types::ClockInstant) {
        for frame in &mut self.frames {
            if let Frame::Bytecode(frame) = frame
                && let Some(telemetry) = &mut frame.telemetry
            {
                telemetry.entered_at = at;
            }
        }
    }

    pub fn finish_telemetry(&mut self, outcome: InvocationOutcome) {
        if self.telemetry.is_none() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        self.stop_disabled_telemetry();
        #[cfg(not(target_arch = "wasm32"))]
        let _telemetry_scope = self.telemetry.as_ref().map(TelemetryState::execution_scope);
        if self.telemetry.is_none() {
            return;
        }
        if let Some(telemetry) = self.telemetry.as_ref().filter(|t| t.is_waiting()) {
            let at = telemetry.clock().read();
            self.restamp_entry(at);
        }
        self.finish_pending_telemetry_wait();
        let error = (outcome == InvocationOutcome::Cancelled
            && (0..self.frames.len()).any(|frame| self.frame_receipt(frame).is_some())
            && self
                .panic_class_ptrs
                .get(PanicClass::Cancelled as usize)
                .is_some_and(|class| !class.is_null()))
        .then(|| self.panic_to_exception_value(VmPanic::Cancelled))
        .map(|error| self.error_context_value(error, &[], Value::NULL));
        for frame_idx in (0..self.frames.len()).rev() {
            self.complete_bytecode_invocation(frame_idx, outcome, error);
        }
        let telemetry = self.telemetry.as_mut().unwrap();
        telemetry.complete_thread(outcome);
        #[cfg(not(target_arch = "wasm32"))]
        telemetry.flush_timing();
    }

    pub fn telemetry_clock(&self) -> Option<&Arc<btel_clock::ClockEpoch>> {
        self.telemetry.as_ref().map(TelemetryState::clock)
    }
    pub fn is_telemetry_root(&self) -> bool {
        self.telemetry
            .as_ref()
            .is_some_and(TelemetryState::is_root_thread)
    }

    #[inline]
    fn reserve_stack(&mut self, additional: usize) -> Result<(), VmError> {
        self.stack
            .try_reserve(additional)
            .map_err(|panic| VmError::thrown_fresh(self.panic_to_exception_value(panic)))
    }

    #[cfg(debug_assertions)]
    fn debug_check_dispatch(&self, frame_idx: usize, function: &Function, pc: usize, op: u8) {
        crate::opcode_coverage::record(op);
        let Some(Frame::Bytecode(frame)) = self.frames.get(frame_idx) else {
            return;
        };
        Self::debug_check_operand_depth(
            function,
            frame.locals_offset.raw(),
            self.stack.len(),
            self.stack.capacity(),
            pc,
        );
    }

    #[cfg(debug_assertions)]
    fn debug_check_operand_depth(
        function: &Function,
        locals_offset: usize,
        len: usize,
        capacity: usize,
        pc: usize,
    ) {
        let Some(code) = function.bytecode.compact.as_ref() else {
            return;
        };
        let Some(&depth) = code.operand_depths.get(pc) else {
            return;
        };
        let base = locals_offset + function.arity + function.real_local_count;
        assert!(
            locals_offset + function.arity + code.frame_slots <= capacity
                && code.frame_slots == function.real_local_count + code.max_stack,
            "a frame of `{}` runs without its operand bound reserved",
            function.name(),
        );
        assert!(
            depth != bex_vm_types::stack_effect::NO_DEPTH,
            "`{}` runs the instruction at {pc}, which its stack check found unreachable",
            function.name(),
        );
        assert_eq!(
            len.checked_sub(base),
            Some(depth as usize),
            "`{}` reaches the instruction at {pc} with an operand depth its stack check did not prove",
            function.name(),
        );
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn push_stack(&mut self, value: Value) -> Result<(), VmError> {
        if self.stack.push_within_capacity(value) {
            Ok(())
        } else {
            self.push_stack_grow(value)
        }
    }

    #[cold]
    #[inline(never)]
    fn push_stack_grow(&mut self, value: Value) -> Result<(), VmError> {
        self.stack
            .try_push(value)
            .map_err(|panic| VmError::thrown_fresh(self.panic_to_exception_value(panic)))
    }

    fn extend_stack(
        &mut self,
        values: impl IntoIterator<Item = Value, IntoIter: ExactSizeIterator>,
    ) -> Result<(), VmError> {
        self.stack
            .try_extend(values)
            .map_err(|panic| VmError::thrown_fresh(self.panic_to_exception_value(panic)))
    }

    fn resize_stack(&mut self, len: usize, value: Value) -> Result<(), VmError> {
        self.stack
            .try_resize(len, value)
            .map_err(|panic| self.panic_error(panic))
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn panic_error(&mut self, panic: VmPanic) -> VmError {
        VmError::thrown_fresh(self.panic_to_exception_value(panic))
    }

    #[inline]
    fn reserve_call_frame(&mut self) -> Result<(), VmError> {
        self.frames
            .reserve_one()
            .map_err(|panic| self.panic_error(panic))
    }

    pub fn exec(&mut self) -> Result<VmExecState, VmError> {
        #[cfg(not(target_arch = "wasm32"))]
        self.stop_disabled_telemetry();
        #[cfg(not(target_arch = "wasm32"))]
        let _telemetry_scope = self.telemetry.as_ref().map(TelemetryState::execution_scope);
        self.finish_pending_telemetry_wait();

        let kp = crate::kperf::enabled();
        let (kp_start, ops_start) = if kp {
            (crate::kperf::exec_start(), self.op_count)
        } else {
            (None, 0)
        };

        self.settle();

        let result = match self.exec_inner() {
            Err(VmError::InternalError(err)) => {
                let trace = self.capture_stack_trace();
                Err(VmError::TracedInternalError { source: err, trace })
            }
            other => other,
        };

        self.tlab.flush_alloc_debt();
        self.settle();
        #[cfg(not(target_arch = "wasm32"))]
        self.flush_telemetry_timing();

        if kp {
            crate::kperf::exec_end(kp_start, self.op_count - ops_start);
        }
        result
    }

    pub fn try_handle_external_exception(&mut self, exception_value: Value) -> Result<(), VmError> {
        self.try_handle_external_thrown(VmThrown::fresh(exception_value))
    }

    pub fn try_handle_external_thrown(&mut self, thrown: VmThrown) -> Result<(), VmError> {
        #[cfg(not(target_arch = "wasm32"))]
        self.stop_disabled_telemetry();
        #[cfg(not(target_arch = "wasm32"))]
        let _telemetry_scope = self.telemetry.as_ref().map(TelemetryState::execution_scope);
        let handled = self.handle_external_thrown(thrown);
        #[cfg(not(target_arch = "wasm32"))]
        self.flush_telemetry_timing();
        handled
    }

    fn handle_external_thrown(&mut self, thrown: VmThrown) -> Result<(), VmError> {
        self.finish_pending_telemetry_wait();
        let exception_value = thrown.value;
        if self.frames.is_empty() {
            self.record_unwound_without_frames(&thrown);
            let trace = self.capture_user_stack_trace();
            return Err(VmError::ThrownUnhandled {
                value: exception_value,
                trace,
            });
        }
        let mut seed_idx = self.frames.len() - 1;
        while !matches!(&self.frames[seed_idx], Frame::Bytecode(_)) {
            if seed_idx == 0 {
                self.record_unwound_without_frames(&thrown);
                let trace = self.capture_user_stack_trace();
                return Err(VmError::ThrownUnhandled {
                    value: exception_value,
                    trace,
                });
            }
            seed_idx -= 1;
        }
        if matches!(self.frames.last(), Some(Frame::Native(_))) {
            self.restore_native_call_site_pc();
        }
        let mut frame_idx = self.frames.len() - 1;
        let mut function = unsafe { self.load_function(seed_idx)? };
        self.unwind_exception(&mut frame_idx, &mut function, thrown, RaiseEntry::Host)
    }

    #[cold]
    fn record_unwound_without_frames(&mut self, thrown: &VmThrown) {
        if let Some(evidence) =
            self.begin_error_evidence(thrown, RaiseEntry::Host, None, None, false)
        {
            self.error_not_caught(evidence, btel_records::UnwindResult::Unhandled);
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn exec_inner(&mut self) -> Result<VmExecState, VmError> {
        if let Some(panic) = self
            .pending_entry_frame_panic
            .take()
            .or_else(|| self.stack.take_pending_panic())
        {
            let value = self.panic_to_exception_value(panic);
            self.try_handle_external_exception(value)?;
        }
        if self.frames.is_empty() {
            return Ok(VmExecState::Complete(Value::NULL));
        }
        self.exec_compact()
    }

    fn exec_cmpop(&mut self, op: CmpOp) -> Result<(), VmError> {
        let right = self.stack.ensure_pop();
        let left = self.stack.ensure_pop();
        let result = self.cmpop_values(op, left, right)?;
        self.push_stack(result)?;
        Ok(())
    }

    fn cmpop_values(&mut self, op: CmpOp, left: Value, right: Value) -> Result<Value, VmError> {
        #[allow(clippy::cast_precision_loss)]
        let result = if let (Some(l), Some(r)) = (left.as_int(), right.as_int()) {
            Value::bool(match op {
                CmpOp::Eq => l == r,
                CmpOp::NotEq => l != r,
                CmpOp::Lt => l < r,
                CmpOp::LtEq => l <= r,
                CmpOp::Gt => l > r,
                CmpOp::GtEq => l >= r,
            })
        } else if let (Some(l), Some(r)) = (
            left.as_int().map(|i| i as f64).or_else(|| left.as_float()),
            right
                .as_int()
                .map(|i| i as f64)
                .or_else(|| right.as_float()),
        ) {
            Value::bool(bex_vm_types::float_order::apply(op, l, r))
        } else if let (Some(l), Some(r)) = (
            self.value_as_bigint_cow(left),
            self.value_as_bigint_cow(right),
        ) {
            Value::bool(match op {
                CmpOp::Eq => l == r,
                CmpOp::NotEq => l != r,
                CmpOp::Lt => l < r,
                CmpOp::LtEq => l <= r,
                CmpOp::Gt => l > r,
                CmpOp::GtEq => l >= r,
            })
        } else if let (Some(li), Some(ri)) = (left.as_object_ptr(), right.as_object_ptr()) {
            let lobj = self.get_object(li);
            let robj = self.get_object(ri);
            match (lobj, robj) {
                (Object::String(_), Object::String(_)) => {
                    let ls = self.as_string(&left)?;
                    let rs = self.as_string(&right)?;
                    Value::bool(match op {
                        CmpOp::Eq => ls == rs,
                        CmpOp::NotEq => ls != rs,
                        CmpOp::Lt => ls < rs,
                        CmpOp::LtEq => ls <= rs,
                        CmpOp::Gt => ls > rs,
                        CmpOp::GtEq => ls >= rs,
                    })
                }
                (Object::Uint8Array(_), Object::Uint8Array(_)) => {
                    let la = self.as_uint8array(&left)?.to_vec();
                    let ra = self.as_uint8array(&right)?.to_vec();
                    Value::bool(match op {
                        CmpOp::Eq => la == ra,
                        CmpOp::NotEq => la != ra,
                        _ => {
                            return Err(VmInternalError::CannotApplyCmpOp {
                                left: bex_vm_types::types::Type::Object(ObjectType::Uint8Array),
                                right: bex_vm_types::types::Type::Object(ObjectType::Uint8Array),
                                op,
                            }
                            .into());
                        }
                    })
                }
                (Object::Variant(lv), Object::Variant(rv)) => Value::bool(match op {
                    CmpOp::Eq => lv.enm == rv.enm && lv.index == rv.index,
                    CmpOp::NotEq => lv.enm != rv.enm || lv.index != rv.index,
                    _ => {
                        return Err(VmInternalError::CannotApplyCmpOp {
                            left: bex_vm_types::types::Type::Object(ObjectType::Variant),
                            right: bex_vm_types::types::Type::Object(ObjectType::Variant),
                            op,
                        }
                        .into());
                    }
                }),
                (Object::Type(lt), Object::Type(rt)) => Value::bool(match op {
                    CmpOp::Eq => self.equivalent(lt.ty.as_ty(), rt.ty.as_ty()),
                    CmpOp::NotEq => !self.equivalent(lt.ty.as_ty(), rt.ty.as_ty()),
                    _ => {
                        return Err(VmInternalError::CannotApplyCmpOp {
                            left: bex_vm_types::types::Type::Object(ObjectType::Type),
                            right: bex_vm_types::types::Type::Object(ObjectType::Type),
                            op,
                        }
                        .into());
                    }
                }),
                _ => Value::bool(match op {
                    CmpOp::Eq => left == right,
                    CmpOp::NotEq => left != right,
                    _ => {
                        return Err(VmInternalError::CannotApplyCmpOp {
                            left: self.type_of(&left),
                            right: self.type_of(&right),
                            op,
                        }
                        .into());
                    }
                }),
            }
        } else {
            Value::bool(match op {
                CmpOp::Eq => left == right,
                CmpOp::NotEq => left != right,
                _ => {
                    return Err(VmInternalError::CannotApplyCmpOp {
                        left: self.type_of(&left),
                        right: self.type_of(&right),
                        op,
                    }
                    .into());
                }
            })
        };

        Ok(result)
    }

    fn exec_binop(&mut self, op: BinOp) -> Result<(), VmError> {
        let right = self.stack.ensure_pop();
        let left = self.stack.ensure_pop();
        let result = self.binop_values(op, left, right)?;
        self.push_stack(result)?;
        Ok(())
    }

    fn binop_values(&mut self, op: BinOp, left: Value, right: Value) -> Result<Value, VmError> {
        #[allow(clippy::cast_precision_loss)]
        let result = if let (Some(l), Some(r)) = (left.as_int(), right.as_int()) {
            match op {
                BinOp::Div | BinOp::Mod if r == 0 => {
                    return Err(self.division_by_zero(l, r));
                }
                BinOp::Add => self.int_value(l.wrapping_add(r)),
                BinOp::Sub => self.int_value(l.wrapping_sub(r)),
                BinOp::Mul => self.int_value(l.wrapping_mul(r)),
                BinOp::Div => self.int_value(l.wrapping_div(r)),
                BinOp::Mod => self.int_value(l.wrapping_rem(r)),
                BinOp::BitAnd => self.int_value(l & r),
                BinOp::BitOr => self.int_value(l | r),
                BinOp::BitXor => self.int_value(l ^ r),
                BinOp::Shl => self.int_shl(l, r)?,
                BinOp::Shr => self.int_shr(l, r)?,
            }
        } else if let (Some(l), Some(r)) = (
            left.as_int().map(|i| i as f64).or_else(|| left.as_float()),
            right
                .as_int()
                .map(|i| i as f64)
                .or_else(|| right.as_float()),
        ) {
            let f = match op {
                BinOp::Add => l + r,
                BinOp::Sub => l - r,
                BinOp::Mul => l * r,
                BinOp::Div => l / r,
                BinOp::Mod => l % r,
                BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr => {
                    return Err(VmInternalError::CannotApplyBinOp {
                        left: self.type_of(&left),
                        right: self.type_of(&right),
                        op,
                    }
                    .into());
                }
            };
            self.float_value(f)
        } else if let Some(l) = self.bigint_operand_of(left)
            && let Some(r) = self.bigint_operand_of(right)
        {
            self.bigint_binop(op, l, r)?
        } else if left.is_object() && right.is_object() && op == BinOp::Add {
            let ls = self.as_string(&left)?;
            let rs = self.as_string(&right)?;
            let result = bex_str::BexStr::concat(ls.clone(), rs.clone());
            let value = Value::object(self.alloc_string(result));
            self.settle();
            value
        } else {
            return Err(VmInternalError::CannotApplyBinOp {
                left: self.type_of(&left),
                right: self.type_of(&right),
                op,
            }
            .into());
        };

        Ok(result)
    }

    pub(crate) fn alloc_joined_string(&mut self, result: bex_vm_types::BexStr) -> Value {
        let value = Value::object(self.alloc_string(result));
        self.settle();
        value
    }

    pub(crate) fn join_strings(
        &self,
        parts: &[Value],
    ) -> Result<bex_vm_types::BexStr, VmInternalError> {
        let mut strings: smallvec::SmallVec<[&bex_vm_types::BexStr; 32]> =
            smallvec::SmallVec::with_capacity(parts.len());
        for part in parts {
            strings.push(self.as_string(part)?);
        }
        Ok(bex_vm_types::BexStr::concat_many(&strings))
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn exec_compact(&mut self) -> Result<VmExecState, VmError> {
        if self.frames.is_empty() {
            return Ok(VmExecState::Complete(Value::NULL));
        }

        let mut frame_idx = self.frames.len() - 1;
        let mut function = unsafe { self.load_function(frame_idx)? };

        loop {
            while matches!(self.frames.last(), Some(Frame::Native(_))) {
                let v = self.stack.ensure_pop();
                let Some(Frame::Native(nf)) = self.frames.pop() else {
                    unreachable!("just matched Some(Frame::Native(_))");
                };
                let native_fn_ptr = nf.function;

                let resumed = nf.continuation.call(self, v);
                self.settle();
                match resumed {
                    NativeCallResult::Done(val) => {
                        self.push_stack(val)?;
                    }
                    NativeCallResult::Error(e) => match self.native_error_to_vm_error(e) {
                        VmError::Thrown(thrown) => {
                            self.restore_native_call_site_pc();
                            self.try_unwind_exception(&mut frame_idx, &mut function, thrown)?;
                            break;
                        }
                        other => return Err(other),
                    },
                    NativeCallResult::YieldToCall {
                        callee,
                        args: mut callback_args,
                        type_args: callback_type_args,
                        continuation,
                    } => {
                        self.frames.push_reserved(Frame::Native(NativeFrame {
                            function: native_fn_ptr,
                            continuation,
                            bytecode_caller: nf.bytecode_caller,
                        }));

                        let real_callee =
                            self.resolve_bound_method_callee(callee, &mut callback_args)?;
                        let arg_count = callback_args.len();
                        let cb_locals = StackIndex::from_raw(self.stack.len());
                        let ecflo_outcome = self.extend_stack(callback_args).and_then(|()| {
                            self.execute_call_from_locals_offset_with_type_args(
                                real_callee,
                                cb_locals,
                                arg_count,
                                CallOptions {
                                    type_args: &callback_type_args,
                                },
                                &mut frame_idx,
                                &mut function,
                            )
                        });

                        let ecflo_result = match ecflo_outcome {
                            Ok(result) => result,
                            Err(VmError::Thrown(thrown)) => {
                                self.restore_native_call_site_pc();
                                self.try_unwind_exception(&mut frame_idx, &mut function, thrown)?;
                                break;
                            }
                            Err(other) => return Err(other),
                        };

                        if let Some(state) = ecflo_result {
                            return Ok(state);
                        }
                    }
                    NativeCallResult::Park {
                        state,
                        continuation,
                    } => {
                        self.frames.push_reserved(Frame::Native(NativeFrame {
                            function: native_fn_ptr,
                            continuation,
                            bytecode_caller: nf.bytecode_caller,
                        }));
                        self.push_stack(Value::NULL)?;
                        if matches!(state, VmExecState::AwaitAny(_)) {
                            self.begin_telemetry_wait(nf.bytecode_caller);
                        }
                        return Ok(state);
                    }
                }
            }

            if self.frames.is_empty() {
                return Ok(VmExecState::Complete(self.stack.ensure_pop()));
            }

            frame_idx = self.frames.len() - 1;
            function = unsafe { self.load_function(frame_idx)? };

            let mut code: &'static [u8] = &function.bytecode.compact.as_ref().unwrap().code;
            let Frame::Bytecode(bf) = &mut self.frames[frame_idx] else {
                unreachable!(
                    "exec_compact loop frame is always Bytecode after continuation handler"
                );
            };
            let mut pc = bf.instruction_ptr;

            loop {
                let mut dispatch_frame_idx = frame_idx;
                let step_result = self.run_compact(
                    &mut pc,
                    &mut frame_idx,
                    &mut function,
                    &mut code,
                    &mut dispatch_frame_idx,
                );
                if step_result.is_err() {
                    self.pending_call_trace = None;
                    self.thread_local_call = false;
                }

                match step_result {
                    Ok(None) if frame_idx == dispatch_frame_idx => {
                        continue;
                    }
                    Ok(None) => {
                        break;
                    }
                    Ok(Some(state)) => {
                        if frame_idx == dispatch_frame_idx {
                            if let Some(Frame::Bytecode(bf)) = self.frames.get_mut(frame_idx) {
                                bf.instruction_ptr = pc;
                            }
                        }
                        return Ok(state);
                    }
                    Err(VmError::InternalError(err)) => {
                        return Err(VmError::InternalError(err));
                    }
                    Err(VmError::Thrown(thrown)) => {
                        self.try_unwind_exception(&mut frame_idx, &mut function, thrown)?;
                        break;
                    }
                    Err(
                        e @ (VmError::ThrownUnhandled { .. } | VmError::TracedInternalError { .. }),
                    ) => return Err(e),
                }
            }
        }
    }

    #[allow(
        clippy::inline_always,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation
    )]
    #[inline(always)]
    fn branch_target(next_pc: usize, offset: i32) -> usize {
        (next_pc as i64 + i64::from(offset)) as usize
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn jump_if_false_taken(cond: Value) -> bool {
        cond == Value::bool(false)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn pop_jump_taken(op: bex_vm_types::bytecode::OpCode, cond: Value) -> bool {
        cond == Value::bool(op == bex_vm_types::bytecode::OpCode::PopJumpIfTrue)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn inline_int_mul(l: i64, r: i64) -> Option<Value> {
        l.checked_mul(r).and_then(Value::try_inline_int)
    }

    #[allow(clippy::inline_always, clippy::cast_possible_wrap)]
    #[inline(always)]
    fn inline_int_compare(op: bex_vm_types::bytecode::OpCode, l: Value, r: Value) -> bool {
        Self::int_order(op, l.bits() as i64, r.bits() as i64)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn int_compare(op: bex_vm_types::bytecode::OpCode, l: Value, r: Value) -> bool {
        if Value::both_inline_ints(l, r) {
            Self::inline_int_compare(op, l, r)
        } else {
            Self::boxed_int_compare(op, l, r)
        }
    }

    #[cold]
    #[inline(never)]
    fn boxed_int_compare(op: bex_vm_types::bytecode::OpCode, l: Value, r: Value) -> bool {
        let (Some(l), Some(r)) = (l.as_int(), r.as_int()) else {
            verifier_unreachable!()
        };
        Self::int_order(op, l, r)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn int_order(op: bex_vm_types::bytecode::OpCode, l: i64, r: i64) -> bool {
        use bex_vm_types::bytecode::OpCode;
        match op {
            OpCode::CmpIntEq => l == r,
            OpCode::CmpIntNotEq => l != r,
            OpCode::CmpIntLt => l < r,
            OpCode::CmpIntLtEq => l <= r,
            OpCode::CmpIntGt => l > r,
            _ => {
                debug_assert_eq!(op, OpCode::CmpIntGtEq);
                l >= r
            }
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn scalar_truthiness(value: Value) -> Option<bool> {
        use bex_vm_types::ValueKind;
        match value.kind() {
            ValueKind::Null | ValueKind::OmittedArg => Some(false),
            ValueKind::Bool(b) => Some(b),
            ValueKind::Int(v) => Some(v != 0),
            ValueKind::Float(f) => Some(f != 0.0),
            ValueKind::Object(_) => None,
        }
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn truthiness_result(op: bex_vm_types::bytecode::OpCode, truthiness: bool) -> Value {
        Value::bool(truthiness == (op == bex_vm_types::bytecode::OpCode::Truthy))
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn shared_variant(&self, package: HeapPtr, enum_idx: usize, variant: usize) -> Option<Value> {
        if !package.is_null() || enum_idx >= self.heap.compile_time_len() {
            return None;
        }
        let Object::Enum(enm) = self.get_object(self.heap.compile_time_ptr(enum_idx)) else {
            return None;
        };
        enm.shared_variants.get(variant).copied().map(Value::object)
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[expect(
        clippy::too_many_arguments,
        reason = "inlined into the dispatch loops; the room is zero-sized"
    )]
    #[inline(always)]
    fn enter_exact_callee(
        &mut self,
        call_pc: usize,
        return_pc: usize,
        callee_ptr: HeapPtr,
        callee: &Function,
        locals_offset: StackIndex,
        telemetry: Option<FrameTelemetry>,
        room: frame_room::FrameRoom,
    ) {
        let Some(Frame::Bytecode(caller)) = self.frames.last_mut() else {
            verifier_unreachable!()
        };
        caller.instruction_ptr = return_pc;
        caller.faulting_pc = call_pc;
        self.frames.push_reserved_with(|| {
            Frame::Bytecode(BytecodeFrame {
                function: callee_ptr,
                instruction_ptr: 0,
                locals_offset,
                type_args: FrameTypeArgs::default(),
                faulting_pc: 0,
                telemetry,
                context: Context::default(),
                room,
            })
        });
        let [.., Frame::Bytecode(caller), Frame::Bytecode(frame)] = &mut self.frames[..] else {
            verifier_unreachable!()
        };
        let (base, len, capacity) = self.stack.raw_parts();
        debug_assert!(capacity - len >= callee.frame_reserve());
        unsafe {
            std::ptr::write(&raw mut frame.context, caller.context.clone());
            for slot in len..len + callee.real_local_count {
                base.add(slot).write_volatile(Value::NULL);
            }
            self.stack.set_len(len + callee.real_local_count);
        }
    }

    #[inline(never)]
    #[allow(unsafe_code)]
    fn observe_exact_call(
        &mut self,
        frame_idx: usize,
        call_pc: usize,
        callee_ptr: HeapPtr,
        callee: &Function,
        locals_offset: StackIndex,
        type_args: &[bex_vm_types::RealizedTy],
    ) -> Option<FrameTelemetry> {
        debug_assert_eq!(frame_idx + 1, self.frames.len());
        let (Some(Frame::Bytecode(caller)), Some(telemetry)) =
            (self.frames.get(frame_idx), self.telemetry.as_mut())
        else {
            return None;
        };
        telemetry.select_context(&caller.context);
        let caller_telemetry = caller.telemetry;
        let caller_is_observed = caller_telemetry.is_some();
        let actual_caller = if caller_telemetry.is_some_and(FrameTelemetry::own_identity) {
            debug_assert_eq!(
                self.callable_function_identity(caller.function),
                Some(caller.function)
            );
            Some(caller.function)
        } else {
            self.callable_function_identity(caller.function)
        };
        let caller_pc = u32::try_from(call_pc).unwrap_or(u32::MAX);
        let args = &self.stack.as_slice()
            [locals_offset.raw()..locals_offset.raw().saturating_add(callee.arity)];
        let mut entered = self.telemetry.as_mut().and_then(|telemetry| unsafe {
            telemetry.enter_bytecode_with_trace(
                callee,
                callee_ptr,
                actual_caller,
                caller_pc,
                caller_is_observed,
                args,
                None,
                CallTypeArgs {
                    carried: &[],
                    passed: type_args,
                },
                |caller, callee, late| {
                    Self::register_call_path_functions(&self.heap, caller, callee, late)
                },
            )
        });
        if let Some(entered) = &mut entered {
            entered.set_own_identity();
        }
        entered
    }

    #[inline(never)]
    #[expect(
        clippy::too_many_arguments,
        reason = "the fast path's frame entry, called with what it holds in registers"
    )]
    fn enter_observed_exact_callee(
        &mut self,
        frame_idx: usize,
        call_pc: usize,
        return_pc: usize,
        callee_ptr: HeapPtr,
        callee: &'static Function,
        locals_offset: StackIndex,
        room: frame_room::FrameRoom,
    ) -> DispatchState {
        let telemetry =
            self.observe_exact_call(frame_idx, call_pc, callee_ptr, callee, locals_offset, &[]);
        self.enter_exact_callee(
            call_pc,
            return_pc,
            callee_ptr,
            callee,
            locals_offset,
            telemetry,
            room,
        );
        self.resume_state(frame_idx + 1, callee)
    }

    #[inline(never)]
    fn return_observed_to_caller(
        &mut self,
        frame_idx: usize,
        function: &Function,
    ) -> DispatchState {
        let result = self.stack.get_at(self.stack.ensure_stack_top());
        let Some(Frame::Bytecode(returning)) = self.frames.get_mut(frame_idx) else {
            verifier_unreachable!()
        };
        let locals_offset = returning.locals_offset;
        match returning.telemetry.take() {
            Some(telemetry) => self.complete_bytecode_invocation_with_function(
                frame_idx,
                function,
                telemetry,
                InvocationOutcome::Ok,
                Some(result),
            ),
            None => self.restore_caller_context(frame_idx),
        }
        self.leave_returning_frame_slots(locals_offset);
        self.pop_frame_sharing_caller_context();
        self.resume_top_bytecode_frame()
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    fn resume_top_bytecode_frame(&self) -> DispatchState {
        let frame_idx = self.frames.len() - 1;
        let Some(Frame::Bytecode(frame)) = self.frames.get(frame_idx) else {
            verifier_unreachable!()
        };
        let Object::Function(function) = (unsafe { frame.function.get() }) else {
            verifier_unreachable!()
        };
        self.resume_state(frame_idx, function)
    }

    #[allow(clippy::inline_always, unsafe_code)]
    #[inline(always)]
    fn leave_returning_frame_slots(&mut self, locals_offset: StackIndex) {
        let result = self.stack.get_at(self.stack.ensure_stack_top());
        let consumed = self.stack.len() - locals_offset.raw();
        unsafe { self.stack.replace_top_n_dynamic(consumed, result) };
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn resume_state(&self, frame_idx: usize, function: &'static Function) -> DispatchState {
        let Some(Frame::Bytecode(frame)) = self.frames.get(frame_idx) else {
            verifier_unreachable!()
        };
        DispatchState {
            pc: frame.instruction_ptr,
            code: &function
                .bytecode
                .compact
                .as_ref()
                .expect("a bytecode frame's function has compact code")
                .code,
            function,
            frame_idx,
            locals_base: frame.locals_offset.raw().wrapping_sub(1),
            runtime_package: self.runtime_package_of(function),
        }
    }

    #[inline(never)]
    #[allow(
        unsafe_code,
        clippy::too_many_lines,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        clippy::inline_always
    )]
    fn run_fast_path<const CALLS: bool>(&mut self, state: &mut DispatchState) {
        use bex_vm_types::bytecode::OpCode;

        #[inline(always)]
        fn operand_u32(code: &[u8], at: usize) -> usize {
            debug_assert!(at + 4 <= code.len());
            u32::from_le(unsafe { code.as_ptr().add(at).cast::<u32>().read_unaligned() }) as usize
        }
        #[inline(always)]
        fn operand_u16(code: &[u8], at: usize) -> usize {
            debug_assert!(at + 2 <= code.len());
            usize::from(u16::from_le(unsafe {
                code.as_ptr().add(at).cast::<u16>().read_unaligned()
            }))
        }
        #[inline(always)]
        fn operand_i32(code: &[u8], at: usize) -> i32 {
            debug_assert!(at + 4 <= code.len());
            i32::from_le(unsafe { code.as_ptr().add(at).cast::<i32>().read_unaligned() })
        }
        const BRANCH_LEN: usize = 5;
        const CALL_EXACT_LEN: usize = 7;

        let DispatchState {
            mut pc,
            mut code,
            mut function,
            mut frame_idx,
            mut locals_base,
            mut runtime_package,
        } = *state;
        let mut constants: &[Value] = &function.bytecode.resolved_constants;
        let (mut base, mut sp, mut cap) = self.stack.raw_parts();
        unsafe {
            macro_rules! at {
                ($index:expr) => {
                    *base.add($index)
                };
            }
            macro_rules! local {
                ($slot:expr) => {
                    *base.add(Self::local_at(locals_base, $slot).raw())
                };
            }
            loop {
                let op: OpCode = std::mem::transmute(*code.get_unchecked(pc));
                #[cfg(debug_assertions)]
                {
                    crate::opcode_coverage::record(op as u8);
                    Self::debug_check_operand_depth(
                        function,
                        locals_base.wrapping_add(1),
                        sp,
                        cap,
                        pc,
                    );
                }
                match op {
                    OpCode::LoadNull | OpCode::LoadTrue | OpCode::LoadFalse => {
                        at!(sp) = match op {
                            OpCode::LoadNull => Value::NULL,
                            OpCode::LoadTrue => Value::bool(true),
                            _ => Value::bool(false),
                        };
                        sp += 1;
                        pc += 1;
                    }
                    OpCode::LoadIntSmall => {
                        let value = *code.get_unchecked(pc + 1) as i8;
                        at!(sp) = Value::int(i64::from(value));
                        sp += 1;
                        pc += 2;
                    }
                    OpCode::LoadConst => {
                        let Some(&value) = constants.get(operand_u32(code, pc + 1)) else {
                            break;
                        };
                        at!(sp) = value;
                        sp += 1;
                        pc += 5;
                    }
                    OpCode::LoadVar => {
                        at!(sp) = local!(operand_u32(code, pc + 1));
                        sp += 1;
                        pc += 5;
                    }
                    OpCode::LoadVar2 => {
                        at!(sp) = local!(operand_u32(code, pc + 1));
                        at!(sp + 1) = local!(operand_u32(code, pc + 5));
                        sp += 2;
                        pc += 9;
                    }
                    OpCode::StoreVar => {
                        sp -= 1;
                        local!(operand_u32(code, pc + 1)) = at!(sp);
                        pc += 5;
                    }
                    OpCode::StoreVar2 => {
                        local!(operand_u32(code, pc + 1)) = at!(sp - 1);
                        local!(operand_u32(code, pc + 5)) = at!(sp - 2);
                        sp -= 2;
                        pc += 9;
                    }
                    OpCode::StoreVarLoadVar => {
                        local!(operand_u32(code, pc + 1)) = at!(sp - 1);
                        pc += 5;
                    }
                    OpCode::Pop => {
                        sp -= operand_u32(code, pc + 1);
                        pc += 5;
                    }
                    OpCode::Copy => {
                        at!(sp) = at!(sp - 1 - operand_u32(code, pc + 1));
                        sp += 1;
                        pc += 5;
                    }
                    OpCode::LoadField | OpCode::LoadFieldLocal => {
                        let Some(value) = self.site_load(
                            function,
                            operand_u16(code, pc + 5),
                            at!(sp - 1),
                            operand_u32(code, pc + 1),
                            op == OpCode::LoadFieldLocal,
                        ) else {
                            break;
                        };
                        at!(sp - 1) = value;
                        pc += 7;
                    }
                    OpCode::AddLocalSmall => {
                        let addend = Value::int(i64::from(*code.get_unchecked(pc + 9) as i8));
                        let Some(sum) = Value::tagged_int_add_checked(
                            local!(operand_u32(code, pc + 5)),
                            addend,
                        ) else {
                            break;
                        };
                        local!(operand_u32(code, pc + 1)) = sum;
                        pc += 10;
                    }
                    OpCode::LoadVarField | OpCode::LoadVarFieldLocal => {
                        let Some(value) = self.site_load(
                            function,
                            operand_u16(code, pc + 9),
                            local!(operand_u32(code, pc + 1)),
                            operand_u32(code, pc + 5),
                            op == OpCode::LoadVarFieldLocal,
                        ) else {
                            break;
                        };
                        at!(sp) = value;
                        sp += 1;
                        pc += 11;
                    }
                    OpCode::LoadVariant if !CALLS => {
                        let Some(value) = self.shared_variant(
                            runtime_package,
                            operand_u32(code, pc + 1),
                            operand_u32(code, pc + 5),
                        ) else {
                            break;
                        };
                        at!(sp) = value;
                        sp += 1;
                        pc += 9;
                    }
                    OpCode::AddInt | OpCode::SubInt => {
                        let (l, r) = (at!(sp - 2), at!(sp - 1));
                        let result = if op == OpCode::AddInt {
                            Value::tagged_int_add_checked(l, r)
                        } else {
                            Value::tagged_int_sub_checked(l, r)
                        };
                        let Some(result) = result else { break };
                        sp -= 1;
                        at!(sp - 1) = result;
                        pc += 1;
                    }
                    OpCode::MulInt => {
                        let (Some(l), Some(r)) =
                            (at!(sp - 2).as_inline_int(), at!(sp - 1).as_inline_int())
                        else {
                            break;
                        };
                        let Some(result) = Self::inline_int_mul(l, r) else {
                            break;
                        };
                        sp -= 1;
                        at!(sp - 1) = result;
                        pc += 1;
                    }
                    OpCode::CmpIntEq
                    | OpCode::CmpIntNotEq
                    | OpCode::CmpIntLt
                    | OpCode::CmpIntLtEq
                    | OpCode::CmpIntGt
                    | OpCode::CmpIntGtEq => {
                        let (l, r) = (at!(sp - 2), at!(sp - 1));
                        if !Value::both_inline_ints(l, r) {
                            break;
                        }
                        let result = Self::inline_int_compare(op, l, r);
                        sp -= 1;
                        at!(sp - 1) = Value::bool(result);
                        pc += 1;
                    }
                    OpCode::Not | OpCode::Truthy => {
                        let Some(truthiness) = Self::scalar_truthiness(at!(sp - 1)) else {
                            break;
                        };
                        at!(sp - 1) = Self::truthiness_result(op, truthiness);
                        pc += 1;
                    }
                    OpCode::Jump => {
                        if !self.early_yield.tick_unless_due() {
                            break;
                        }
                        pc = Self::branch_target(pc + BRANCH_LEN, operand_i32(code, pc + 1));
                    }
                    OpCode::PopJumpIfFalse | OpCode::PopJumpIfTrue => {
                        if !self.early_yield.tick_unless_due() {
                            break;
                        }
                        sp -= 1;
                        pc = if Self::pop_jump_taken(op, at!(sp)) {
                            Self::branch_target(pc + BRANCH_LEN, operand_i32(code, pc + 1))
                        } else {
                            pc + BRANCH_LEN
                        };
                    }
                    OpCode::JumpIfLocalsCmp | OpCode::JumpIfLocalConstCmp => {
                        let cmp: OpCode = std::mem::transmute(*code.get_unchecked(pc + 1));
                        let l = local!(operand_u32(code, pc + 2));
                        let rhs = operand_u32(code, pc + 6);
                        let r = if op == OpCode::JumpIfLocalsCmp {
                            local!(rhs)
                        } else {
                            let Some(&constant) = constants.get(rhs) else {
                                break;
                            };
                            constant
                        };
                        if !Value::both_inline_ints(l, r) || !self.early_yield.tick_unless_due() {
                            break;
                        }
                        pc = if Self::inline_int_compare(cmp, l, r) {
                            Self::branch_target(pc + 14, operand_i32(code, pc + 10))
                        } else {
                            pc + 14
                        };
                    }
                    OpCode::JumpIfFalse => {
                        pc = if Self::jump_if_false_taken(at!(sp - 1)) {
                            Self::branch_target(pc + BRANCH_LEN, operand_i32(code, pc + 1))
                        } else {
                            pc + BRANCH_LEN
                        };
                    }
                    OpCode::CallExactArgs if CALLS => {
                        if self.pending_call_trace.is_some()
                            || !self.pending_call_type_args.is_empty()
                            || operand_u16(code, pc + 5) != 0
                        {
                            break;
                        }
                        let callee_value = self.load_global_in(
                            runtime_package,
                            bex_vm_types::GlobalIndex::from_raw(operand_u32(code, pc + 1)),
                        );
                        let Some(callee_ptr) = callee_value.as_object_ptr() else {
                            break;
                        };
                        let Object::Function(callee) = callee_ptr.get() else {
                            break;
                        };
                        let Some(callee_code) = callee.bytecode.compact.as_ref() else {
                            break;
                        };
                        let Some(room) = Self::frame_room_within(cap, sp, callee_code) else {
                            break;
                        };
                        if !matches!(callee.kind, FunctionKind::Bytecode)
                                            || self.hotswap_redirects(callee)
                            || sp < callee.arity
                            || self.frames.len() == self.frames.capacity()
                            || !self.early_yield.tick_unless_due()
                        {
                            break;
                        }
                        self.thread_local_call = false;
                        let locals_offset = sp - callee.arity;
                        self.stack.set_len(sp);
                        if self.telemetry.is_some() {
                            DispatchState {
                                pc,
                                code,
                                function,
                                frame_idx,
                                locals_base,
                                runtime_package,
                            } = self.enter_observed_exact_callee(
                                frame_idx,
                                pc,
                                pc + CALL_EXACT_LEN,
                                callee_ptr,
                                callee,
                                StackIndex::from_raw(locals_offset),
                                room,
                            );
                            (base, sp, cap) = self.stack.raw_parts();
                        } else {
                            self.enter_exact_callee(
                                pc,
                                pc + CALL_EXACT_LEN,
                                callee_ptr,
                                callee,
                                StackIndex::from_raw(locals_offset),
                                None,
                                room,
                            );
                            sp = self.stack.len();
                            frame_idx += 1;
                            function = callee;
                            runtime_package = self.runtime_package_of(function);
                            code = &callee_code.code;
                            locals_base = locals_offset.wrapping_sub(1);
                            pc = 0;
                        }
                        constants = &function.bytecode.resolved_constants;
                    }
                    OpCode::Return if CALLS => {
                        if frame_idx == 0
                            || self.trace_scope_frame == frame_idx
                            || matches!(
                                function.body_meta,
                                Some(bex_vm_types::FunctionMeta::ModelInvoke)
                            )
                        {
                            break;
                        }
                        let (Some(Frame::Bytecode(caller)), Some(Frame::Bytecode(returning))) =
                            (self.frames.get(frame_idx - 1), self.frames.get(frame_idx))
                        else {
                            break;
                        };
                        let observed = self.telemetry.is_some();
                        if (returning.telemetry.is_some() && !observed)
                            || !returning.type_args.owns_nothing()
                            || !returning.context.same_version(&caller.context)
                        {
                            break;
                        }
                        if !matches!(caller.function.get(), Object::Function(_))
                            || !self.early_yield.tick_unless_due()
                        {
                            break;
                        }
                        let returned_locals = returning.locals_offset;
                        self.stack.set_len(sp);
                        DispatchState {
                            pc,
                            code,
                            function,
                            frame_idx,
                            locals_base,
                            runtime_package,
                        } = if observed {
                            self.return_observed_to_caller(frame_idx, function)
                        } else {
                            self.leave_returning_frame_slots(returned_locals);
                            self.pop_frame_sharing_caller_context();
                            self.resume_top_bytecode_frame()
                        };
                        (base, sp, cap) = self.stack.raw_parts();
                        constants = &function.bytecode.resolved_constants;
                    }
                    _ => break,
                }
                #[cfg(feature = "kperf")]
                {
                    self.op_count += 1;
                    crate::op_mix::record(op as u8);
                }
            }
            self.stack.set_len(sp);
        }
        *state = DispatchState {
            pc,
            code,
            function,
            frame_idx,
            locals_base,
            runtime_package,
        };
    }

    #[allow(
        clippy::too_many_lines,
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        clippy::cast_lossless,
        clippy::useless_conversion,
        clippy::inline_always
    )]
    #[inline(always)]
    fn run_compact(
        &mut self,
        pc: &mut usize,
        frame_idx: &mut usize,
        function: &mut &'static Function,
        code: &mut &'static [u8],
        dispatch_frame_idx: &mut usize,
    ) -> Result<Option<VmExecState>, VmError> {
        use bex_vm_types::bytecode::OpCode;

        #[inline(always)]
        unsafe fn read_u32_unchecked(code: &[u8], pc: &mut usize) -> u32 {
            unsafe {
                let p = *pc;
                debug_assert!(p + 4 <= code.len());
                *pc = p + 4;
                u32::from_le(code.as_ptr().add(p).cast::<u32>().read_unaligned())
            }
        }

        #[inline(always)]
        unsafe fn read_u16_unchecked(code: &[u8], pc: &mut usize) -> u16 {
            unsafe {
                let p = *pc;
                debug_assert!(p + 2 <= code.len());
                *pc = p + 2;
                u16::from_le(code.as_ptr().add(p).cast::<u16>().read_unaligned())
            }
        }

        #[inline(always)]
        unsafe fn read_i32_unchecked(code: &[u8], pc: &mut usize) -> i32 {
            unsafe {
                let p = *pc;
                debug_assert!(p + 4 <= code.len());
                *pc = p + 4;
                i32::from_le(code.as_ptr().add(p).cast::<i32>().read_unaligned())
            }
        }

        #[inline(always)]
        unsafe fn read_i8_unchecked(code: &[u8], pc: &mut usize) -> i8 {
            unsafe {
                let val = *code.get_unchecked(*pc) as i8;
                *pc += 1;
                val
            }
        }

        macro_rules! push_operand {
            ($value:expr) => {{
                let value = $value;
                unsafe { self.stack.push_reserved(value) };
            }};
        }

        let mut runtime_package = self.runtime_package_of(function);
        let mut locals_base = self.frame_locals_base(*frame_idx);

        loop {
            #[allow(unsafe_code)]
            let mut next = unsafe { *code.get_unchecked(*pc) };
            if FAST_PATH_OPS[usize::from(next)] && self.dispatch_fast_path {
                let mut state = DispatchState {
                    pc: *pc,
                    code,
                    function,
                    frame_idx: *frame_idx,
                    locals_base,
                    runtime_package,
                };
                let is_frame_switch =
                    |byte: u8| byte == OpCode::CallExactArgs as u8 || byte == OpCode::Return as u8;
                if !is_frame_switch(next) {
                    self.run_fast_path::<false>(&mut state);
                    *pc = state.pc;
                    next = unsafe { *code.get_unchecked(*pc) };
                }
                if is_frame_switch(next) {
                    self.run_fast_path::<true>(&mut state);
                    *pc = state.pc;
                    *code = state.code;
                    *function = state.function;
                    *frame_idx = state.frame_idx;
                    *dispatch_frame_idx = state.frame_idx;
                    locals_base = state.locals_base;
                    runtime_package = state.runtime_package;
                }
            }

            #[allow(unsafe_code)]
            let op_byte = unsafe { *code.get_unchecked(*pc) };
            *pc += 1;
            #[cfg(feature = "kperf")]
            {
                self.op_count += 1;
                crate::op_mix::record(op_byte);
            }

            self.cur_pc = *pc - 1;
            #[cfg(debug_assertions)]
            self.debug_check_dispatch(*frame_idx, function, *pc - 1, op_byte);

            #[allow(unsafe_code)]
            let op: OpCode = unsafe { std::mem::transmute(op_byte) };

            macro_rules! cmp_float_op {
                ($op:expr) => {{
                    let Some(r) = self
                        .stack
                        .get_at(self.stack.ensure_slot_from_top(0))
                        .as_float()
                    else {
                        std::hint::unreachable_unchecked()
                    };
                    let Some(l) = self
                        .stack
                        .get_at(self.stack.ensure_slot_from_top(1))
                        .as_float()
                    else {
                        std::hint::unreachable_unchecked()
                    };
                    self.stack
                        .replace_top_n::<2>(Value::bool(bex_vm_types::float_order::apply(
                            $op, l, r,
                        )));
                }};
            }

            #[allow(unused_unsafe)]
            unsafe {
                match op {
                    OpCode::LoadNull => {
                        push_operand!(Value::NULL);
                    }
                    OpCode::LoadTrue => {
                        push_operand!(Value::bool(true));
                    }
                    OpCode::LoadFalse => {
                        push_operand!(Value::bool(false));
                    }
                    OpCode::LoadIntSmall => {
                        let val = { read_i8_unchecked(code, pc) };
                        push_operand!(Value::int(i64::from(val)));
                    }

                    OpCode::LoadConst => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let val = function.bytecode.resolved_constants[idx];
                        push_operand!(val);
                    }

                    OpCode::LoadVar => {
                        let slot = { read_u32_unchecked(code, pc) as usize };
                        let value = self.stack.get_at(Self::local_at(locals_base, slot));
                        push_operand!(value);
                    }

                    OpCode::StoreVar => {
                        let slot = { read_u32_unchecked(code, pc) as usize };
                        let value = self.stack.ensure_pop();
                        self.store_local_value(Self::local_at(locals_base, slot), value);
                    }

                    OpCode::LoadVar2 => {
                        let a = { read_u32_unchecked(code, pc) as usize };
                        let b = { read_u32_unchecked(code, pc) as usize };
                        let va = self.stack.get_at(Self::local_at(locals_base, a));
                        let vb = self.stack.get_at(Self::local_at(locals_base, b));
                        push_operand!(va);
                        push_operand!(vb);
                    }
                    OpCode::StoreVar2 => {
                        let a = { read_u32_unchecked(code, pc) as usize };
                        let b = { read_u32_unchecked(code, pc) as usize };
                        let sa = Self::local_at(locals_base, a);
                        let sb = Self::local_at(locals_base, b);
                        let va = self.stack.ensure_pop();
                        let vb = self.stack.ensure_pop();
                        self.store_local_value(sa, va);
                        self.store_local_value(sb, vb);
                    }

                    OpCode::StoreVarLoadVar => {
                        let slot = { read_u32_unchecked(code, pc) as usize };
                        let local_var_index = Self::local_at(locals_base, slot);
                        let value_slot = self.stack.ensure_slot_from_top(0);
                        let value = self.stack[value_slot];
                        self.store_local_value(local_var_index, value);
                    }

                    OpCode::AddLocalSmall => {
                        let dst = { read_u32_unchecked(code, pc) as usize };
                        let src = { read_u32_unchecked(code, pc) as usize };
                        let r = Value::int(i64::from(read_i8_unchecked(code, pc)));
                        let l = self.stack.get_at(Self::local_at(locals_base, src));
                        let sum = match Value::tagged_int_add_checked(l, r) {
                            Some(sum) => sum,
                            None => self.int_add_sub_slow(l, '+', r),
                        };
                        self.store_local_value(Self::local_at(locals_base, dst), sum);
                    }
                    OpCode::LoadVarField | OpCode::LoadVarFieldLocal => {
                        let slot = { read_u32_unchecked(code, pc) as usize };
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let site = { read_u16_unchecked(code, pc) as usize };
                        let instance = self.stack.get_at(Self::local_at(locals_base, slot));
                        let thread_local = op == OpCode::LoadVarFieldLocal;
                        let value =
                            match self.site_load(function, site, instance, idx, thread_local) {
                                Some(value) => value,
                                None => self.load_instance_field(instance, idx, thread_local)?,
                            };
                        push_operand!(value);
                    }

                    OpCode::LoadGlobal => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let global_idx = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        if runtime_package.is_null() && self.global_is_pending(global_idx) {
                            return Err(
                                VmInternalError::GlobalReadBeforeInit { slot: global_idx }.into()
                            );
                        }
                        let value = self.load_global_in(runtime_package, global_idx);
                        push_operand!(value);
                    }

                    OpCode::StoreGlobal => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let global_idx = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        let value = self.stack.ensure_pop();
                        self.store_global_in(runtime_package, global_idx, value)?;
                        if runtime_package.is_null()
                            && let Some(pending) = self.pending_globals.as_mut()
                            && let Some(slot) = pending.get_mut(raw as usize)
                        {
                            *slot = false;
                        }
                    }

                    OpCode::LoadField | OpCode::LoadFieldLocal => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let site = { read_u16_unchecked(code, pc) as usize };
                        let top = self.stack.ensure_pop();
                        let thread_local = op == OpCode::LoadFieldLocal;
                        let value = match self.site_load(function, site, top, idx, thread_local) {
                            Some(value) => value,
                            None => self.load_instance_field(top, idx, thread_local)?,
                        };
                        push_operand!(value);
                    }

                    OpCode::StoreField | OpCode::StoreFieldLocal => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let site = { read_u16_unchecked(code, pc) as usize };
                        let new_value = self.stack.ensure_pop();
                        let instance_value = self.stack.ensure_pop();
                        let thread_local = op == OpCode::StoreFieldLocal;
                        if !self.site_store(
                            function,
                            site,
                            instance_value,
                            idx,
                            new_value,
                            thread_local,
                        ) {
                            self.store_instance_field(
                                instance_value,
                                idx,
                                new_value,
                                thread_local,
                            )?;
                        }
                    }

                    OpCode::LoadTupleField => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let top = self.stack.ensure_pop();
                        let obj_ptr = self.as_object_ptr(top, ObjectType::Tuple)?;
                        let load_result = {
                            let Object::Tuple(tuple) = self.get_object(obj_ptr) else {
                                return Err(VmInternalError::TypeError {
                                    expected: ObjectType::Tuple.into(),
                                    got: ObjectType::of(self.get_object(obj_ptr)).into(),
                                }
                                .into());
                            };
                            tuple.try_load_slot(idx).ok_or_else(|| tuple.len())
                        };
                        let value = match load_result {
                            Ok(value) => value,
                            Err(length) => {
                                return Err(self.invalid_field_access_error(idx, length));
                            }
                        };
                        push_operand!(value);
                    }

                    OpCode::VirtualLoadField => {
                        let field_index = { read_u32_unchecked(code, pc) as usize };
                        let iface_value = self.stack.ensure_pop();
                        let receiver = self.stack.ensure_pop();
                        let caller =
                            self.static_cache_identity(function, runtime_package, *frame_idx);
                        let slot =
                            self.virtual_field_slot(caller, receiver, iface_value, field_index)?;
                        let value = self.load_instance_field(receiver, slot, false)?;
                        push_operand!(value);
                    }

                    OpCode::VirtualStoreField => {
                        let field_index = { read_u32_unchecked(code, pc) as usize };
                        let iface_value = self.stack.ensure_pop();
                        let new_value = self.stack.ensure_pop();
                        let receiver = self.stack.ensure_pop();
                        let caller =
                            self.static_cache_identity(function, runtime_package, *frame_idx);
                        let slot =
                            self.virtual_field_slot(caller, receiver, iface_value, field_index)?;
                        self.store_instance_field(receiver, slot, new_value, false)?;
                    }

                    OpCode::InitField => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let new_value = self.stack.ensure_pop();
                        let instance_value = self.stack.ensure_pop();
                        self.store_instance_field(instance_value, idx, new_value, false)?;
                        push_operand!(instance_value);
                    }

                    OpCode::InitSpread => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let source_value = self.stack.ensure_pop();
                        let dest_slot = self.stack.ensure_slot_from_top(0);
                        let dest_value = self.stack[dest_slot];
                        self.init_spread(
                            dest_value,
                            source_value,
                            &function.bytecode.field_copy_sets[idx],
                        )?;
                    }

                    OpCode::Pop => {
                        let n = { read_u32_unchecked(code, pc) as usize };
                        self.stack.truncate_suffix(n);
                    }

                    OpCode::Copy => {
                        let offset = { read_u32_unchecked(code, pc) as usize };
                        let index = self.stack.ensure_slot_from_top(offset);
                        let value = self.stack[index];
                        push_operand!(value);
                    }

                    OpCode::AllocArray => {
                        let size = { read_u32_unchecked(code, pc) as usize };
                        let element_ty = self.ensure_pop_type()?;
                        let drain_range = StackIndex::from_raw(self.stack.len() - size)..;
                        let array: Vec<Value> = self.stack.drain(drain_range).collect();
                        let array_index = self.tlab.alloc_array(element_ty, array);
                        push_operand!(Value::object(array_index));
                    }

                    OpCode::AllocTuple => {
                        let size = { read_u32_unchecked(code, pc) as usize };
                        let tuple_ty = self.ensure_pop_type()?;
                        let drain_range = StackIndex::from_raw(self.stack.len() - size)..;
                        let elements: Vec<Value> = self.stack.drain(drain_range).collect();
                        let tuple = Self::tuple_at_type(tuple_ty, elements)?;
                        let tuple_index = self.tlab.alloc_tuple(tuple);
                        self.stack.push(Value::object(tuple_index));
                    }

                    OpCode::AllocMap => {
                        let n = { read_u32_unchecked(code, pc) as usize };
                        let value_ty = self.ensure_pop_type()?;
                        let key_ty = self.ensure_pop_type()?;
                        let map = if n > 0 {
                            let end_of_values = self.stack.ensure_slot_from_top(2 * n - 1);
                            let end_of_keys = self.stack.ensure_slot_from_top(n - 1);
                            let idx_of_last_key = self.stack.ensure_slot_from_top(n - 1);
                            let values = self.stack[end_of_values..end_of_keys].iter().copied();
                            let keys = self.stack[idx_of_last_key..].iter().map(|k| {
                                let obj_index = self.as_object_ptr(*k, ObjectType::String)?;
                                self.get_object(obj_index).as_string().cloned()
                            });
                            let pairs = values
                                .zip(keys)
                                .map(|(val, key_res)| key_res.map(|k| (k, val)));
                            let map = pairs.collect::<Result<IndexMap<_, _>, _>>()?;
                            self.stack.drain(end_of_values..);
                            map
                        } else {
                            IndexMap::new()
                        };
                        let obj_index = self.tlab.alloc_map(key_ty, value_ty, map);
                        push_operand!(Value::object(obj_index));
                    }

                    OpCode::ConcatStrings => {
                        let n = { read_u32_unchecked(code, pc) as usize };
                        let first = StackIndex::from_raw(self.stack.len() - n);
                        let result = self.join_strings(&self.stack[first..])?;
                        self.stack.truncate_suffix(n);
                        let value = self.alloc_joined_string(result);
                        push_operand!(value);
                    }

                    OpCode::AllocInstance => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let ntypeargs = { read_u16_unchecked(code, pc) } as usize;
                        let class_ptr = self.idx_to_ptr(ObjectIndex::from_raw(raw as usize));

                        let class_type_args: Box<[bex_vm_types::RealizedTy]> = if ntypeargs == 0 {
                            Box::default()
                        } else {
                            self.pop_type_args(ntypeargs)?.tys.into()
                        };

                        if !matches!(self.get_object(class_ptr), Object::Class(_)) {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Class.into(),
                                got: ObjectType::of(self.get_object(class_ptr)).into(),
                            }
                            .into());
                        }
                        let instance = self.tlab.alloc_instance_zeroed(class_ptr, class_type_args);
                        let instance_ptr = self.tlab.instance_ptr(instance);
                        push_operand!(Value::object(instance_ptr));
                    }

                    OpCode::InitInstance => {
                        let plan_idx = { read_u32_unchecked(code, pc) as usize };
                        let instance = self.alloc_initialized_instance(
                            &function.bytecode.class_init_plans[plan_idx],
                        )?;
                        push_operand!(instance);
                    }

                    OpCode::AllocVariant => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let enum_ptr =
                            self.object_in(runtime_package, ObjectIndex::from_raw(raw as usize));
                        let variant = self.stack.ensure_pop();
                        let (variant_count, shared) = {
                            let Object::Enum(enm) = self.get_object(enum_ptr) else {
                                return Err(VmInternalError::TypeError {
                                    expected: ObjectType::Enum.into(),
                                    got: ObjectType::of(self.get_object(enum_ptr)).into(),
                                }
                                .into());
                            };
                            #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                            let shared = variant
                                .as_int()
                                .and_then(|index| enm.shared_variants.get(index as usize))
                                .copied();
                            (enm.variants.len(), shared)
                        };
                        if let Some(variant_ptr) = shared {
                            push_operand!(Value::object(variant_ptr));
                            continue;
                        }
                        let Some(variant_index) = variant.as_int() else {
                            return Err(VmInternalError::TypeError {
                                expected: bex_vm_types::types::Type::Int,
                                got: self.type_of(&variant),
                            }
                            .into());
                        };
                        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                        if variant_index < 0 || variant_index as usize >= variant_count {
                            return Err(VmError::thrown_fresh(self.panic_to_exception_value(
                                VmPanic::IndexOutOfBounds {
                                    index: variant_index,
                                    length: variant_count,
                                },
                            )));
                        }
                        #[allow(clippy::cast_sign_loss, clippy::cast_possible_truncation)]
                        let variant_usize = variant_index as usize;
                        let variant_ptr = self.tlab.alloc(Object::Variant(Variant {
                            enm: enum_ptr,
                            index: variant_usize,
                        }));
                        push_operand!(Value::object(variant_ptr));
                    }

                    OpCode::LoadVariant => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let variant = { read_u32_unchecked(code, pc) };
                        let value = self.variant_value(
                            runtime_package,
                            ObjectIndex::from_raw(raw as usize),
                            Value::int(i64::from(variant)),
                        )?;
                        push_operand!(value);
                    }

                    OpCode::SysOp => {
                        if self.pending_call_trace.take().is_some() {
                            return Err(self.trace_attachment_error(
                                "$trace is not supported on system operations",
                            ));
                        }
                        let raw = { read_u32_unchecked(code, pc) };

                        let callee = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        let callee_value = self.load_global_in(runtime_package, callee);
                        let callee_ptr =
                            self.as_object_ptr(callee_value, FunctionType::SysOp.into())?;
                        let state = self.dispatch_sysop_yield(callee_ptr)?;
                        return Ok(Some(state));
                    }

                    OpCode::Spawn => {
                        let plan_value = self.stack.ensure_pop();
                        self.as_instance(&plan_value)?;
                        let plan = plan_value
                            .as_object_ptr()
                            .unwrap_or_else(|| unreachable!("an instance is an object"));
                        let telemetry = if self.telemetry.is_some() {
                            let caller = self.bytecode_caller(*frame_idx);
                            let actual_caller = self.frame_identity(caller);
                            let caller_pc = self.caller_pc(caller, *frame_idx, self.cur_pc);
                            let body = crate::package_baml::plan_body(self, plan_value)?;
                            let callee = self.callable_function_identity(body);
                            self.telemetry.as_mut().map(|telemetry| match callee {
                                Some(callee) => telemetry.spawn_context(
                                    actual_caller,
                                    caller_pc,
                                    callee,
                                    |caller, callee, late| unsafe {
                                        Self::register_call_path_functions(
                                            &self.heap, caller, callee, late,
                                        )
                                    },
                                ),
                                None => telemetry.hidden_spawn_context(),
                            })
                        } else {
                            None
                        };
                        return Ok(Some(VmExecState::Spawn {
                            plan,
                            telemetry,
                            context: self.current_context().clone(),
                        }));
                    }

                    OpCode::BeginTraceHook => {
                        let with_settings = read_i8_unchecked(code, pc) != 0;
                        let value = self.begin_trace_hook(*frame_idx, with_settings)?;
                        push_operand!(value);
                    }
                    OpCode::TraceHookHidden
                    | OpCode::TraceHookTiming
                    | OpCode::TraceHookSpan
                    | OpCode::TraceHookRich
                    | OpCode::TraceHookEmptySpan => {
                        let returned =
                            (self.telemetry.is_some() && !self.hooks_suppressed()).then(|| {
                                CallTrace {
                                    telemetry: crate::telemetry::TraceConfig {
                                        mode: Some(match op {
                                            OpCode::TraceHookHidden => {
                                                btel_types::InvocationMode::Hidden
                                            }
                                            OpCode::TraceHookTiming => {
                                                btel_types::InvocationMode::Timing
                                            }
                                            _ => btel_types::InvocationMode::Span,
                                        }),
                                        inputs: if op == OpCode::TraceHookEmptySpan {
                                            Some(false)
                                        } else {
                                            (op == OpCode::TraceHookRich
                                                || op == OpCode::TraceHookSpan)
                                                .then_some(true)
                                        },
                                        output: if op == OpCode::TraceHookEmptySpan {
                                            Some(false)
                                        } else {
                                            (op == OpCode::TraceHookRich
                                                || op == OpCode::TraceHookSpan)
                                                .then_some(true)
                                        },
                                        error: if op == OpCode::TraceHookEmptySpan {
                                            Some(false)
                                        } else {
                                            (op == OpCode::TraceHookRich
                                                || op == OpCode::TraceHookSpan)
                                                .then_some(true)
                                        },
                                        ..Default::default()
                                    },
                                    context: None,
                                    reservation: None,
                                }
                            });
                        self.finish_trace_hook_config(*frame_idx, returned)?;
                    }
                    OpCode::EndTraceHook => {
                        let result = self.stack.ensure_pop();
                        self.finish_trace_hook(*frame_idx, result)?;
                    }
                    OpCode::SetCallTrace => {
                        debug_assert!(
                            matches!(
                                code.get(*pc)
                                    .copied()
                                    .and_then(|byte| OpCode::try_from(byte).ok()),
                                Some(
                                    OpCode::Call
                                        | OpCode::CallExactArgs
                                        | OpCode::CallHooked
                                        | OpCode::CallLocal
                                        | OpCode::CallIndirect
                                        | OpCode::VirtualCall
                                )
                            ),
                            "SetCallTrace must be followed by a call instruction"
                        );
                        let value = self.stack.ensure_pop();
                        self.pending_call_trace = Some(self.trace_config(value)?);
                    }
                    OpCode::Call
                    | OpCode::CallExactArgs
                    | OpCode::CallHooked
                    | OpCode::CallLocal => {
                        self.thread_local_call = op == OpCode::CallLocal;
                        let raw = read_u32_unchecked(code, pc);
                        let ntypeargs = usize::from(read_u16_unchecked(code, pc));

                        let callee_global = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        let callee_value = self.load_global_in(runtime_package, callee_global);

                        if op == OpCode::CallExactArgs
                            && self.pending_call_trace.is_none()
                            && self.pending_call_type_args.is_empty()
                        {
                            let callee_ptr =
                                self.as_object_ptr(callee_value, FunctionType::Callable.into())?;
                            let callee_object: &'static Object = callee_ptr.get();
                            if let Object::Function(callee) = callee_object
                                && matches!(callee.kind, FunctionKind::Bytecode)
                                && !self.hotswap_redirects(callee)
                                && let Some(type_args) = if ntypeargs == 0 {
                                    Some(Vec::new())
                                } else {
                                    self.take_plain_static_type_args(ntypeargs, callee.arity)
                                }
                            {
                                #[expect(clippy::unnecessary_lazy_evaluations)]
                                let locals_offset = StackIndex::from_raw(
                                    self.stack.len().checked_sub(callee.arity).ok_or_else(
                                        || VmInternalError::NotEnoughItemsOnStack(callee.arity),
                                    )?,
                                );
                                self.reserve_call_frame()?;
                                let room = self.reserve_frame_room(callee)?;
                                let frame_telemetry = if self.telemetry.is_some() {
                                    self.observe_exact_call(
                                        *frame_idx,
                                        self.cur_pc,
                                        callee_ptr,
                                        callee,
                                        locals_offset,
                                        &type_args,
                                    )
                                } else {
                                    None
                                };
                                self.enter_exact_callee(
                                    self.cur_pc,
                                    *pc,
                                    callee_ptr,
                                    callee,
                                    locals_offset,
                                    frame_telemetry,
                                    room,
                                );
                                if !type_args.is_empty()
                                    && let Some(Frame::Bytecode(frame)) = self.frames.last_mut()
                                {
                                    frame.type_args = type_args.into();
                                }
                                *frame_idx = self.frames.len() - 1;
                                *function = callee;
                                runtime_package = self.runtime_package_of(function);
                                if self.should_early_yield() {
                                    return Ok(Some(VmExecState::EarlyYield));
                                }
                                *pc = 0;
                                *code = &callee.bytecode.compact.as_ref().unwrap().code;
                                *dispatch_frame_idx = *frame_idx;
                                locals_base = locals_offset.raw().wrapping_sub(1);
                                continue;
                            }
                        }

                        if let NativeDirect::Ran(state) = self.call_native_direct(
                            callee_value,
                            op == OpCode::CallLocal,
                            ntypeargs,
                            frame_idx,
                            function,
                            *pc,
                        )? {
                            return Ok(state);
                        }

                        let (callee_ptr, arg_count) = self.resolve_callable_target(callee_value)?;
                        let arg_count = match Self::recorded_call_layout(function, self.cur_pc) {
                            Some(layout) => self.remap_call_arguments(layout, callee_ptr)?,
                            None => arg_count,
                        };

                        let args_offset =
                            self.stack.len().checked_sub(arg_count + ntypeargs).ok_or(
                                VmInternalError::NotEnoughItemsOnStack(arg_count + ntypeargs),
                            )?;
                        let locals_offset = StackIndex::from_raw(args_offset);

                        let Frame::Bytecode(bf) = &mut self.frames[*frame_idx] else {
                            verifier_unreachable!()
                        };
                        bf.instruction_ptr = *pc;

                        let result = if ntypeargs == 0 && self.pending_call_type_args.is_empty() {
                            self.execute_call_from_locals_offset(
                                callee_ptr,
                                locals_offset,
                                arg_count,
                                frame_idx,
                                function,
                            )
                        } else {
                            let type_args =
                                self.take_type_args_below_values(ntypeargs, arg_count)?;
                            self.execute_call_from_locals_offset_with_owned_type_args(
                                callee_ptr,
                                locals_offset,
                                arg_count,
                                type_args.tys,
                                frame_idx,
                                function,
                            )
                        };
                        return result;
                    }

                    OpCode::VirtualCall => {
                        let nargs = read_u16_unchecked(code, pc) as usize;
                        let ntypeargs = usize::from(read_u16_unchecked(code, pc));
                        let self_arg = usize::from(read_u16_unchecked(code, pc));

                        if let Some(callee) = self.enter_cached_virtual_call(
                            [nargs, ntypeargs, self_arg],
                            *frame_idx,
                            function,
                            runtime_package,
                            *pc,
                        )? {
                            *frame_idx = self.frames.len() - 1;
                            *function = callee;
                            runtime_package = self.runtime_package_of(function);
                            if self.should_early_yield() {
                                return Ok(Some(VmExecState::EarlyYield));
                            }
                            *pc = 0;
                            *code = &callee.bytecode.compact.as_ref().unwrap().code;
                            *dispatch_frame_idx = *frame_idx;
                            locals_base = self.frame_locals_base(*frame_idx);
                            continue;
                        }

                        let method_value = self.stack.ensure_pop();
                        let iface_value = self.stack.ensure_pop();

                        let method_type_args = if ntypeargs == 0 {
                            None
                        } else {
                            Some(self.take_type_args_below_values(ntypeargs, nargs)?)
                        };

                        let args_offset = self
                            .stack
                            .len()
                            .checked_sub(nargs)
                            .ok_or(VmInternalError::NotEnoughItemsOnStack(nargs))?;
                        let receiver = self.stack[StackIndex::from_raw(args_offset + self_arg)];
                        let iface_ptr = self.as_object_ptr(iface_value, ObjectType::Type)?;
                        let caller =
                            self.static_cache_identity(function, runtime_package, *frame_idx);
                        let probe = {
                            let mut scratch = None;
                            match self.virtual_site_query(caller, receiver, iface_ptr, &mut scratch)
                            {
                                Some(query) => match self.static_virtual_call_cache.get(&query) {
                                    Some(target) => Ok((
                                        target.callee.ptr(),
                                        Self::seed_frame_type_args(
                                            &target.frame_type_args,
                                            method_type_args.as_ref(),
                                        ),
                                        target.arg_count,
                                    )),
                                    None => Err(Some(query.to_key())),
                                },
                                None => Err(None),
                            }
                        };
                        let (callee_ptr, type_args, known_arg_count) = match probe {
                            Ok(hit) => hit,
                            Err(cache_key) => {
                                let method_name = self.as_string(&method_value)?.to_string();
                                let (iface_qtn, iface_args) =
                                    self.interface_operand_parts(iface_ptr);
                                let self_ty = bex_vm_types::RealizedTy::from(
                                    self.value_concrete_ty(receiver).unwrap_or_else(|| {
                                        unreachable!(
                                        "value of kind {:?} cannot be a virtual-call dispatch argument",
                                            self.type_of(&receiver)
                                        )
                                    }),
                                );
                                let resolver =
                                    crate::package_baml::ImplResolver::for_value(self, receiver);
                                let implementation = resolver
                                    .resolve_implementation(&self_ty, iface_qtn, iface_args)
                                    .ok_or_else(|| VmInternalError::UnresolvedVirtualCall {
                                        method: method_name.clone(),
                                    })?;
                                let (callee, frame) = resolver
                                    .implementation_method(&implementation, method_name.as_str())?;
                                let cacheable = implementation.is_static();
                                let type_args =
                                    Self::seed_frame_type_args(&frame, method_type_args.as_ref());
                                if cacheable && let Some(cache_key) = cache_key {
                                    let arg_count =
                                        match Self::recorded_call_layout(function, self.cur_pc) {
                                            None => Some(nargs),
                                            Some(layout) => self
                                                .callee_params(callee)?
                                                .layout_is(layout)
                                                .then(|| layout.len()),
                                        };
                                    let shared_frame_type_args =
                                        self.shareable_frame_type_args(&frame);
                                    self.static_virtual_call_cache.insert(
                                        cache_key,
                                        StaticVirtualCallTarget {
                                            callee: Weak::new(callee),
                                            frame_type_args: frame,
                                            shared_frame_type_args,
                                            arg_count,
                                        },
                                    );
                                }
                                (callee, type_args, None)
                            }
                        };
                        let nargs = match known_arg_count {
                            Some(count) => count,
                            None => match Self::recorded_call_layout(function, self.cur_pc) {
                                Some(layout) => self.remap_call_arguments(layout, callee_ptr)?,
                                None => nargs,
                            },
                        };

                        let locals_offset = StackIndex::from_raw(args_offset);

                        let Frame::Bytecode(bf) = &mut self.frames[*frame_idx] else {
                            verifier_unreachable!()
                        };
                        bf.instruction_ptr = *pc;

                        let result = if type_args.is_empty()
                            && method_type_args.is_none()
                            && self.pending_call_type_args.is_empty()
                        {
                            self.execute_call_from_locals_offset(
                                callee_ptr,
                                locals_offset,
                                nargs,
                                frame_idx,
                                function,
                            )
                        } else {
                            self.execute_call_from_locals_offset_with_owned_type_args(
                                callee_ptr,
                                locals_offset,
                                nargs,
                                type_args,
                                frame_idx,
                                function,
                            )
                        };
                        return result;
                    }

                    OpCode::CallIndirect => {
                        let Frame::Bytecode(bf) = &mut self.frames[*frame_idx] else {
                            verifier_unreachable!()
                        };
                        bf.instruction_ptr = *pc;

                        let callee_slot = self.stack.ensure_stack_top();
                        let callee_value = self.stack[callee_slot];
                        let callee_ptr =
                            self.as_object_ptr(callee_value, FunctionType::Callable.into())?;
                        if let Some(callee) =
                            self.enter_indirect_bytecode_call(callee_ptr, *frame_idx, function)?
                        {
                            *frame_idx = self.frames.len() - 1;
                            *function = callee;
                            runtime_package = self.runtime_package_of(function);
                            if self.should_early_yield() {
                                return Ok(Some(VmExecState::EarlyYield));
                            }
                            *pc = 0;
                            *code = &callee.bytecode.compact.as_ref().unwrap().code;
                            *dispatch_frame_idx = *frame_idx;
                            locals_base = self.frame_locals_base(*frame_idx);
                            continue;
                        }
                        let obj = self.get_object(callee_ptr);

                        if let Object::HostClosure(host_closure) = obj {
                            let arity = host_closure.arity;
                            let trace = self.pending_call_trace.take();
                            let _popped_callee = self.stack.ensure_pop();
                            let arity = match Self::recorded_call_layout(function, self.cur_pc) {
                                Some(layout) => self.remap_call_arguments(layout, callee_ptr)?,
                                None => arity,
                            };
                            debug_assert!(
                                self.stack.len() >= arity,
                                "HostClosure CallIndirect: operand stack holds {} slots but declared arity is {arity}",
                                self.stack.len(),
                            );
                            let args_offset = self
                                .stack
                                .len()
                                .checked_sub(arity)
                                .ok_or(VmInternalError::NotEnoughItemsOnStack(arity))?;
                            let user_args: Vec<Value> = self
                                .stack
                                .drain(StackIndex::from_raw(args_offset)..)
                                .collect();

                            let state = self.host_closure_call_sysop(callee_ptr, user_args, trace);
                            return Ok(Some(state));
                        } else if let Object::BoundMethod(bm) = obj {
                            let func_obj = unsafe { bm.function.get() };
                            let full_arity = match func_obj {
                                Object::Function(f) => f.arity,
                                _ => {
                                    return Err(VmInternalError::TypeError {
                                        expected: FunctionType::Callable.into(),
                                        got: ObjectType::of(func_obj).into(),
                                    }
                                    .into());
                                }
                            };
                            debug_assert!(
                                full_arity >= 1,
                                "BoundMethod's inner function must have self parameter"
                            );
                            let receiver = bm.receiver;
                            let _popped = self.stack.ensure_pop();
                            let recorded = Self::recorded_call_layout(function, self.cur_pc);
                            let pushed =
                                recorded.map_or(full_arity - 1, baml_type::CallLayout::len);
                            let args_offset = self
                                .stack
                                .len()
                                .checked_sub(pushed)
                                .ok_or(VmInternalError::NotEnoughItemsOnStack(pushed))?;
                            self.stack
                                .try_insert(args_offset, receiver)
                                .map_err(|panic| {
                                    VmError::thrown_fresh(self.panic_to_exception_value(panic))
                                })?;
                            let full_arity = match recorded {
                                Some(layout) => {
                                    let mut caller = layout.clone();
                                    caller.0.insert(0, None);
                                    self.remap_call_arguments(&caller, callee_ptr)?
                                }
                                None => full_arity,
                            };
                            let locals_offset = StackIndex::from_raw(args_offset);
                            if let Some(state) = self.execute_call_from_locals_offset(
                                callee_ptr,
                                locals_offset,
                                full_arity,
                                frame_idx,
                                function,
                            )? {
                                return Ok(Some(state));
                            }
                        } else {
                            let (callee_ptr, arg_count) =
                                self.resolve_callable_target(callee_value)?;
                            let _popped_callee = self.stack.ensure_pop();
                            let arg_count = match Self::recorded_call_layout(function, self.cur_pc)
                            {
                                Some(layout) => self.remap_call_arguments(layout, callee_ptr)?,
                                None => arg_count,
                            };
                            let args_offset = self
                                .stack
                                .len()
                                .checked_sub(arg_count)
                                .ok_or(VmInternalError::NotEnoughItemsOnStack(arg_count))?;
                            let locals_offset = StackIndex::from_raw(args_offset);
                            if let Some(state) = self.execute_call_from_locals_offset(
                                callee_ptr,
                                locals_offset,
                                arg_count,
                                frame_idx,
                                function,
                            )? {
                                return Ok(Some(state));
                            }
                        }
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                        return Ok(None);
                    }

                    OpCode::Return => {
                        let result = self.stack.get_at(self.stack.ensure_stack_top());

                        let Frame::Bytecode(bf) = &mut self.frames[*frame_idx] else {
                            unreachable!()
                        };
                        let locals_offset = bf.locals_offset;
                        let frame_telemetry = bf.telemetry.take();

                        if matches!(
                            function.body_meta,
                            Some(bex_vm_types::FunctionMeta::ModelInvoke)
                        ) {
                            self.charge_model_usage(result);
                        }
                        if let Some(frame_telemetry) = frame_telemetry {
                            self.complete_bytecode_invocation_with_function(
                                *frame_idx,
                                function,
                                frame_telemetry,
                                InvocationOutcome::Ok,
                                Some(result),
                            );
                        } else {
                            self.end_manual_activation(*frame_idx);
                        }

                        self.leave_returning_frame_slots(locals_offset);
                        self.pop_finished_bytecode_frame();
                        if self.telemetry.is_some() {
                            let context = self.current_context().clone();
                            if let Some(telemetry) = &mut self.telemetry {
                                telemetry.set_context(context);
                            }
                        }
                        if !self.frames.is_empty() {
                            *frame_idx = self.frames.len() - 1;
                        }
                        if self.frames.is_empty() {
                            return Ok(Some(VmExecState::Complete(self.stack.ensure_pop())));
                        }

                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                        if let Frame::Bytecode(caller) = &self.frames[*frame_idx] {
                            let caller_function = match caller.function.get() {
                                Object::Function(caller_fn) => caller_fn,
                                _ => self.load_function(*frame_idx)?,
                            };
                            let next = self.resume_state(*frame_idx, caller_function);
                            *pc = next.pc;
                            *code = next.code;
                            *function = next.function;
                            locals_base = next.locals_base;
                            runtime_package = next.runtime_package;
                            *dispatch_frame_idx = *frame_idx;
                            continue;
                        }
                        return Ok(None);
                    }

                    OpCode::Await => {
                        const AWAIT_OPCODE_LEN: usize = 1;
                        let value = self.stack.ensure_stack_top();
                        let wanted_type = bex_vm_types::types::FutureType::Any;
                        let index = self.as_object_ptr(self.stack[value], wanted_type.into())?;
                        let ready_value = {
                            let Object::Future(awaiting) = self.get_object(index) else {
                                return Err(VmInternalError::TypeError {
                                    expected: wanted_type.into(),
                                    got: ObjectType::of(self.get_object(index)).into(),
                                }
                                .into());
                            };
                            match awaiting.read() {
                                FutureRead::Pending(future_id) => {
                                    *pc -= AWAIT_OPCODE_LEN;
                                    self.begin_telemetry_wait(*frame_idx);
                                    return Ok(Some(VmExecState::Await(future_id)));
                                }
                                FutureRead::Ready(v) => v,
                                FutureRead::Error(value) => {
                                    awaiting.mark_observed();
                                    let trace = awaiting.error_trace();
                                    let thrown = if trace.is_empty() {
                                        VmThrown {
                                            value,
                                            throw_kind: bex_vm_types::errors::ThrowKind::Rethrow,
                                            context: None,
                                        }
                                    } else {
                                        let context =
                                            self.alloc_error_context(value, &trace, Value::NULL);
                                        VmThrown::rethrow(value, context)
                                    };
                                    return Err(VmError::Thrown(thrown));
                                }
                                FutureRead::Cancelled => {
                                    let value = self.panic_to_exception_value(VmPanic::Cancelled);
                                    return Err(VmError::Thrown(VmThrown::fresh(value)));
                                }
                                FutureRead::InternalError(future_id) => {
                                    *pc -= AWAIT_OPCODE_LEN;
                                    self.begin_telemetry_wait(*frame_idx);
                                    return Ok(Some(VmExecState::Await(future_id)));
                                }
                            }
                        };
                        self.stack.replace_top_n::<1>(ready_value);
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                    }

                    OpCode::Throw | OpCode::Rethrow => {
                        let thrown = if op == OpCode::Rethrow {
                            let context = self.stack.ensure_pop();
                            VmThrown::rethrow(self.stack.ensure_pop(), context)
                        } else {
                            VmThrown::fresh(self.stack.ensure_pop())
                        };
                        if let Some(Frame::Bytecode(bf)) = self.frames.get_mut(*frame_idx) {
                            bf.instruction_ptr = *pc;
                        }
                        self.try_unwind_exception(frame_idx, function, thrown)?;
                        if let Some(Frame::Bytecode(bf)) = self.frames.get(*frame_idx) {
                            *pc = bf.instruction_ptr;
                        }
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                        return Ok(None);
                    }

                    OpCode::Jump => {
                        let offset = read_i32_unchecked(code, pc);
                        *pc = Self::branch_target(*pc, offset);
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                    }

                    OpCode::PopJumpIfFalse | OpCode::PopJumpIfTrue => {
                        let offset = read_i32_unchecked(code, pc);
                        let cond = self.stack.ensure_pop();
                        if Self::pop_jump_taken(op, cond) {
                            *pc = Self::branch_target(*pc, offset);
                        }
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                    }

                    OpCode::JumpIfLocalsCmp | OpCode::JumpIfLocalConstCmp => {
                        let cmp: OpCode = std::mem::transmute(*code.get_unchecked(*pc));
                        *pc += 1;
                        let a = { read_u32_unchecked(code, pc) as usize };
                        let b = { read_u32_unchecked(code, pc) as usize };
                        let offset = read_i32_unchecked(code, pc);
                        let l = self.stack.get_at(Self::local_at(locals_base, a));
                        let r = if op == OpCode::JumpIfLocalsCmp {
                            self.stack.get_at(Self::local_at(locals_base, b))
                        } else {
                            function.bytecode.resolved_constants[b]
                        };
                        if Self::int_compare(cmp, l, r) {
                            *pc = Self::branch_target(*pc, offset);
                        }
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                    }

                    OpCode::JumpIfFalse => {
                        let offset = read_i32_unchecked(code, pc);
                        let top_slot = self.stack.ensure_stack_top();
                        let cond = self.stack[top_slot];
                        if Self::jump_if_false_taken(cond) {
                            *pc = Self::branch_target(*pc, offset);
                        }
                    }

                    OpCode::JumpTable => {
                        let table_idx = read_u32_unchecked(code, pc) as usize;
                        let default_offset = read_i32_unchecked(code, pc);
                        let discriminant = self.stack.ensure_pop();
                        let Some(value) = discriminant.as_int() else {
                            return Err(VmInternalError::TypeError {
                                expected: bex_vm_types::types::Type::Int,
                                got: self.type_of(&discriminant),
                            }
                            .into());
                        };
                        let compact = function.bytecode.compact.as_ref().unwrap();
                        let compact_table = &compact.jump_tables[table_idx];
                        let offset = compact_table.lookup(value).unwrap_or(default_offset);
                        *pc = (*pc as i64 + offset as i64) as usize;
                        if self.should_early_yield() {
                            return Ok(Some(VmExecState::EarlyYield));
                        }
                    }

                    OpCode::Discriminant => {
                        let value = self.stack.ensure_pop();
                        let Some(object_idx) = value.as_object_ptr() else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Variant.into(),
                                got: self.type_of(&value),
                            }
                            .into());
                        };
                        let variant_index = {
                            let Object::Variant(variant) = self.get_object(object_idx) else {
                                return Err(VmInternalError::TypeError {
                                    expected: ObjectType::Variant.into(),
                                    got: ObjectType::of(self.get_object(object_idx)).into(),
                                }
                                .into());
                            };
                            variant.index
                        };
                        #[allow(clippy::cast_possible_wrap)]
                        let discriminant = variant_index as i64;
                        push_operand!(Value::int(discriminant));
                    }

                    OpCode::TypeTag => {
                        let value = self.stack.get_at(self.stack.ensure_stack_top());
                        let tag = value_type_tag(value);
                        self.stack.replace_top_n::<1>(Value::int(tag));
                    }

                    OpCode::IsType => {
                        let const_idx = { read_u32_unchecked(code, pc) as usize };
                        let value = self.stack.ensure_pop();
                        let raw_const = &function.bytecode.constants[const_idx];
                        let resolved_const = function.bytecode.resolved_constants[const_idx];
                        let result = self.value_matches_type_constant(
                            *frame_idx,
                            value,
                            raw_const,
                            resolved_const,
                        )?;
                        push_operand!(Value::bool(result));
                    }

                    OpCode::NarrowBind => {
                        let const_idx = { read_u32_unchecked(code, pc) as usize };
                        let destination = { read_u32_unchecked(code, pc) as usize };
                        let value = self.stack.ensure_pop();
                        let raw_const = &function.bytecode.constants[const_idx];
                        let resolved_const = function.bytecode.resolved_constants[const_idx];
                        let matched = self.value_matches_type_constant(
                            *frame_idx,
                            value,
                            raw_const,
                            resolved_const,
                        )?;
                        if matched {
                            let Frame::Bytecode(bf) = &self.frames[*frame_idx] else {
                                unreachable!()
                            };
                            let destination =
                                Self::local_slot_stack_index(bf.locals_offset, destination);
                            self.stack[destination] = value;
                        }
                        push_operand!(Value::bool(matched));
                    }

                    OpCode::DenseTag => {
                        let table_idx = read_u32_unchecked(code, pc) as usize;
                        let popped = self.stack.ensure_pop();
                        let Some(value) = popped.as_int() else {
                            return Err(VmInternalError::TypeError {
                                expected: bex_vm_types::types::Type::Int,
                                got: self.type_of(&popped),
                            }
                            .into());
                        };
                        let arm = function.bytecode.switch_tables[table_idx].arm_of(value);
                        push_operand!(Value::int(arm.map_or(-1, i64::from)));
                    }

                    OpCode::Unreachable => {
                        return Err(VmError::thrown_fresh(
                            self.panic_to_exception_value(VmPanic::Unreachable),
                        ));
                    }

                    OpCode::MakeCell => {
                        let value = self.stack.ensure_pop();
                        let cell = Object::Cell(bex_vm_types::types::Cell::new(value));
                        let ptr = self.tlab.alloc(cell);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::MakeClosure => {
                        let obj_idx_raw = { read_u32_unchecked(code, pc) as usize };
                        let capture_count = { read_u16_unchecked(code, pc) as usize };
                        let ntypeargs = { read_u16_unchecked(code, pc) as usize };
                        let mut captures = Vec::with_capacity(capture_count);
                        for _ in 0..capture_count {
                            captures.push(self.stack.ensure_pop());
                        }
                        captures.reverse();

                        let captured_type_args = self.pop_type_args(ntypeargs)?;

                        let function_ptr = self.idx_to_ptr(ObjectIndex::from_raw(obj_idx_raw));
                        let closure = Object::Closure(Closure {
                            function: function_ptr,
                            captures: captures.into_boxed_slice(),
                            captured_type_args: captured_type_args.tys.into_boxed_slice(),
                            identity_id: bex_vm_types::IdentityId::new(),
                        });
                        let ptr = self.tlab.alloc(closure);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::LoadType => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let identity =
                            self.static_cache_identity(function, runtime_package, *frame_idx);
                        let cached = identity
                            .and_then(|identity| self.cached_load_type(identity, idx, *frame_idx));
                        let value = match cached {
                            Some(ty) => Value::object(ty),
                            None => self.load_type_uncached(function, identity, idx, *frame_idx)?,
                        };
                        push_operand!(value);
                    }

                    OpCode::SatisfiesBound => {
                        let bound = self.stack.ensure_pop();
                        let value = self.stack.ensure_pop();
                        let satisfied = self.satisfies_bound(value, bound)?;
                        push_operand!(Value::bool(satisfied));
                    }

                    OpCode::BindType => {
                        let slot = read_u32_unchecked(code, pc) as usize;
                        let value = self.stack.ensure_pop();
                        let type_value = self.type_operand_value(value)?;
                        let Frame::Bytecode(frame) = &mut self.frames[*frame_idx] else {
                            unreachable!("compact bytecode runs in a bytecode frame")
                        };
                        let type_args = frame.type_args.to_mut();
                        type_args.resize(slot + 1, bex_vm_types::RealizedTy::unknown());
                        type_args[slot] = type_value.ty;
                    }
                    OpCode::LoadCurrentPackage => {
                        let ordinal = read_u32_unchecked(code, pc) as usize;
                        let value =
                            crate::package_reflect::reflect::current_package_value(self, ordinal);
                        push_operand!(value);
                    }

                    OpCode::MakeBoundMethod => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let global_idx = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        let receiver = self.stack.ensure_pop();
                        let callee_value = self.load_global_in(runtime_package, global_idx);
                        let function_ptr =
                            self.as_object_ptr(callee_value, FunctionType::Callable.into())?;
                        let type_args = self.receiver_type_args(receiver)?;
                        let bound = Object::BoundMethod(BoundMethod {
                            function: function_ptr,
                            receiver,
                            type_args,
                        });
                        let ptr = self.tlab.alloc(bound);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::MakeGenericBoundMethod => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let global_idx = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        let ntypeargs = { read_u16_unchecked(code, pc) as usize };
                        let receiver = self.stack.ensure_pop();
                        let type_args = self.pop_type_args(ntypeargs)?;
                        let callee_value = self.load_global_in(runtime_package, global_idx);
                        let function_ptr =
                            self.as_object_ptr(callee_value, FunctionType::Callable.into())?;
                        let bound = Object::BoundMethod(BoundMethod {
                            function: function_ptr,
                            receiver,
                            type_args: type_args.tys.into_boxed_slice(),
                        });
                        let ptr = self.tlab.alloc(bound);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::MakeVirtualBoundMethod => {
                        let ntypeargs = read_u16_unchecked(code, pc) as usize;
                        let method_value = self.stack.ensure_pop();
                        let method_name = self.as_string(&method_value)?.to_string();
                        let iface_value = self.stack.ensure_pop();
                        let method_type_args = self.pop_type_args(ntypeargs)?;
                        let receiver = self.stack.ensure_pop();
                        let self_ty = bex_vm_types::RealizedTy::from(
                            self.value_concrete_ty(receiver).unwrap_or_else(|| {
                                unreachable!(
                                    "value of kind {:?} cannot be a virtual bound-method receiver",
                                    self.type_of(&receiver)
                                )
                            }),
                        );
                        let (function_ptr, type_args) = self.resolve_virtual_method(
                            receiver,
                            &self_ty,
                            iface_value,
                            &method_name,
                            method_type_args,
                        )?;
                        let bound = Object::BoundMethod(BoundMethod {
                            function: function_ptr,
                            receiver,
                            type_args: type_args.into_boxed_slice(),
                        });
                        let ptr = self.tlab.alloc(bound);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::MakeVirtualFunction => {
                        let ntypeargs = read_u16_unchecked(code, pc) as usize;
                        let method_value = self.stack.ensure_pop();
                        let method_name = self.as_string(&method_value)?.to_string();
                        let iface_value = self.stack.ensure_pop();
                        let method_type_args = self.pop_type_args(ntypeargs)?;
                        let self_type_value = self.stack.ensure_pop();
                        let self_ty = {
                            let self_ptr = self.as_object_ptr(self_type_value, ObjectType::Type)?;
                            match self.get_object(self_ptr) {
                                Object::Type(type_value) => type_value.ty.clone(),
                                other => unreachable!(
                                    "as_object_ptr(Type) guarantees a Type object, found {:?}",
                                    ObjectType::of(other)
                                ),
                            }
                        };
                        let (function_ptr, type_args) = self.resolve_virtual_method(
                            self_type_value,
                            &self_ty,
                            iface_value,
                            &method_name,
                            method_type_args,
                        )?;
                        let closure = Object::Closure(bex_vm_types::types::Closure {
                            function: function_ptr,
                            captures: Box::new([]),
                            captured_type_args: type_args.into_boxed_slice(),
                            identity_id: bex_vm_types::IdentityId::new(),
                        });
                        let ptr = self.tlab.alloc(closure);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::MakeGenericFunction => {
                        let raw = { read_u32_unchecked(code, pc) };
                        let function_global = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                        let ntypeargs = { read_u16_unchecked(code, pc) as usize };
                        let type_args = self.pop_type_args(ntypeargs)?;
                        let gf = Object::GenericFunction(bex_vm_types::GenericFunction {
                            function: function_global,
                            type_args: type_args.tys.into_boxed_slice(),
                            runtime_package,
                        });
                        let ptr = self.tlab.alloc(gf);
                        push_operand!(Value::object(ptr));
                    }

                    OpCode::MakeGenericFunctionFromValue => {
                        let ntypeargs = { read_u16_unchecked(code, pc) as usize };
                        let callable = self.stack.ensure_pop();
                        let type_args = self.pop_type_args(ntypeargs)?;
                        let callable_ptr =
                            self.as_object_ptr(callable, FunctionType::Callable.into())?;
                        if let Object::BoundMethod(method) = self.get_object(callable_ptr) {
                            let mut method = method.clone();
                            let mut carried = method.type_args.into_vec();
                            carried.extend(type_args.tys);
                            method.type_args = carried.into_boxed_slice();
                            let ptr = self.tlab.alloc(Object::BoundMethod(method));
                            push_operand!(Value::object(ptr));
                            continue;
                        }
                        let wrap: Option<(HeapPtr, Vec<Value>, Vec<bex_vm_types::RealizedTy>)> =
                            match self.get_object(callable_ptr) {
                                Object::Function(_) => Some((callable_ptr, Vec::new(), Vec::new())),
                                Object::Closure(c) => Some((
                                    c.function,
                                    c.captures.to_vec(),
                                    c.captured_type_args.to_vec(),
                                )),
                                _ => None,
                            };
                        match wrap {
                            Some((function_ptr, captures, mut captured_type_args)) => {
                                captured_type_args.extend(type_args.tys);
                                let closure = Object::Closure(Closure {
                                    function: function_ptr,
                                    captures: captures.into_boxed_slice(),
                                    captured_type_args: captured_type_args.into_boxed_slice(),
                                    identity_id: bex_vm_types::IdentityId::new(),
                                });
                                let ptr = self.tlab.alloc(closure);
                                push_operand!(Value::object(ptr));
                            }
                            None => push_operand!(callable),
                        }
                    }

                    OpCode::LoadDeref => {
                        let slot = { read_u32_unchecked(code, pc) as usize };
                        let Frame::Bytecode(bf) = &self.frames[*frame_idx] else {
                            unreachable!()
                        };
                        let cell_value =
                            self.stack[Self::local_slot_stack_index(bf.locals_offset, slot)];
                        let Some(cell_ptr) = cell_value.as_object_ptr() else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: self.type_of(&cell_value),
                            }
                            .into());
                        };
                        let obj = unsafe { cell_ptr.get() };
                        let Object::Cell(cell) = obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: ObjectType::of(obj).into(),
                            }
                            .into());
                        };
                        push_operand!(cell.load());
                    }

                    OpCode::StoreDeref => {
                        let slot = { read_u32_unchecked(code, pc) as usize };
                        let value = self.stack.ensure_pop();
                        let Frame::Bytecode(bf) = &self.frames[*frame_idx] else {
                            unreachable!()
                        };
                        let cell_value =
                            self.stack[Self::local_slot_stack_index(bf.locals_offset, slot)];
                        let Some(cell_ptr) = cell_value.as_object_ptr() else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: self.type_of(&cell_value),
                            }
                            .into());
                        };
                        let obj = unsafe { cell_ptr.get() };
                        let Object::Cell(cell) = obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: ObjectType::of(obj).into(),
                            }
                            .into());
                        };
                        cell.store(value);
                    }

                    OpCode::LoadCapture => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let Frame::Bytecode(bf) = &self.frames[*frame_idx] else {
                            unreachable!()
                        };
                        let closure_ptr = bf.function;
                        let obj = unsafe { closure_ptr.get() };
                        let Object::Closure(closure) = obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Closure.into(),
                                got: ObjectType::of(obj).into(),
                            }
                            .into());
                        };
                        let cell_value = closure.captures[idx];
                        let Some(cell_ptr) = cell_value.as_object_ptr() else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: self.type_of(&cell_value),
                            }
                            .into());
                        };
                        let cell_obj = unsafe { cell_ptr.get() };
                        let Object::Cell(cell) = cell_obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: ObjectType::of(cell_obj).into(),
                            }
                            .into());
                        };
                        push_operand!(cell.load());
                    }

                    OpCode::StoreCapture => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let value = self.stack.ensure_pop();
                        let Frame::Bytecode(bf) = &self.frames[*frame_idx] else {
                            unreachable!()
                        };
                        let closure_ptr = bf.function;
                        let obj = unsafe { closure_ptr.get() };
                        let Object::Closure(closure) = obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Closure.into(),
                                got: ObjectType::of(obj).into(),
                            }
                            .into());
                        };
                        let cell_value = closure.captures[idx];
                        let Some(cell_ptr) = cell_value.as_object_ptr() else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: self.type_of(&cell_value),
                            }
                            .into());
                        };
                        let cell_obj = unsafe { cell_ptr.get() };
                        let Object::Cell(cell) = cell_obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Cell.into(),
                                got: ObjectType::of(cell_obj).into(),
                            }
                            .into());
                        };
                        cell.store(value);
                    }

                    OpCode::CaptureRef => {
                        let idx = { read_u32_unchecked(code, pc) as usize };
                        let Frame::Bytecode(bf) = &self.frames[*frame_idx] else {
                            unreachable!()
                        };
                        let closure_ptr = bf.function;
                        let obj = unsafe { closure_ptr.get() };
                        let Object::Closure(closure) = obj else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Closure.into(),
                                got: ObjectType::of(obj).into(),
                            }
                            .into());
                        };
                        push_operand!(closure.captures[idx]);
                    }

                    OpCode::ContainerLen | OpCode::ContainerLenLocal => {
                        let thread_local = op == OpCode::ContainerLenLocal;
                        let container = self.stack.ensure_pop();
                        let Some(ptr) = container.as_object_ptr() else {
                            return Err(VmInternalError::TypeError {
                                expected: ObjectType::Array.into(),
                                got: self.type_of(&container),
                            }
                            .into());
                        };
                        #[allow(clippy::cast_possible_wrap)]
                        let len = match self.get_object(ptr) {
                            Object::Array(arr) if thread_local => {
                                arr.lock_thread_local().len() as i64
                            }
                            Object::Uint8Array(bytes) if thread_local => {
                                bytes.lock_thread_local().len() as i64
                            }
                            Object::Map(map) if thread_local => {
                                map.lock_thread_local().len() as i64
                            }
                            Object::Array(arr) => arr.len() as i64,
                            Object::Uint8Array(bytes) => bytes.len() as i64,
                            Object::Tuple(tuple) => tuple.len() as i64,
                            Object::Map(map) => map.len() as i64,
                            Object::String(s) => s.byte_len() as i64,
                            other => {
                                return Err(VmInternalError::TypeError {
                                    expected: ObjectType::Array.into(),
                                    got: ObjectType::of(other).into(),
                                }
                                .into());
                            }
                        };
                        push_operand!(Value::int(len));
                    }

                    OpCode::LoadArrayElement | OpCode::LoadArrayElementLocal => {
                        let thread_local = op == OpCode::LoadArrayElementLocal;
                        let index_value = self.stack.ensure_pop();
                        let array_value = self.stack.ensure_pop();
                        let array_obj_index = self.as_object_ptr(array_value, ObjectType::Array)?;
                        let Some(i) = index_value.as_int() else {
                            return Err(VmInternalError::TypeError {
                                expected: bex_vm_types::types::Type::Int,
                                got: self.type_of(&index_value),
                            }
                            .into());
                        };
                        let load_result: Result<Value, (i64, usize)> = {
                            match self.get_object(array_obj_index) {
                                Object::Array(arr) => {
                                    let guard = if thread_local {
                                        arr.lock_thread_local()
                                    } else {
                                        arr.lock()
                                    };
                                    let len = guard.len();
                                    match crate::array_index::resolve_index(i, len) {
                                        Some(idx) => Ok(guard[idx]),
                                        None => Err((i, len)),
                                    }
                                }
                                Object::Uint8Array(bytes) => {
                                    let guard = if thread_local {
                                        bytes.lock_thread_local()
                                    } else {
                                        bytes.lock()
                                    };
                                    let len = guard.len();
                                    match crate::array_index::resolve_index(i, len) {
                                        Some(idx) => Ok(Value::int(i64::from(guard[idx]))),
                                        None => Err((i, len)),
                                    }
                                }
                                other => {
                                    return Err(VmInternalError::TypeError {
                                        expected: ObjectType::Array.into(),
                                        got: ObjectType::of(other).into(),
                                    }
                                    .into());
                                }
                            }
                        };
                        let element = match load_result {
                            Ok(v) => v,
                            Err((idx, len)) => {
                                return Err(VmError::thrown_fresh(self.panic_to_exception_value(
                                    VmPanic::IndexOutOfBounds {
                                        index: idx,
                                        length: len,
                                    },
                                )));
                            }
                        };
                        push_operand!(element);
                    }

                    OpCode::LoadMapElement => {
                        unreachable!("map indexing must be lowered through baml.Map.index");
                    }

                    OpCode::StoreArrayElement | OpCode::StoreArrayElementLocal => {
                        let thread_local = op == OpCode::StoreArrayElementLocal;
                        let new_value = self.stack.ensure_pop();
                        let index_value = self.stack.ensure_pop();
                        let array_value = self.stack.ensure_pop();
                        let array_object_index =
                            self.as_object_ptr(array_value, ObjectType::Array)?;
                        let Some(i) = index_value.as_int() else {
                            return Err(VmInternalError::TypeError {
                                expected: bex_vm_types::types::Type::Int,
                                got: self.type_of(&index_value),
                            }
                            .into());
                        };
                        let new_value_u8: Option<u8> =
                            new_value.as_int().map(|v| (v.cast_unsigned() & 0xFF) as u8);
                        let store_result: Result<(), (i64, usize)> = {
                            match self.get_object(array_object_index) {
                                Object::Array(arr) => {
                                    let debt = self.tlab.alloc_debt();
                                    let mut guard = if thread_local {
                                        arr.lock_mut_thread_local(debt)
                                    } else {
                                        arr.lock_mut(debt)
                                    };
                                    let len = guard.len();
                                    match crate::array_index::resolve_index(i, len) {
                                        Some(idx) => {
                                            guard[idx] = new_value;
                                            Ok(())
                                        }
                                        None => Err((i, len)),
                                    }
                                }
                                Object::Uint8Array(bytes) => {
                                    let Some(byte_v) = new_value_u8 else {
                                        return Err(VmInternalError::TypeError {
                                            expected: bex_vm_types::types::Type::Int,
                                            got: self.type_of(&new_value),
                                        }
                                        .into());
                                    };
                                    let debt = self.tlab.alloc_debt();
                                    let mut guard = if thread_local {
                                        bytes.lock_mut_thread_local(debt)
                                    } else {
                                        bytes.lock_mut(debt)
                                    };
                                    let len = guard.len();
                                    match crate::array_index::resolve_index(i, len) {
                                        Some(idx) => {
                                            guard[idx] = byte_v;
                                            Ok(())
                                        }
                                        None => Err((i, len)),
                                    }
                                }
                                other => {
                                    return Err(VmInternalError::TypeError {
                                        expected: ObjectType::Array.into(),
                                        got: ObjectType::of(other).into(),
                                    }
                                    .into());
                                }
                            }
                        };
                        match store_result {
                            Ok(()) => {}
                            Err((idx, len)) => {
                                return Err(VmError::thrown_fresh(self.panic_to_exception_value(
                                    VmPanic::IndexOutOfBounds {
                                        index: idx,
                                        length: len,
                                    },
                                )));
                            }
                        }
                    }

                    OpCode::StoreMapElement => {
                        unreachable!("map assignment must be lowered through baml.Map.set");
                    }

                    OpCode::Add => self.exec_binop(BinOp::Add)?,
                    OpCode::Sub => self.exec_binop(BinOp::Sub)?,
                    OpCode::Mul => self.exec_binop(BinOp::Mul)?,
                    OpCode::Div => self.exec_binop(BinOp::Div)?,
                    OpCode::Mod => self.exec_binop(BinOp::Mod)?,
                    OpCode::BitAnd => self.exec_binop(BinOp::BitAnd)?,
                    OpCode::BitOr => self.exec_binop(BinOp::BitOr)?,
                    OpCode::BitXor => self.exec_binop(BinOp::BitXor)?,
                    OpCode::Shl => self.exec_binop(BinOp::Shl)?,
                    OpCode::Shr => self.exec_binop(BinOp::Shr)?,

                    OpCode::Eq => self.exec_cmpop(CmpOp::Eq)?,
                    OpCode::NotEq => self.exec_cmpop(CmpOp::NotEq)?,
                    OpCode::Lt => self.exec_cmpop(CmpOp::Lt)?,
                    OpCode::LtEq => self.exec_cmpop(CmpOp::LtEq)?,
                    OpCode::Gt => self.exec_cmpop(CmpOp::Gt)?,
                    OpCode::GtEq => self.exec_cmpop(CmpOp::GtEq)?,

                    OpCode::AddInt => {
                        let r = self.stack.get_at(self.stack.ensure_slot_from_top(0));
                        let l = self.stack.get_at(self.stack.ensure_slot_from_top(1));
                        let v = match Value::tagged_int_add_checked(l, r) {
                            Some(v) => v,
                            None => self.int_add_sub_slow(l, '+', r),
                        };
                        self.stack.replace_top_n::<2>(v);
                    }
                    OpCode::SubInt => {
                        let r = self.stack.get_at(self.stack.ensure_slot_from_top(0));
                        let l = self.stack.get_at(self.stack.ensure_slot_from_top(1));
                        let v = match Value::tagged_int_sub_checked(l, r) {
                            Some(v) => v,
                            None => self.int_add_sub_slow(l, '-', r),
                        };
                        self.stack.replace_top_n::<2>(v);
                    }
                    OpCode::MulInt => {
                        let r = self.stack.ensure_pop();
                        let l = self.stack.ensure_pop();
                        let fast = if Value::both_inline_ints(l, r) {
                            Self::inline_int_mul(l.inline_int_unchecked(), r.inline_int_unchecked())
                        } else {
                            None
                        };
                        let v = match fast {
                            Some(v) => v,
                            None => self.int_mul_div_rem_slow(l, '*', r)?,
                        };
                        push_operand!(v);
                    }
                    OpCode::DivInt => {
                        let r = self.stack.ensure_pop();
                        let l = self.stack.ensure_pop();
                        let v = if Value::both_inline_ints(l, r) && r != Value::int(0) {
                            self.int_value(l.inline_int_unchecked() / r.inline_int_unchecked())
                        } else {
                            self.int_mul_div_rem_slow(l, '/', r)?
                        };
                        push_operand!(v);
                    }
                    OpCode::ModInt => {
                        let r = self.stack.ensure_pop();
                        let l = self.stack.ensure_pop();
                        let v = if Value::both_inline_ints(l, r) && r != Value::int(0) {
                            Value::int(l.inline_int_unchecked() % r.inline_int_unchecked())
                        } else {
                            self.int_mul_div_rem_slow(l, '%', r)?
                        };
                        push_operand!(v);
                    }

                    OpCode::AddFloat => {
                        let Some(r) = self.stack.ensure_pop().as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let Some(l) = self.stack.ensure_pop().as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let v = self.float_value(l + r);
                        push_operand!(v);
                    }
                    OpCode::SubFloat => {
                        let Some(r) = self.stack.ensure_pop().as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let Some(l) = self.stack.ensure_pop().as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let v = self.float_value(l - r);
                        push_operand!(v);
                    }
                    OpCode::MulFloat => {
                        let Some(r) = self.stack.ensure_pop().as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let Some(l) = self.stack.ensure_pop().as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let v = self.float_value(l * r);
                        push_operand!(v);
                    }
                    OpCode::DivFloat => {
                        let right_v = self.stack.ensure_pop();
                        let left_v = self.stack.ensure_pop();
                        let Some(r) = right_v.as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let Some(l) = left_v.as_float() else {
                            std::hint::unreachable_unchecked()
                        };
                        let v = self.float_value(l / r);
                        push_operand!(v);
                    }

                    OpCode::CmpIntEq
                    | OpCode::CmpIntNotEq
                    | OpCode::CmpIntLt
                    | OpCode::CmpIntLtEq
                    | OpCode::CmpIntGt
                    | OpCode::CmpIntGtEq => {
                        let r = self.stack.get_at(self.stack.ensure_slot_from_top(0));
                        let l = self.stack.get_at(self.stack.ensure_slot_from_top(1));
                        self.stack
                            .replace_top_n::<2>(Value::bool(Self::int_compare(op, l, r)));
                    }

                    OpCode::CmpFloatEq => cmp_float_op!(CmpOp::Eq),
                    OpCode::CmpFloatNotEq => cmp_float_op!(CmpOp::NotEq),
                    OpCode::CmpFloatLt => cmp_float_op!(CmpOp::Lt),
                    OpCode::CmpFloatLtEq => cmp_float_op!(CmpOp::LtEq),
                    OpCode::CmpFloatGt => cmp_float_op!(CmpOp::Gt),
                    OpCode::CmpFloatGtEq => cmp_float_op!(CmpOp::GtEq),

                    OpCode::CmpBigintEq => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let result = self.bigint_cmp(CmpOp::Eq, l, r);
                        push_operand!(Value::bool(result));
                    }
                    OpCode::CmpBigintNotEq => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let result = self.bigint_cmp(CmpOp::NotEq, l, r);
                        push_operand!(Value::bool(result));
                    }
                    OpCode::CmpBigintLt => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let result = self.bigint_cmp(CmpOp::Lt, l, r);
                        push_operand!(Value::bool(result));
                    }
                    OpCode::CmpBigintLtEq => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let result = self.bigint_cmp(CmpOp::LtEq, l, r);
                        push_operand!(Value::bool(result));
                    }
                    OpCode::CmpBigintGt => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let result = self.bigint_cmp(CmpOp::Gt, l, r);
                        push_operand!(Value::bool(result));
                    }
                    OpCode::CmpBigintGtEq => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let result = self.bigint_cmp(CmpOp::GtEq, l, r);
                        push_operand!(Value::bool(result));
                    }

                    OpCode::AddBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Add, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::SubBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Sub, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::MulBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Mul, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::DivBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Div, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::ModBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Mod, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::BitAndBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::BitAnd, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::BitOrBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::BitOr, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::BitXorBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::BitXor, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::ShlBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Shl, l, r)?;
                        push_operand!(value);
                    }
                    OpCode::ShrBigint => {
                        let r = self.pop_bigint_operand();
                        let l = self.pop_bigint_operand();
                        let value = self.bigint_binop(BinOp::Shr, l, r)?;
                        push_operand!(value);
                    }

                    OpCode::Not | OpCode::Truthy => {
                        let val = self.stack.get_at(self.stack.ensure_stack_top());
                        let truthy = self.is_truthy(val);
                        self.stack
                            .replace_top_n::<1>(Self::truthiness_result(op, truthy));
                    }
                    OpCode::IsNull => {
                        let val = self.stack.get_at(self.stack.ensure_stack_top());
                        self.stack.replace_top_n::<1>(Value::bool(val.is_null()));
                    }
                    OpCode::IntToFloat => {
                        let val = self.stack.ensure_pop();
                        let value = self.int_to_float(val)?;
                        self.push_stack(value)?;
                    }
                    OpCode::FloatAbs
                    | OpCode::FloatSqrt
                    | OpCode::FloatFloor
                    | OpCode::FloatCeil
                    | OpCode::FloatTrunc => {
                        let val = self.stack.ensure_pop();
                        let Some(f) = val.as_float() else {
                            let unary_op = match op {
                                OpCode::FloatAbs => UnaryOp::FloatAbs,
                                OpCode::FloatSqrt => UnaryOp::FloatSqrt,
                                OpCode::FloatFloor => UnaryOp::FloatFloor,
                                OpCode::FloatCeil => UnaryOp::FloatCeil,
                                OpCode::FloatTrunc => UnaryOp::FloatTrunc,
                                _ => unreachable!(),
                            };
                            return Err(VmInternalError::CannotApplyUnaryOp {
                                op: unary_op,
                                value: self.type_of(&val),
                            }
                            .into());
                        };
                        let res = match op {
                            OpCode::FloatAbs => f.abs(),
                            OpCode::FloatSqrt => f.sqrt(),
                            OpCode::FloatFloor => f.floor(),
                            OpCode::FloatCeil => f.ceil(),
                            OpCode::FloatTrunc => f.trunc(),
                            _ => unreachable!(),
                        };
                        let v = self.float_value(res);
                        push_operand!(v);
                    }
                    OpCode::FloatTruncToInt => {
                        let val = self.stack.ensure_pop();
                        let Some(f) = val.as_float() else {
                            return Err(VmInternalError::CannotApplyUnaryOp {
                                op: UnaryOp::FloatTruncToInt,
                                value: self.type_of(&val),
                            }
                            .into());
                        };
                        #[allow(clippy::cast_possible_truncation)]
                        let v = self.int_value(f as i64);
                        push_operand!(v);
                    }
                    OpCode::IntClz | OpCode::IntCtz | OpCode::IntPopcnt => {
                        let val = self.stack.ensure_pop();
                        let Some(n) = val.as_int() else {
                            let unary_op = match op {
                                OpCode::IntClz => UnaryOp::IntClz,
                                OpCode::IntCtz => UnaryOp::IntCtz,
                                OpCode::IntPopcnt => UnaryOp::IntPopcnt,
                                _ => unreachable!(),
                            };
                            return Err(VmInternalError::CannotApplyUnaryOp {
                                op: unary_op,
                                value: self.type_of(&val),
                            }
                            .into());
                        };
                        let count = match op {
                            OpCode::IntClz => i64::from(n.leading_zeros()),
                            OpCode::IntCtz => i64::from(n.trailing_zeros()),
                            OpCode::IntPopcnt => i64::from(n.count_ones()),
                            _ => unreachable!(),
                        };
                        let v = self.int_value(count);
                        push_operand!(v);
                    }
                    OpCode::CallEquals => {
                        let raw = read_u32_unchecked(code, pc);
                        let b = self.stack.get_at(self.stack.ensure_slot_from_top(0));
                        let a = self.stack.get_at(self.stack.ensure_slot_from_top(1));
                        if let Some(equal) = crate::package_baml::equals_without_driver(self, a, b)
                        {
                            self.stack.replace_top_n::<2>(Value::bool(equal));
                        } else {
                            let callee_global = bex_vm_types::GlobalIndex::from_raw(raw as usize);
                            let callee_value = self.load_global_in(runtime_package, callee_global);
                            let (callee_ptr, arg_count) =
                                self.resolve_callable_target(callee_value)?;
                            let locals_offset = StackIndex::from_raw(
                                self.stack
                                    .len()
                                    .checked_sub(arg_count)
                                    .ok_or(VmInternalError::NotEnoughItemsOnStack(arg_count))?,
                            );
                            let Frame::Bytecode(bf) = &mut self.frames[*frame_idx] else {
                                verifier_unreachable!()
                            };
                            bf.instruction_ptr = *pc;
                            return if self.pending_call_type_args.is_empty() {
                                self.execute_call_from_locals_offset(
                                    callee_ptr,
                                    locals_offset,
                                    arg_count,
                                    frame_idx,
                                    function,
                                )
                            } else {
                                let type_args = self.take_type_args_below_values(0, arg_count)?;
                                self.execute_call_from_locals_offset_with_owned_type_args(
                                    callee_ptr,
                                    locals_offset,
                                    arg_count,
                                    type_args.tys,
                                    frame_idx,
                                    function,
                                )
                            };
                        }
                    }
                    OpCode::Neg => {
                        let val = self.stack.ensure_pop();
                        if let Some(n) = val.as_int() {
                            let v = self.int_value(n.wrapping_neg());
                            push_operand!(v);
                        } else if let Some(n) = val.as_float() {
                            let v = self.float_value(-n);
                            push_operand!(v);
                        } else if let Some(ptr) = val.as_object_ptr() {
                            let negated = match self.get_object(ptr) {
                                Object::Bigint(bi) => {
                                    Some(std::sync::Arc::new(-bi.as_ref().clone()))
                                }
                                _ => None,
                            };
                            match negated {
                                Some(arc) => {
                                    let result = self.alloc_bigint(arc)?;
                                    push_operand!(result);
                                }
                                None => {
                                    return Err(VmInternalError::CannotApplyUnaryOp {
                                        op: UnaryOp::Neg,
                                        value: self.type_of(&val),
                                    }
                                    .into());
                                }
                            }
                        } else {
                            return Err(VmInternalError::CannotApplyUnaryOp {
                                op: UnaryOp::Neg,
                                value: self.type_of(&val),
                            }
                            .into());
                        }
                    }

                    OpCode::SendEvent => {
                        let data = self.stack.ensure_pop();
                        let name_value = self.stack.ensure_pop();
                        let event_name = self.as_string(&name_value)?.to_string();
                        let cur_pc = self.cur_pc;
                        let source_location = if let Frame::Bytecode(bf) = &self.frames[*frame_idx]
                        {
                            let pc = cur_pc;
                            let func_obj = self.callable_function(bf.function);
                            func_obj
                                .and_then(|func| {
                                    if let Some(compact) = &func.bytecode.compact {
                                        compact.line_entry_for_pc(pc)
                                    } else {
                                        func.bytecode.line_entry_for_pc(pc)
                                    }
                                })
                                .map(Self::event_source_location_for_line_entry)
                        } else {
                            None
                        };
                        if event_name == bex_vm_types::bytecode::LOG_EVENT {
                            let (level, name, body) = self.decode_log_event(data)?;
                            self.record_log(*frame_idx, level, name.clone(), body);
                            return Ok(Some(VmExecState::Log {
                                level,
                                event_name: name,
                                data: body,
                                source_location,
                            }));
                        }
                        return Ok(Some(VmExecState::Event {
                            event_name,
                            data,
                            source_location,
                        }));
                    }
                }
            }
        }
    }
}

impl ::bex_vm_types::RootHaver for BexVm {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            frames,
            pending_entry_frame_panic,
            stack,
            op_count: _,
            cur_pc: _,
            heap: _,
            hotswap_enabled: _,
            early_yield: _,
            dispatch_fast_path: _,
            tlab: _,
            globals,
            pending_globals: _,
            packages: _,
            error_class_ptrs: _,
            panic_class_ptrs: _,
            stdlib_heads: _,
            dynamic_dispatch: _,
            monitors: _,
            thread_id: _,
            telemetry,
            trace_scope: _,
            manual_activations: _,
            pending_telemetry_wait: _,
            context_transfers,
            argv: _,
            pending_call_trace: _,
            thread_local_call: _,
            pending_trace_hooks: _,
            hotswap_prepared,
            held_traces: _,
            trace_scope_frame: _,
            entry_reservation: _,
            inherited_hook_suppression: _,
            pending_host_trace: _,
            entry_trace: _,
            entry_trace_context: _,
            root_context: _,
            pending_call_type_args,
            saved_call_type_args,
            impl_cache,
            json_decode_cache,
            checkpoint_passed: _,
            pending_call_passes_type_args: _,
            static_load_type_cache,
            static_virtual_call_cache,
            virtual_call_memo,
            static_virtual_field_cache,
            enum_equals_memo: _,
            shapes: _,
        } = self;
        if let Some(prepared) = hotswap_prepared {
            prepared.visit_roots(visitor);
        }
        debug_assert!(
            matches!(
                pending_entry_frame_panic,
                None | Some(VmPanic::StackOverflow | VmPanic::AllocFailure { .. })
            ),
            "a pending entry-frame panic is a refused allocation, with no heap roots"
        );

        for value in &mut *stack {
            value.visit_roots(visitor);
        }

        match globals {
            VmGlobals::Owned(pool) => pool.0.visit_roots(visitor),
            VmGlobals::Shared(_) => {}
        }

        pending_call_type_args.visit_roots(visitor);

        let old_load_type_cache = std::mem::take(static_load_type_cache);
        for ((identity, index), mut site) in old_load_type_cache {
            let Some(identity) = forward_cache_identity(identity, visitor) else {
                continue;
            };
            let live = match &mut site {
                LoadTypeSite::Realized(ty) => ty.visit(visitor),
                LoadTypeSite::Generic(bindings) => {
                    bindings.retain(|(args, ty)| {
                        forward_weak_heads(args, visitor) && ty.visit(visitor)
                    });
                    true
                }
                LoadTypeSite::Projection => true,
            };
            if live {
                static_load_type_cache.insert((identity, index), site);
            }
        }
        virtual_call_memo.fill(VirtualCallMemo::EMPTY);
        let old_virtual_call_cache = std::mem::take(static_virtual_call_cache);
        for (mut key, mut target) in old_virtual_call_cache {
            if key.forward(visitor)
                && target.callee.visit(visitor)
                && forward_weak_heads(&mut target.frame_type_args, visitor)
            {
                static_virtual_call_cache.insert(key, target);
            }
        }
        let old_virtual_field_cache = std::mem::take(static_virtual_field_cache);
        for (mut key, slot) in old_virtual_field_cache {
            if key.forward(visitor) {
                static_virtual_field_cache.insert(key, slot);
            }
        }
        impl_cache.get_mut().visit_weak(visitor);
        json_decode_cache.clear();

        for ContextTransfer { handling, target } in context_transfers.iter_mut() {
            handling.visit_roots(visitor);
            target.visit_roots(visitor);
        }

        for args in saved_call_type_args.iter_mut() {
            args.visit_roots(visitor);
        }

        for frame in &mut *frames {
            frame.visit_roots(visitor);
        }
        if let Some(telemetry) = telemetry {
            telemetry.visit_roots(visitor);
        }
    }

    fn relocated(&mut self) {
        self.tlab.invalidate();
        self.shapes.clear();
    }
}

impl TlabHolder for BexVm {
    fn tlab(&self) -> &Tlab {
        &self.tlab
    }
    fn tlab_mut(&mut self) -> &mut Tlab {
        &mut self.tlab
    }
}

pub(crate) const fn load_order(local: bool) -> Ordering {
    if local {
        Ordering::Relaxed
    } else {
        Ordering::Acquire
    }
}

pub(crate) const fn store_order(local: bool) -> Ordering {
    if local {
        Ordering::Relaxed
    } else {
        Ordering::Release
    }
}
