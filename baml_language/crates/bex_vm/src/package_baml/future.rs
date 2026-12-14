#![allow(unsafe_code)]

//! Native implementations of `class baml.future.Future` methods.
//!
//! Every method receives the future as `&Value` (the receiver) and operates
//! on the heap `Object::Future` directly. The atomic state machine + wake
//! `SetOnce` + cancel `CancellationToken` all live on the heap object itself
//! (see `bex_vm_types::Future`), so these methods are purely synchronous —
//! no engine round-trip, no `FutureManager` lookup.
//!
//! All transitions (`cancel`) use the CAS-based `settle_*` methods on
//! `Future`, which race correctly with the producer's settle from another
//! thread: the first writer to CAS `state` wins, others observe the new
//! state and become no-ops.

use bex_heap::TlabHolder;
use bex_vm_types::{
    ObjectType, RootHaver, RootVisitor,
    types::{FutureId, FutureRead, FutureType, Object, Value},
};

use super::{
    BamlClassFutureFuture, BamlNamespaceFuture, Continuation, NativeCallResult, PackageBamlImpl,
};
use crate::{
    BexVm, VmExecState,
    errors::{VmInternalError, VmRustFnError},
};

/// Reach into the receiver to get `&Future`. Returns `None` if the value
/// isn't actually an `Object::Future` (defensive — the compiler enforces
/// the receiver type, so a non-Future would be a VM bug).
fn as_future(value: &Value) -> Option<&bex_vm_types::Future> {
    let ptr = value.as_object_ptr()?;
    // SAFETY: native functions run inline on the VM thread while the heap
    // permit is held; the heap object pointed to is not concurrently moved
    // by GC. The compiler guarantees the receiver has type `Future<T,E>`,
    // so `Object::Future` is the only legal payload.
    match unsafe { ptr.get() } {
        Object::Future(f) => Some(f),
        _ => None,
    }
}

#[allow(clippy::used_underscore_items)]
impl BamlClassFutureFuture for PackageBamlImpl {
    fn cancel(future: &Value) -> bool {
        let Some(fut) = as_future(future) else {
            return false;
        };
        fut.request_cancel()
    }

    #[allow(clippy::cast_possible_wrap)]
    fn _id(future: &Value) -> i64 {
        as_future(future).map_or(-1, |fut| fut.id().as_usize() as i64)
    }

    fn state(vm: &mut BexVm, future: &Value) -> Result<Value, VmRustFnError> {
        let Some(fut) = as_future(future) else {
            return Ok(Value::NULL);
        };
        let variant_name = match fut.read() {
            FutureRead::Pending(_) => "Pending",
            FutureRead::Ready(_) => "Ready",
            // Surface InternalError as Error — see is_error.
            FutureRead::Error(_) | FutureRead::InternalError(_) => "Error",
            FutureRead::Cancelled => "Cancelled",
        };
        // `baml.future.State` and its variants are the stdlib's own; a miss is
        // the stdlib and the runtime out of step, not a null state.
        let enm_ptr = vm.lang_object(crate::lang_items::BAML_FUTURE_STATE);
        // SAFETY: `enm_ptr` is a compile-time declaration pointer, valid for
        // the program's lifetime.
        let idx = match unsafe { enm_ptr.get() } {
            Object::Enum(e) => e.variants.iter().position(|v| v.name == variant_name),
            _ => None,
        };
        let idx = idx.unwrap_or_else(|| {
            unreachable!("`baml.future.State` declares the variant `{variant_name}`")
        });
        Ok(Value::object(vm.alloc_variant(enm_ptr, idx)))
    }
}

struct AwaitAnyContinuation {
    futures: Vec<Value>,
}

impl RootHaver for AwaitAnyContinuation {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        self.futures.visit_roots(visitor);
    }
}

impl Continuation for AwaitAnyContinuation {
    fn call(self: Box<Self>, vm: &mut BexVm, _value: Value) -> NativeCallResult {
        poll_await_any(vm, self.futures)
    }
}

/// Scan `futures` in order for the first settled future, parking via
/// `VmExecState::Checkpoint` / `VmExecState::AwaitAny` when appropriate.
fn poll_await_any(vm: &mut BexVm, futures: Vec<Value>) -> NativeCallResult {
    let checkpoint_passed = vm.take_checkpoint_passed();
    let mut pending_ids: Vec<FutureId> = Vec::new();
    let mut winner: Option<usize> = None;

    for (i, elem) in futures.iter().enumerate() {
        let fut_ptr = match vm.as_object_ptr(*elem, FutureType::Any.into()) {
            Ok(p) => p,
            Err(e) => return NativeCallResult::from(e),
        };
        let Object::Future(fut) = vm.get_object(fut_ptr) else {
            return NativeCallResult::from(VmInternalError::TypeError {
                expected: FutureType::Any.into(),
                got: ObjectType::of(vm.get_object(fut_ptr)).into(),
            });
        };
        match fut.read() {
            FutureRead::Pending(id) => pending_ids.push(id),
            // Ready / Error / Cancelled / InternalError all count as settled.
            _ => {
                winner = Some(i);
                break;
            }
        }
    }

    match winner {
        // A settled input ends the wait, not the suspension point: let the
        // engine deliver the thread's own cancellation first.
        Some(_) if !checkpoint_passed => NativeCallResult::Park {
            state: VmExecState::Checkpoint,
            continuation: Box::new(AwaitAnyContinuation { futures }),
        },
        #[allow(clippy::cast_possible_wrap)]
        Some(i) => NativeCallResult::Done(Value::int(i as i64)),
        None => NativeCallResult::Park {
            state: VmExecState::AwaitAny(pending_ids),
            continuation: Box::new(AwaitAnyContinuation { futures }),
        },
    }
}

impl BamlNamespaceFuture for PackageBamlImpl {
    fn __await_any(vm: &mut BexVm, futures: &[Value]) -> NativeCallResult {
        poll_await_any(vm, futures.to_vec())
    }
}
