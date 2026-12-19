use std::{
    any::Any,
    collections::HashMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc, LazyLock, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use prost::Message as _;

use crate::{
    BamlValue, SdkError,
    baml_value::internal::__BamlValuePrivate,
    capi,
    encode::{EncodeError, Encoder},
    error::ThrownValue,
    wire::{self, host_call_completion::Outcome, inbound_value::Value as In},
};

#[derive(Debug, Clone, Copy)]
pub struct HostParam {
    pub name: &'static str,
    pub optional: bool,
}

#[doc(hidden)]
#[derive(Debug, Clone)]
pub struct CallableTy {
    params: Vec<wire::BamlTyFunctionParam>,
    ret: wire::BamlTy,
    throws: wire::BamlTy,
}

impl CallableTy {
    pub fn new(
        params: Vec<wire::BamlTyFunctionParam>,
        ret: wire::BamlTy,
        throws: wire::BamlTy,
    ) -> Self {
        Self {
            params,
            ret,
            throws,
        }
    }

    pub(crate) fn to_wire(&self) -> wire::BamlTy {
        crate::baml_value::internal::function_ty(
            self.params.clone(),
            self.ret.clone(),
            self.throws.clone(),
        )
    }
}

#[doc(hidden)]
pub enum HostThrow {
    Thrown(wire::InboundValue),
    Raised(Raise),
}

#[doc(hidden)]
pub struct Raise {
    class_name: String,
    message: String,
    value: HostValue,
}

#[doc(hidden)]
pub struct Completion {
    outcome: Outcome,
    encoder: Encoder,
}

impl Completion {
    fn returned<R: BamlValue>(value: &R, ret: &wire::BamlTy) -> Self {
        match crate::encode::callback_value(|encoder| value.to_baml_in(ret, encoder)) {
            Ok((value, encoder)) => Self {
                outcome: Outcome::Returned(value),
                encoder,
            },
            Err(error) => {
                Self::bridge_failure(format!("the callback's result cannot be sent: {error}"))
            }
        }
    }

    fn thrown<E: BamlValue>(error: &E, throws: &wire::BamlTy) -> Self {
        let mut encoder = Encoder::new();
        match error.throw_in(throws, &mut encoder) {
            Ok(HostThrow::Thrown(value)) => {
                match crate::encode::fits_the_wire(value, crate::encode::RESULT_DEPTH) {
                    Ok(value) => Self {
                        outcome: Outcome::Thrown(value),
                        encoder,
                    },
                    Err(error) => Self::unsendable_throw(&error),
                }
            }
            Ok(HostThrow::Raised(raise)) => Self::raised(raise, encoder),
            Err(error) => Self::unsendable_throw(&error),
        }
    }

    fn host_error<E: std::error::Error + Send + Sync + 'static>(error: E) -> Self {
        let forwarded = {
            let error: &(dyn std::error::Error + 'static) = &error;
            error
                .downcast_ref::<ThrownValue>()
                .or_else(|| error.source()?.downcast_ref::<ThrownValue>())
                .map(|thrown| {
                    crate::encode::callback_value(|encoder| thrown.value().to_baml(encoder))
                })
        };
        match forwarded {
            Some(Ok((value, encoder))) => Self {
                outcome: Outcome::Thrown(value),
                encoder,
            },
            Some(Err(error)) => Self::unsendable_throw(&error),
            None => Self::raised(
                Raise {
                    class_name: std::any::type_name::<E>().to_string(),
                    message: error.to_string(),
                    value: HostValue::new(error),
                },
                Encoder::new(),
            ),
        }
    }

    fn raised(raise: Raise, mut encoder: Encoder) -> Self {
        let handle = raise.value.send(&mut encoder);
        Self {
            outcome: Outcome::Raised(wire::HostException {
                message: raise.message,
                class_name: raise.class_name,
                language: "rust".to_string(),
                traceback: None,
                handle,
            }),
            encoder,
        }
    }

    fn unsendable_throw(error: &EncodeError) -> Self {
        Self::bridge_failure(format!(
            "the callback's thrown value cannot be sent: {error}"
        ))
    }

    fn bridge_failure(message: String) -> Self {
        Self {
            outcome: Outcome::BridgeFailure(message),
            encoder: Encoder::new(),
        }
    }
}

#[doc(hidden)]
pub type DispatchFuture = Pin<Box<dyn Future<Output = Completion> + Send>>;

#[doc(hidden)]
pub type ErasedCall =
    Box<dyn Fn(Vec<wire::BamlToHostArg>) -> Result<DispatchFuture, String> + Send + Sync>;

struct ErasedCallable {
    call: ErasedCall,
    function_type: wire::BamlTy,
}

#[derive(Clone)]
enum Registered {
    Callable(Arc<ErasedCallable>),
    Opaque(Arc<HostValueInner>),
}

impl Registered {
    fn into_callable(self) -> Option<Arc<ErasedCallable>> {
        match self {
            Self::Callable(callable) => Some(callable),
            Self::Opaque(_) => None,
        }
    }
}

struct Entry {
    value: Registered,
    references: u64,
}

struct Registry {
    next_key: AtomicU64,
    table: Mutex<HashMap<u64, Entry>>,
}

static REGISTRY: LazyLock<Registry> = LazyLock::new(|| Registry {
    next_key: AtomicU64::new(1),
    table: Mutex::new(HashMap::new()),
});

impl Registry {
    fn table(&self) -> MutexGuard<'_, HashMap<u64, Entry>> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn register(&self, value: Registered) -> u64 {
        let key = loop {
            let key = self.next_key.fetch_add(1, Ordering::Relaxed);
            if key != 0 {
                break key;
            }
        };
        self.table().insert(
            key,
            Entry {
                value,
                references: 1,
            },
        );
        key
    }

    fn send_again(&self, key: u64) -> Option<Registered> {
        let mut table = self.table();
        let entry = table.get_mut(&key)?;
        entry.references += 1;
        Some(entry.value.clone())
    }

    fn release(&self, key: u64, count: u64) {
        let removed = {
            let mut table = self.table();
            let Some(entry) = table.get_mut(&key) else {
                drop(table);
                log::warn!(
                    "host-value release of {count} references to key {key}, which is not registered"
                );
                return;
            };
            debug_assert!(
                count <= entry.references,
                "{count} references given back to key {key}, which has {}",
                entry.references
            );
            entry.references = entry.references.saturating_sub(count);
            if entry.references > 0 {
                return;
            }
            table.remove(&key)
        };
        drop(removed);
    }

    fn lookup(&self, key: u64) -> Option<Registered> {
        self.table().get(&key).map(|entry| entry.value.clone())
    }
}

static DISPATCH_RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("baml-host-dispatch")
        .enable_all()
        .build()
        .unwrap_or_else(|e| unreachable!("building the host-dispatch runtime cannot fail: {e}"))
});

pub(crate) fn give_back(key: u64) {
    REGISTRY.release(key, 1);
}

pub(crate) fn send_again(
    key: u64,
    encoder: &mut Encoder,
) -> Result<Option<wire::BamlTy>, EncodeError> {
    let registered = REGISTRY
        .send_again(key)
        .ok_or(EncodeError::ReleasedHostValue)?;
    encoder.host_reference(key);
    Ok(match registered {
        Registered::Callable(callable) => Some(callable.function_type.clone()),
        Registered::Opaque(_) => None,
    })
}

#[cfg(test)]
pub(crate) fn references(key: u64) -> Option<u64> {
    REGISTRY.table().get(&key).map(|entry| entry.references)
}

pub(crate) fn callable_handle<Args, Ret: BamlValue, Marker, Cb: HostCallback<Args, Ret, Marker>>(
    cb: Cb,
    params: &'static [HostParam],
    function_type: CallableTy,
    encoder: &mut Encoder,
) -> wire::InboundValue {
    let stated = function_type.to_wire();
    let CallableTy { ret, throws, .. } = function_type;
    let key = REGISTRY.register(Registered::Callable(Arc::new(ErasedCallable {
        call: cb.erase(params, ret, throws),
        function_type: stated.clone(),
    })));
    encoder.host_reference(key);
    wire::InboundValue {
        value_type: Some(stated),
        value: Some(In::Handle(wire::BamlHandle {
            key,
            handle_type: wire::BamlHandleType::HostValueCallable as i32,
        })),
    }
}

pub(crate) fn ensure_callbacks_registered(api: &'static capi::Api) {
    static REGISTERED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    REGISTERED.get_or_init(|| {
        #[expect(unsafe_code)]
        unsafe {
            (api.register_host_dispatch_v2)(host_dispatch_callback);
            (api.register_host_cancel_callback)(host_cancel_callback);
            (api.register_host_release_callback)(host_release_callback);
        }
    });
}

extern "C" fn host_release_callback(host_value_key: u64, count: u64) {
    REGISTRY.release(host_value_key, count);
}

enum Prepared {
    Ready(DispatchFuture),
    Cancelled,
    ArgumentFault(String),
}

extern "C" fn host_dispatch_callback(args: *const u8, length: usize) {
    if args.is_null() || length > isize::MAX as usize {
        return;
    }
    #[expect(unsafe_code)]
    let bytes = unsafe { std::slice::from_raw_parts(args, length) };
    let Ok(mut envelope) = wire::HostInvocation::decode(bytes) else {
        return;
    };
    let host_value_key = envelope.host_value_key;
    let call_id = envelope.callback_id;
    let bytes = std::mem::take(&mut envelope.application_args);
    let frame = Arc::new(CallbackFrame {
        envelope,
        cancelled: std::sync::atomic::AtomicBool::new(false),
    });
    CALLBACK_FRAMES
        .lock()
        .unwrap()
        .insert(call_id, Arc::downgrade(&frame));

    let call = match wire::BamlToHostCall::decode(bytes.as_slice()) {
        Ok(call) => call,
        Err(e) => {
            log::warn!("malformed BamlToHostCall payload: {e}");
            complete_bridge_failure(call_id, format!("malformed BamlToHostCall payload: {e}"));
            return;
        }
    };
    let pins = crate::outbound::Pins::of(call.args.iter().filter_map(|arg| arg.value.as_ref()));

    let Some(callable) = REGISTRY
        .lookup(host_value_key)
        .and_then(Registered::into_callable)
    else {
        log::warn!("no host callable registered for key {host_value_key}");
        release_args(call.args);
        complete_bridge_failure(
            call_id,
            "no host callable is registered for the dispatched key".to_string(),
        );
        return;
    };

    let handle = DISPATCH_RT.handle().clone();
    DISPATCH_RT.spawn(async move {
        let sync_frame = frame.clone();
        let prepared = handle
            .spawn_blocking(move || {
                let _pins = pins;
                if sync_frame.cancelled.load(Ordering::Acquire) {
                    release_args(call.args);
                    return Prepared::Cancelled;
                }
                let _scope = SyncFrameScope::enter(sync_frame);
                let _dispatch = BlockingDispatchScope::enter();
                match (callable.call)(call.args) {
                    Ok(future) => Prepared::Ready(future),
                    Err(message) => Prepared::ArgumentFault(message),
                }
            })
            .await;
        let future = match prepared {
            Ok(Prepared::Ready(future)) => future,
            Ok(Prepared::Cancelled) => {
                complete_bridge_failure(
                    call_id,
                    "the host callable was cancelled before it ran".to_string(),
                );
                return;
            }
            Ok(Prepared::ArgumentFault(message)) => {
                log::warn!("host callable arguments refused: {message}");
                complete_bridge_failure(
                    call_id,
                    format!("host callable arguments refused: {message}"),
                );
                return;
            }
            Err(join_error) => {
                log::warn!("host callable panicked during invocation: {join_error}");
                complete_bridge_failure(
                    call_id,
                    format!("host callable panicked during invocation: {join_error}"),
                );
                return;
            }
        };
        match handle.spawn(ASYNC_FRAME.scope(frame, future)).await {
            Ok(completion) => complete(call_id, completion),
            Err(join_error) => {
                log::warn!("host callable panicked: {join_error}");
                complete_bridge_failure(call_id, format!("host callable panicked: {join_error}"));
            }
        }
    });
}

fn release_args(args: Vec<wire::BamlToHostArg>) {
    args.into_iter()
        .filter_map(|arg| arg.value)
        .for_each(crate::outbound::release);
}

fn complete(call_id: u32, completion: Completion) {
    let Completion { outcome, encoder } = completion;
    let Ok(api) = capi::api() else {
        return;
    };
    let bytes = wire::HostCallCompletion {
        outcome: Some(outcome),
    }
    .encode_to_vec();
    #[expect(unsafe_code)]
    unsafe {
        (api.complete_host_call)(call_id, bytes.as_ptr().cast(), bytes.len());
    }
    encoder.commit();
}

fn complete_bridge_failure(call_id: u32, message: String) {
    complete(call_id, Completion::bridge_failure(message));
}

pub struct HostCallable<T: ?Sized + Send + Sync = dyn Any + Send + Sync> {
    pub message: String,
    original: Arc<T>,
    value: HostValue,
}

impl<T: ?Sized + Send + Sync> HostCallable<T> {
    pub fn original(&self) -> Arc<T> {
        Arc::clone(&self.original)
    }
}

impl HostCallable {
    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.original.downcast_ref::<T>()
    }

    pub fn downcast<T: Any + Send + Sync>(self) -> Result<HostCallable<T>, Self> {
        match Arc::downcast::<T>(self.original) {
            Ok(original) => Ok(HostCallable {
                message: self.message,
                original,
                value: self.value,
            }),
            Err(original) => Err(HostCallable {
                message: self.message,
                original,
                value: self.value,
            }),
        }
    }
}

impl<T: ?Sized + Send + Sync> std::fmt::Debug for HostCallable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostCallable")
            .field("message", &self.message)
            .field("class_name", &std::any::type_name::<T>())
            .field("original", &"<original>")
            .finish_non_exhaustive()
    }
}

impl<T: ?Sized + Send + Sync> std::fmt::Display for HostCallable<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "[{}] {}", std::any::type_name::<T>(), self.message)
    }
}

#[derive(Clone)]
pub struct HostValue(Arc<HostValueInner>);

struct HostValueInner {
    original: Arc<dyn Any + Send + Sync>,
    key: Mutex<Option<u64>>,
}

impl HostValue {
    pub fn new<T: Any + Send + Sync>(value: T) -> Self {
        Self::from_arc(Arc::new(value))
    }

    pub fn from_arc(original: Arc<dyn Any + Send + Sync>) -> Self {
        Self(Arc::new(HostValueInner {
            original,
            key: Mutex::new(None),
        }))
    }

    pub fn original(&self) -> Arc<dyn Any + Send + Sync> {
        Arc::clone(&self.0.original)
    }

    pub fn downcast_ref<T: Any>(&self) -> Option<&T> {
        self.0.original.downcast_ref::<T>()
    }

    fn send(&self, encoder: &mut Encoder) -> u64 {
        let mut key = self.0.key.lock().unwrap_or_else(PoisonError::into_inner);
        let again = key.and_then(|live| REGISTRY.send_again(live).map(|value| (live, value)));
        let sent = match again {
            Some((live, value)) => {
                debug_assert!(
                    matches!(&value, Registered::Opaque(inner) if Arc::ptr_eq(inner, &self.0)),
                    "key {live} names another value"
                );
                live
            }
            None => {
                let fresh = REGISTRY.register(Registered::Opaque(Arc::clone(&self.0)));
                *key = Some(fresh);
                fresh
            }
        };
        encoder.host_reference(sent);
        sent
    }

    fn registered(key: u64) -> Result<Self, crate::DecodeError> {
        match REGISTRY.lookup(key) {
            Some(Registered::Opaque(inner)) => Ok(Self(inner)),
            Some(Registered::Callable(_)) => Err(crate::DecodeError::WrongType {
                expected: "an opaque host value",
                got: "host callable",
            }),
            None => Err(crate::DecodeError::DeadHostHandle { key }),
        }
    }
}

impl PartialEq for HostValue {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0.original, &other.0.original)
    }
}

impl std::fmt::Debug for HostValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HostValue { .. }")
    }
}

impl __BamlValuePrivate for HostValue {
    fn to_baml(&self, encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Ok(wire::InboundValue {
            value_type: None,
            value: Some(In::Handle(wire::BamlHandle {
                key: self.send(encoder),
                handle_type: wire::BamlHandleType::HostValueOpaque as i32,
            })),
        })
    }

    fn from_baml(value: wire::BamlOutboundValue) -> Result<Self, crate::DecodeError> {
        use crate::wire::baml_outbound_value::Value as Out;
        let value = crate::decode::unwrap(value);
        let Some(Out::HandleValue(handle)) = value.value else {
            return Err(crate::DecodeError::WrongType {
                expected: "baml.host.Value",
                got: crate::baml_value::wire_variant_kind(&value),
            });
        };
        if handle.handle_type != wire::BamlHandleType::HostValueOpaque as i32 {
            return Err(crate::DecodeError::WrongType {
                expected: "baml.host.Value",
                got: "handle",
            });
        }
        Self::registered(handle.key)
    }

    fn baml_ty() -> wire::BamlTy {
        crate::baml_value::internal::class_ty("baml.host.Value", vec![])
    }
}

fn decode_host_callable_shell(
    v: wire::BamlOutboundValue,
) -> Result<(String, HostValue), crate::DecodeError> {
    use crate::wire::baml_outbound_value::Value as Out;
    const FQN: &str = "baml.errors.HostCallable";
    let v = crate::decode::unwrap(v);
    let Some(Out::ClassValue(class)) = v.value else {
        return Err(crate::DecodeError::WrongType {
            expected: FQN,
            got: crate::baml_value::wire_variant_kind(&v),
        });
    };
    if class.name != FQN {
        return Err(crate::DecodeError::FqnMismatch {
            expected: FQN,
            got: class.name,
        });
    }
    let field = |name: &str| -> Option<wire::BamlOutboundValue> {
        class
            .fields
            .iter()
            .find(|f| f.key == name)
            .and_then(|f| f.value.clone())
            .map(crate::decode::unwrap)
    };
    let message = match field("message").map(|m| m.value) {
        Some(Some(Out::StringValue(s))) => s,
        _ => String::new(),
    };
    let handle_key = match field("_handle").map(|h| h.value) {
        Some(Some(Out::HandleValue(handle))) => handle.key,
        _ => {
            return Err(crate::DecodeError::MissingField {
                class: FQN,
                field: "_handle",
            });
        }
    };
    Ok((message, HostValue::registered(handle_key)?))
}

impl crate::baml_value::internal::__BamlValuePrivate for HostCallable<dyn Any + Send + Sync> {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Err(EncodeError::RuntimeOnly {
            what: "a `baml.errors.HostCallable`",
        })
    }

    fn throw_in(
        &self,
        _slot: &wire::BamlTy,
        _encoder: &mut Encoder,
    ) -> Result<HostThrow, EncodeError> {
        Ok(HostThrow::Raised(Raise {
            class_name: std::any::type_name::<dyn Any + Send + Sync>().to_string(),
            message: self.message.clone(),
            value: self.value.clone(),
        }))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, crate::DecodeError> {
        let (message, value) = decode_host_callable_shell(v)?;
        Ok(HostCallable {
            message,
            original: value.original(),
            value,
        })
    }

    fn baml_ty() -> wire::BamlTy {
        crate::baml_value::internal::class_ty("baml.errors.HostCallable", vec![])
    }
}

impl<T: Any + Send + Sync> crate::baml_value::internal::__BamlValuePrivate for HostCallable<T> {
    fn to_baml(&self, _encoder: &mut Encoder) -> Result<wire::InboundValue, EncodeError> {
        Err(EncodeError::RuntimeOnly {
            what: "a `baml.errors.HostCallable`",
        })
    }

    fn throw_in(
        &self,
        _slot: &wire::BamlTy,
        _encoder: &mut Encoder,
    ) -> Result<HostThrow, EncodeError> {
        Ok(HostThrow::Raised(Raise {
            class_name: std::any::type_name::<T>().to_string(),
            message: self.message.clone(),
            value: self.value.clone(),
        }))
    }

    fn from_baml(v: wire::BamlOutboundValue) -> Result<Self, crate::DecodeError> {
        let (message, value) = decode_host_callable_shell(v)?;
        match Arc::downcast::<T>(value.original()) {
            Ok(original) => Ok(HostCallable {
                message,
                original,
                value,
            }),
            Err(_) => Err(crate::DecodeError::HostCallableTypeMismatch {
                expected: std::any::type_name::<T>(),
            }),
        }
    }

    fn baml_ty() -> wire::BamlTy {
        crate::baml_value::internal::class_ty("baml.errors.HostCallable", vec![])
    }
}

fn slot_args(
    params: &[HostParam],
    args: Vec<wire::BamlToHostArg>,
) -> Result<Vec<wire::BamlOutboundValue>, String> {
    let required = params.iter().filter(|param| !param.optional).count();
    let positional = args.iter().filter(|arg| !arg.is_optional_arg).count();
    let fault = if positional == required {
        args.iter()
            .filter(|arg| arg.is_optional_arg)
            .enumerate()
            .find_map(|(index, arg)| {
                if !params
                    .iter()
                    .any(|param| param.optional && param.name == arg.arg_name)
                {
                    Some(format!("no optional parameter is named `{}`", arg.arg_name))
                } else if args
                    .iter()
                    .filter(|other| other.is_optional_arg)
                    .take(index)
                    .any(|other| other.arg_name == arg.arg_name)
                {
                    Some(format!("argument `{}` is given twice", arg.arg_name))
                } else {
                    None
                }
            })
    } else {
        Some(format!(
            "{positional} positional arguments for {required} required parameters"
        ))
    };
    if let Some(fault) = fault {
        release_args(args);
        return Err(fault);
    }
    let mut positional = Vec::with_capacity(required);
    let mut named: HashMap<String, wire::BamlOutboundValue> = HashMap::new();
    for arg in args {
        let value = arg.value.unwrap_or_default();
        if arg.is_optional_arg {
            named.insert(arg.arg_name, value);
        } else {
            positional.push(value);
        }
    }
    let mut positional = positional.into_iter();
    Ok(params
        .iter()
        .map(|param| {
            if param.optional {
                named.remove(param.name).unwrap_or_default()
            } else {
                positional.next().unwrap_or_else(|| {
                    unreachable!("one positional argument per required parameter, counted above")
                })
            }
        })
        .collect())
}

fn next_argument<T: BamlValue>(
    slots: &mut std::vec::IntoIter<wire::BamlOutboundValue>,
) -> Result<T, String> {
    let slot = slots.next().unwrap_or_default();
    T::from_baml(slot).map_err(|error| {
        slots.by_ref().for_each(crate::outbound::release);
        error.to_string()
    })
}

pub trait HostCallback<Args, Ret, Marker>: Send + Sync + 'static {
    type Throws: BamlValue;
    #[doc(hidden)]
    fn erase(
        self,
        params: &'static [HostParam],
        ret: wire::BamlTy,
        throws: wire::BamlTy,
    ) -> ErasedCall;
}

pub mod markers {
    pub struct Sync;
    pub struct SyncTyped;
    pub struct SyncOpaque;
    pub struct Async;
    pub struct AsyncTyped;
    pub struct AsyncOpaque;
}

fn erased(
    f: impl Fn(Vec<wire::BamlToHostArg>) -> Result<DispatchFuture, String> + Send + Sync + 'static,
) -> ErasedCall {
    Box::new(f)
}

macro_rules! impl_host_callback {
    ($($A:ident)*) => {
        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, R, $($A,)*> HostCallback<($($A,)*), R, markers::Sync> for F
        where
            F: Fn($($A),*) -> R + Send + Sync + 'static,
            R: BamlValue,
            $($A: BamlValue + Send + 'static,)*
        {
            type Throws = std::convert::Infallible;
            fn erase(
                self,
                params: &'static [HostParam],
                ret: wire::BamlTy,
                _throws: wire::BamlTy,
            ) -> ErasedCall {
                erased(move |args| {
                    let mut slots = slot_args(params, args)?.into_iter();
                    $(let $A = next_argument::<$A>(&mut slots)?;)*
                    let value = self($($A),*);
                    Ok(Box::pin(std::future::ready(Completion::returned(&value, &ret))))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::SyncTyped> for F
        where
            F: Fn($($A),*) -> Result<R, E> + Send + Sync + 'static,
            R: BamlValue,
            E: BamlValue,
            $($A: BamlValue + Send + 'static,)*
        {
            type Throws = E;
            fn erase(
                self,
                params: &'static [HostParam],
                ret: wire::BamlTy,
                throws: wire::BamlTy,
            ) -> ErasedCall {
                erased(move |args| {
                    let mut slots = slot_args(params, args)?.into_iter();
                    $(let $A = next_argument::<$A>(&mut slots)?;)*
                    let completion = match self($($A),*) {
                        Ok(value) => Completion::returned(&value, &ret),
                        Err(error) => Completion::thrown(&error, &throws),
                    };
                    Ok(Box::pin(std::future::ready(completion)))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::SyncOpaque> for F
        where
            F: Fn($($A),*) -> Result<R, E> + Send + Sync + 'static,
            R: BamlValue,
            E: std::error::Error + Send + Sync + 'static,
            $($A: BamlValue + Send + 'static,)*
        {
            type Throws = HostCallable;
            fn erase(
                self,
                params: &'static [HostParam],
                ret: wire::BamlTy,
                _throws: wire::BamlTy,
            ) -> ErasedCall {
                erased(move |args| {
                    let mut slots = slot_args(params, args)?.into_iter();
                    $(let $A = next_argument::<$A>(&mut slots)?;)*
                    let completion = match self($($A),*) {
                        Ok(value) => Completion::returned(&value, &ret),
                        Err(error) => Completion::host_error(error),
                    };
                    Ok(Box::pin(std::future::ready(completion)))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, Fut, R, $($A,)*> HostCallback<($($A,)*), R, markers::Async> for F
        where
            F: Fn($($A),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = R> + Send + 'static,
            R: BamlValue,
            $($A: BamlValue + Send + 'static,)*
        {
            type Throws = std::convert::Infallible;
            fn erase(
                self,
                params: &'static [HostParam],
                ret: wire::BamlTy,
                _throws: wire::BamlTy,
            ) -> ErasedCall {
                erased(move |args| {
                    let mut slots = slot_args(params, args)?.into_iter();
                    $(let $A = next_argument::<$A>(&mut slots)?;)*
                    let future = self($($A),*);
                    let ret = ret.clone();
                    Ok(Box::pin(async move { Completion::returned(&future.await, &ret) }))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, Fut, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::AsyncTyped> for F
        where
            F: Fn($($A),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<R, E>> + Send + 'static,
            R: BamlValue,
            E: BamlValue,
            $($A: BamlValue + Send + 'static,)*
        {
            type Throws = E;
            fn erase(
                self,
                params: &'static [HostParam],
                ret: wire::BamlTy,
                throws: wire::BamlTy,
            ) -> ErasedCall {
                erased(move |args| {
                    let mut slots = slot_args(params, args)?.into_iter();
                    $(let $A = next_argument::<$A>(&mut slots)?;)*
                    let future = self($($A),*);
                    let ret = ret.clone();
                    let throws = throws.clone();
                    Ok(Box::pin(async move {
                        match future.await {
                            Ok(value) => Completion::returned(&value, &ret),
                            Err(error) => Completion::thrown(&error, &throws),
                        }
                    }))
                })
            }
        }

        #[allow(non_snake_case, unused_variables, unused_mut)]
        impl<F, Fut, R, E, $($A,)*> HostCallback<($($A,)*), R, markers::AsyncOpaque> for F
        where
            F: Fn($($A),*) -> Fut + Send + Sync + 'static,
            Fut: Future<Output = Result<R, E>> + Send + 'static,
            R: BamlValue,
            E: std::error::Error + Send + Sync + 'static,
            $($A: BamlValue + Send + 'static,)*
        {
            type Throws = HostCallable;
            fn erase(
                self,
                params: &'static [HostParam],
                ret: wire::BamlTy,
                _throws: wire::BamlTy,
            ) -> ErasedCall {
                erased(move |args| {
                    let mut slots = slot_args(params, args)?.into_iter();
                    $(let $A = next_argument::<$A>(&mut slots)?;)*
                    let future = self($($A),*);
                    let ret = ret.clone();
                    Ok(Box::pin(async move {
                        match future.await {
                            Ok(value) => Completion::returned(&value, &ret),
                            Err(error) => Completion::host_error(error),
                        }
                    }))
                })
            }
        }
    };
}

impl_host_callback!();
impl_host_callback!(A1);
impl_host_callback!(A1 A2);
impl_host_callback!(A1 A2 A3);
impl_host_callback!(A1 A2 A3 A4);
impl_host_callback!(A1 A2 A3 A4 A5);
impl_host_callback!(A1 A2 A3 A4 A5 A6);
impl_host_callback!(A1 A2 A3 A4 A5 A6 A7);
impl_host_callback!(A1 A2 A3 A4 A5 A6 A7 A8);

struct CallbackFrame {
    envelope: wire::HostInvocation,
    cancelled: std::sync::atomic::AtomicBool,
}

static CALLBACK_FRAMES: LazyLock<Mutex<HashMap<u32, std::sync::Weak<CallbackFrame>>>> =
    LazyLock::new(Mutex::default);
thread_local! { static SYNC_FRAME: std::cell::RefCell<Option<Arc<CallbackFrame>>> = const { std::cell::RefCell::new(None) }; }
tokio::task_local! { static ASYNC_FRAME: Arc<CallbackFrame>; }

pub(crate) fn current_invocation_state() -> u64 {
    SYNC_FRAME
        .with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|frame| frame.envelope.effective_state)
        })
        .or_else(|| {
            ASYNC_FRAME
                .try_with(|frame| frame.envelope.effective_state)
                .ok()
        })
        .unwrap_or(0)
}

struct SyncFrameScope(Option<Arc<CallbackFrame>>);
impl SyncFrameScope {
    fn enter(frame: Arc<CallbackFrame>) -> Self {
        Self(SYNC_FRAME.with(|slot| slot.replace(Some(frame))))
    }
}
impl Drop for SyncFrameScope {
    fn drop(&mut self) {
        SYNC_FRAME.with(|slot| slot.replace(self.0.take()));
    }
}

extern "C" fn host_cancel_callback(id: u32) {
    if let Some(frame) = CALLBACK_FRAMES
        .lock()
        .unwrap()
        .get(&id)
        .and_then(std::sync::Weak::upgrade)
    {
        frame.cancelled.store(true, Ordering::Release);
    }
}

impl Drop for CallbackFrame {
    fn drop(&mut self) {
        CALLBACK_FRAMES
            .lock()
            .unwrap()
            .remove(&self.envelope.callback_id);
        crate::handle::release_engine_key(self.envelope.effective_state);
        if let Some(cancel) = self.envelope.cancel.take() {
            crate::outbound::release(cancel);
        }
    }
}

#[derive(Clone)]
pub struct Invocation(Arc<CallbackFrame>);
impl Invocation {
    pub fn current() -> Result<Option<Self>, SdkError> {
        let Some(frame) = SYNC_FRAME
            .with(|slot| slot.borrow().clone())
            .or_else(|| ASYNC_FRAME.try_with(Arc::clone).ok())
        else {
            return Ok(None);
        };
        let refused = || SdkError::new("the running callback's invocation could not be captured");
        let effective_state =
            crate::handle::clone_engine_key(frame.envelope.effective_state).ok_or_else(refused)?;
        let mut encoder = Encoder::new();
        let cancel = match &frame.envelope.cancel {
            Some(cancel) => match crate::outbound::clone(cancel, &mut encoder) {
                Ok(cancel) => Some(cancel),
                Err(crate::encode::CloneRefused) => {
                    crate::handle::release_engine_key(effective_state);
                    return Err(refused());
                }
            },
            None => None,
        };
        encoder.commit();
        Ok(Some(Self(Arc::new(CallbackFrame {
            envelope: wire::HostInvocation {
                effective_state,
                cancel,
                ..Default::default()
            },
            cancelled: std::sync::atomic::AtomicBool::new(false),
        }))))
    }
    #[doc(hidden)]
    pub fn cancel<T: crate::BamlValue>(&self) -> Result<T, crate::DecodeError> {
        let mut encoder = Encoder::new();
        let cancel = match &self.0.envelope.cancel {
            Some(cancel) => crate::outbound::clone(cancel, &mut encoder)?,
            None => wire::BamlOutboundValue::default(),
        };
        encoder.commit();
        T::from_baml(cancel)
    }
    pub fn run<T>(&self, body: impl FnOnce() -> T) -> T {
        let _scope = SyncFrameScope::enter(Arc::clone(&self.0));
        body()
    }
    pub fn scope<F: Future>(&self, future: F) -> impl Future<Output = F::Output> + use<F> {
        ASYNC_FRAME.scope(Arc::clone(&self.0), future)
    }
}

thread_local! { static BLOCKING_DISPATCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
pub(crate) fn in_blocking_dispatch() -> bool {
    BLOCKING_DISPATCH.with(std::cell::Cell::get)
}
struct BlockingDispatchScope(bool);
impl BlockingDispatchScope {
    fn enter() -> Self {
        Self(BLOCKING_DISPATCH.with(|slot| slot.replace(true)))
    }
}
impl Drop for BlockingDispatchScope {
    fn drop(&mut self) {
        BLOCKING_DISPATCH.with(|slot| slot.set(self.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PARAMS: &[HostParam] = &[
        HostParam {
            name: "x",
            optional: false,
        },
        HostParam {
            name: "y",
            optional: true,
        },
    ];

    fn positional(value: i64) -> wire::BamlToHostArg {
        wire::BamlToHostArg {
            value: Some(int(value)),
            arg_name: String::new(),
            is_optional_arg: false,
        }
    }

    fn named(name: &str, value: i64) -> wire::BamlToHostArg {
        wire::BamlToHostArg {
            value: Some(int(value)),
            arg_name: name.to_string(),
            is_optional_arg: true,
        }
    }

    fn int(value: i64) -> wire::BamlOutboundValue {
        wire::BamlOutboundValue {
            value: Some(wire::baml_outbound_value::Value::IntValue(value)),
        }
    }

    #[test]
    fn arguments_slot_by_position_and_name() {
        assert_eq!(
            slot_args(PARAMS, vec![positional(1), named("y", 2)]),
            Ok(vec![int(1), int(2)])
        );
        assert_eq!(
            slot_args(PARAMS, vec![positional(1)]),
            Ok(vec![int(1), wire::BamlOutboundValue::default()])
        );
    }

    #[test]
    fn arguments_that_do_not_match_the_parameters_are_refused() {
        assert_eq!(
            slot_args(PARAMS, vec![]),
            Err("0 positional arguments for 1 required parameters".to_string())
        );
        assert_eq!(
            slot_args(PARAMS, vec![positional(1), positional(2)]),
            Err("2 positional arguments for 1 required parameters".to_string())
        );
        assert_eq!(
            slot_args(PARAMS, vec![positional(1), named("z", 2)]),
            Err("no optional parameter is named `z`".to_string())
        );
        assert_eq!(
            slot_args(PARAMS, vec![positional(1), named("x", 2)]),
            Err("no optional parameter is named `x`".to_string())
        );
        assert_eq!(
            slot_args(PARAMS, vec![positional(1), named("y", 2), named("y", 3)]),
            Err("argument `y` is given twice".to_string())
        );
    }

    #[test]
    fn host_callables_are_raised_never_encoded() {
        let value = HostValue::new(7_u8);
        let error = HostCallable {
            message: "boom".to_string(),
            original: value.original(),
            value,
        };
        assert!(matches!(
            error.to_baml(&mut Encoder::new()),
            Err(EncodeError::RuntimeOnly { .. })
        ));
        let slot = <HostCallable as __BamlValuePrivate>::baml_ty();
        let Ok(HostThrow::Raised(raise)) = error.throw_in(&slot, &mut Encoder::new()) else {
            panic!("a HostCallable is raised");
        };
        assert_eq!(raise.message, "boom");
        assert_eq!(raise.value, error.value);
    }

    fn opaque(key: u64) -> wire::BamlOutboundValue {
        wire::BamlOutboundValue {
            value: Some(wire::baml_outbound_value::Value::HandleValue(
                wire::BamlOutboundHandle {
                    key,
                    handle_type: wire::BamlHandleType::HostValueOpaque as i32,
                    ty: None,
                    pin: 0,
                },
            )),
        }
    }

    fn sent(value: &HostValue) -> u64 {
        let mut encoder = Encoder::new();
        let key = value.send(&mut encoder);
        encoder.commit();
        key
    }

    #[test]
    fn sends_take_references_and_rollbacks_give_back_only_theirs() {
        let value = HostValue::new("mine");
        let key = sent(&value);
        assert_eq!(references(key), Some(1));
        assert_eq!(sent(&value), key);
        assert_eq!(references(key), Some(2));

        let mut encoder = Encoder::new();
        crate::outbound::to_inbound(&opaque(key), &mut encoder).unwrap();
        crate::outbound::to_inbound(&opaque(key), &mut encoder).unwrap();
        assert_eq!(references(key), Some(4));
        drop(encoder);
        assert_eq!(references(key), Some(2));

        host_release_callback(key, 2);
        assert_eq!(references(key), None);
        assert_eq!(
            crate::outbound::to_inbound(&opaque(key), &mut Encoder::new()),
            Err(EncodeError::ReleasedHostValue)
        );
        let fresh = sent(&value);
        assert_ne!(fresh, key);
        host_release_callback(fresh, 1);
    }

    #[test]
    fn a_rolled_back_registration_is_gone() {
        let value = HostValue::new(1_u8);
        let mut encoder = Encoder::new();
        let key = value.send(&mut encoder);
        drop(encoder);
        assert_eq!(references(key), None);
    }

    #[test]
    fn a_release_racing_a_re_send_does_not_lose_the_key() {
        for _ in 0..200 {
            let key = sent(&HostValue::new(()));
            let sender = std::thread::spawn(move || {
                let mut encoder = Encoder::new();
                let resent = crate::outbound::to_inbound(&opaque(key), &mut encoder);
                encoder.commit();
                resent.map(|_| ())
            });
            host_release_callback(key, 1);
            match sender.join().unwrap() {
                Ok(()) => {
                    assert_eq!(references(key), Some(1));
                    host_release_callback(key, 1);
                    assert_eq!(references(key), None);
                }
                Err(error) => {
                    assert_eq!(error, EncodeError::ReleasedHostValue);
                    assert_eq!(references(key), None);
                }
            }
        }
    }

    #[test]
    fn a_host_value_decoded_twice_is_the_same_value() {
        let original = HostValue::new(String::from("mine"));
        let key = sent(&original);
        let first = HostValue::from_baml(opaque(key)).unwrap();
        let second = HostValue::from_baml(opaque(key)).unwrap();
        assert!(Arc::ptr_eq(&first.0, &original.0));
        assert!(Arc::ptr_eq(&second.0, &original.0));

        host_release_callback(key, 1);
        assert_eq!(references(key), None);
        assert_eq!(first, second);
        assert_eq!(
            first.downcast_ref::<String>().map(String::as_str),
            Some("mine")
        );
        let fresh = sent(&first);
        assert_ne!(fresh, key);
        assert_eq!(sent(&second), fresh);
        assert_eq!(references(fresh), Some(2));
        host_release_callback(fresh, 2);
        assert_eq!(
            HostValue::from_baml(opaque(key)).unwrap_err(),
            crate::DecodeError::DeadHostHandle { key }
        );
    }
}

#[cfg(test)]
mod live_tests {
    use std::{collections::HashMap, convert::Infallible, sync::OnceLock};

    use super::*;
    use crate::{baml_value::internal::function_param, dynamic, runtime};

    const BAML_SRC: &str = r#"
function echo(value: baml.host.Value) -> baml.host.Value { value }
function throw_back(value: baml.host.Value) -> int throws baml.host.Value { throw value }
function call_back(cb: (value: baml.host.Value) -> int, value: baml.host.Value) -> int {
  cb(value)
}
"#;

    fn ensure_runtime() {
        static INIT: OnceLock<()> = OnceLock::new();
        INIT.get_or_init(|| {
            crate::test_support::locate_dev_engine();
            let files = HashMap::from([("main.baml".to_string(), BAML_SRC.to_string())]);
            let root = std::env::temp_dir();
            let root = root.to_string_lossy();
            runtime::initialize_from_files(root.trim_end_matches('/'), &files)
                .expect("runtime initializes");
        });
    }

    fn collect_garbage() {
        runtime::invoke_sync::<(), Infallible>("baml.sys.collect_garbage", |_| Ok(vec![]))
            .expect("the collection runs");
    }

    fn references_after_collection(key: u64) -> Option<u64> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            collect_garbage();
            let out = references(key);
            if out.is_none() || std::time::Instant::now() >= deadline {
                return out;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    fn echo<R: BamlValue>(value: &HostValue) -> R {
        runtime::invoke_sync::<R, Infallible>("user.echo", |args| {
            args.value("value", value, &HostValue::baml_ty())?;
            Ok(vec![])
        })
        .expect("echo returns its argument")
    }

    fn key_of(value: &HostValue) -> u64 {
        value.0.key.lock().unwrap().expect("the value was sent")
    }

    #[test]
    fn a_held_host_value_decodes_after_a_collection() {
        ensure_runtime();
        let sent = HostValue::new(String::from("mine"));
        let held: dynamic::Value = echo(&sent);
        let key = key_of(&sent);
        collect_garbage();
        assert!(references(key).is_some(), "the pin keeps the key");
        let back = held.decode::<HostValue>().expect("the key resolves");
        assert_eq!(back, sent);
        assert!(Arc::ptr_eq(&back.0, &sent.0));

        drop(held);
        assert_eq!(
            references_after_collection(key),
            None,
            "the released pin gave the key back"
        );
        let again: HostValue = echo(&back);
        assert_eq!(again, sent);
        assert_ne!(key_of(&again), key);
    }

    #[test]
    fn a_decoded_result_releases_its_pin() {
        ensure_runtime();
        let sent = HostValue::new(7_u32);
        let back: HostValue = echo(&sent);
        let key = key_of(&sent);
        assert!(Arc::ptr_eq(&back.0, &sent.0));
        assert_eq!(references_after_collection(key), None);
        assert_eq!(back.downcast_ref::<u32>(), Some(&7));
    }

    #[test]
    fn a_thrown_host_value_releases_its_pin_when_dropped() {
        ensure_runtime();
        let sent = HostValue::new(3_i32);
        let error = runtime::invoke_sync::<i64, Infallible>("user.throw_back", |args| {
            args.value("value", &sent, &HostValue::baml_ty())?;
            Ok(vec![])
        })
        .expect_err("the value is thrown");
        let key = key_of(&sent);
        let crate::Error::Runtime { thrown, .. } = error else {
            panic!("an undeclared throw is a runtime error: {error:?}");
        };
        collect_garbage();
        assert_eq!(thrown.value().decode::<HostValue>().unwrap(), sent);
        drop(thrown);
        assert_eq!(references_after_collection(key), None);
    }

    #[test]
    fn a_callback_argument_releases_its_pin() {
        const PARAMS: &[HostParam] = &[HostParam {
            name: "value",
            optional: false,
        }];
        ensure_runtime();
        let sent = HostValue::new(5_i64);
        let expected = sent.clone();
        let result = runtime::invoke_sync::<i64, Infallible>("user.call_back", |args| {
            args.callable(
                "cb",
                move |value: HostValue| {
                    assert_eq!(value, expected);
                    *value.downcast_ref::<i64>().unwrap() + 1
                },
                PARAMS,
                CallableTy::new(
                    vec![function_param(None, HostValue::baml_ty())],
                    i64::baml_ty(),
                    crate::baml_value::internal::leaf_ty(wire::baml_ty::Ty::Unknown(
                        wire::BamlTyUnknown {},
                    )),
                ),
            )?;
            args.value("value", &sent, &HostValue::baml_ty())?;
            Ok(vec![])
        })
        .expect("the callback runs");
        assert_eq!(result, 6);
        let key = key_of(&sent);
        assert_eq!(references_after_collection(key), None);
    }
}
