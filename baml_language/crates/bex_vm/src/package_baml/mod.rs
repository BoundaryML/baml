//! Native function implementations for BAML builtins.
//!
//! Each sub-module implements one or more generated traits:
//!
//! - `array` — `BamlClassArray` (push, concat, slice, ...)
//! - `crypto` — `BamlClassCrypto{Aes128,Aes256}GcmSiv` (AEAD seal/open)
//! - `float` — `BamlClassFloat` (predicates, rounding, math, trig, ...)
//! - `int` — `BamlClassInt` (abs, min, max, clamp, bit ops, ...)
//! - `string` — `BamlClassString` (length, trim, split, ...)
//! - `map` — `BamlClassMap` (has, get, set, delete, ...)
//! - `media` — `BamlClassMedia{Pdf,Audio,Video,Image}` + `BamlNamespaceMedia`
//! - `ops` — `BamlClassOps*` (`Equals` for `uint8array` + operator dispatch drivers)
//! - `regex` — `BamlClassRegexRegex` + `BamlNamespaceRegex` (pattern
//!   compilation, matching, splitting, template replacement)
//! - `root` — `BamlPackageBaml` (`deep_copy`, the numeric-array
//!   reductions `_sum_int` / `_sum_float` / `_mean_float` / `_median_float`,
//!   the saturating `_trunc_to_int`, and the `Sortable.sort` fast path
//!   `_is_primitive_array` / `_rust_sort`)
//!
//! # Adding a new builtin
//!
//! 1. Add the definition in the `.baml` stdlib under `crates/baml_builtins2/baml_std/`
//! 2. Implement the method in the appropriate sub-module's `impl` block

mod array;
pub(crate) mod bigint;
mod crypto;
mod csv;
mod error_context;
mod float;
mod future;
mod hasher;
mod hashing;
mod int;
pub mod json;
mod map;
pub mod media;
mod ops;
pub(crate) use ops::{EnumEqualsMemo, equals_without_driver};
pub mod prompt;
mod random;
mod regex;
pub(crate) mod resolve;
pub(crate) use resolve::ImplResolver;
pub(crate) mod root;
mod spawn;
pub use spawn::{
    SpawnLaunch, alloc_projected_cancel_token, cancel_token_members, plan_body, spawn_launch,
};
mod stack_trace;
mod string;
mod sync;
pub use sync::MonitorRoot;
pub(crate) use sync::TaskMonitors;
mod sys;
mod time;
mod toml;
mod uint8array;
mod unknown_error;
mod yaml;

use bex_heap::TlabHolder;
use bex_vm_types::{
    ArrayReadGuard, HeapPtr, MapReadGuard, RootHaver, RootVisitor,
    types::{InstanceRef, Object, Type, Value},
};
use indexmap::IndexMap;

use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
};

/// Result type for native functions.
pub type NativeFunctionResult = Result<Value, VmRustFnError>;

/// Native function type alias.
pub type NativeFunction = fn(&mut BexVm, &[Value]) -> NativeCallResult;

/// Result returned by native functions. Non-yielding functions return `Done` or
/// `Error`; yielding functions (like `array.map`) may return `YieldToCall` to
/// invoke a bytecode callback via the CPS trampoline.
pub enum NativeCallResult {
    /// Native function completed successfully.
    Done(Value),
    /// Native function failed.
    Error(VmRustFnError),
    /// Yield control to call a bytecode function, then invoke the continuation
    /// with its return value.
    ///
    /// `type_args` carries explicit BEP-039 type arguments to seed the callee's
    /// frame.  This is the native counterpart of the `Call` instruction's
    /// type-arg channel — required so native helpers like `baml.json.to`
    /// can dispatch a generic class' `from_json` (e.g. `Box<Secret>.from_json`)
    /// with the right `T` substitution.  Pass `vec![]` for non-generic callees.
    YieldToCall {
        callee: HeapPtr,
        args: Vec<Value>,
        type_args: Vec<bex_vm_types::RealizedTy>,
        continuation: Box<dyn Continuation>,
    },
    /// Park the VM in `state` (e.g. `VmExecState::AwaitAny` or
    /// `VmExecState::Checkpoint`), resuming by calling `continuation` with
    /// `Value::NULL` once the engine resumes the VM.
    Park {
        state: crate::VmExecState,
        continuation: Box<dyn Continuation>,
    },
}

impl From<VmRustFnError> for NativeCallResult {
    fn from(err: VmRustFnError) -> Self {
        NativeCallResult::Error(err)
    }
}

impl From<VmInternalError> for NativeCallResult {
    fn from(err: VmInternalError) -> Self {
        NativeCallResult::Error(VmRustFnError::InternalError(err))
    }
}

/// A continuation that resumes a native function after a bytecode callback returns.
/// It holds heap pointers across that yield, so it is a [`RootHaver`]: the
/// compacting collector scans and repoints them like any other root.
pub trait Continuation: RootHaver {
    /// Invoke the continuation with the callback's return value.
    fn call(self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult;
}

pub(super) fn chain(
    vm: &mut BexVm,
    result: NativeCallResult,
    next: Box<dyn Continuation>,
) -> NativeCallResult {
    match result {
        NativeCallResult::Done(value) => next.call(vm, value),
        NativeCallResult::Error(error) => NativeCallResult::Error(error),
        NativeCallResult::YieldToCall {
            callee,
            args,
            type_args,
            continuation,
        } => NativeCallResult::YieldToCall {
            callee,
            args,
            type_args,
            continuation: Box::new(ChainedContinuation {
                inner: continuation,
                next,
            }),
        },
        NativeCallResult::Park {
            state,
            continuation,
        } => NativeCallResult::Park {
            state,
            continuation: Box::new(ChainedContinuation {
                inner: continuation,
                next,
            }),
        },
    }
}

struct ChainedContinuation {
    inner: Box<dyn Continuation>,
    next: Box<dyn Continuation>,
}

impl RootHaver for ChainedContinuation {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self { inner, next } = self;
        inner.visit_roots(visitor);
        next.visit_roots(visitor);
    }
}

impl Continuation for ChainedContinuation {
    fn call(self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        let result = self.inner.call(vm, value);
        chain(vm, result, self.next)
    }
}

/// Returns the dispatched callee's result unchanged. Shared by the single-call
/// shims (`string.to<T>`'s `from_string` dispatch, `reflect.call_any`) whose
/// only job is to dispatch one call and surface its value.
pub(crate) struct PassThroughContinuation;

impl RootHaver for PassThroughContinuation {
    fn visit_roots(&mut self, _visitor: &mut dyn RootVisitor) {}
}

impl Continuation for PassThroughContinuation {
    fn call(self: Box<Self>, _vm: &mut BexVm, value: Value) -> NativeCallResult {
        NativeCallResult::Done(value)
    }
}

/// A typed view of an array receiver: its declared element type alongside the
/// backing slice.
///
/// Mirrors the generated class `view::` structs — the element type rides *with*
/// the receiver so a builtin that preserves it (`filter`, …) can tag its result
/// array without a side channel. Derefs to `[Value]`, so slice-only array
/// builtins take it in place of `&[Value]` with no body changes.
pub struct ArrayView<'a> {
    /// The receiver array's declared element type (`T` of `T[]`).
    pub ty: &'a bex_vm_types::RealizedTy,
    /// The receiver array's elements.
    pub data: &'a [Value],
}

impl std::ops::Deref for ArrayView<'_> {
    type Target = [Value];
    fn deref(&self) -> &[Value] {
        self.data
    }
}

/// A typed view of a map receiver: its declared key/value types alongside the
/// insertion-ordered entries.
///
/// The map analogue of [`ArrayView`] — the key and value types ride *with* the
/// receiver so a builtin that preserves them can tag its result map without a
/// side channel. Derefs to the underlying [`bex_vm_types::MapData`].
pub struct MapView<'a> {
    /// The receiver map's declared key type (`K` of `map<K, V>`).
    pub key_ty: &'a bex_vm_types::RealizedTy,
    /// The receiver map's declared value type (`V` of `map<K, V>`).
    pub value_ty: &'a bex_vm_types::RealizedTy,
    /// The receiver map's entries.
    pub data: &'a bex_vm_types::MapData,
}

impl std::ops::Deref for MapView<'_> {
    type Target = bex_vm_types::MapData;
    fn deref(&self) -> &bex_vm_types::MapData {
        self.data
    }
}

// Generate the BamlClass*/BamlNamespace*/BamlPackageBaml trait hierarchy.
// `unsafe_code` is intentional: float-boxed Object reads use `ptr.get()`
// which is unsafe; the surrounding accessors uphold the heap-permit
// contract (see `BexVm::get_object`).
#[allow(
    unused_variables,
    unsafe_code,
    // Synthetic `implement Interface for Type` names aren't strict Rust
    // casing: trait names like `BamlClassOpsEquals_for_int` aren't
    // UpperCamelCase, and dispatch methods like
    // `__dispatch_ops_equals_for_map_k__v_` (from `map<K, V>`) aren't snake_case.
    non_camel_case_types,
    clippy::wildcard_imports,
    clippy::pub_underscore_fields,
    clippy::used_underscore_binding,
    clippy::elidable_lifetime_names,
    clippy::get_first,
    clippy::iter_not_returning_iterator,
    clippy::needless_lifetimes,
    clippy::redundant_closure_call,
    // Static builtin constructors (e.g. `baml.spawn.CancelToken.new`) are
    // generated as trait methods returning `Value` (the heap instance), not
    // `Self` — that is the codegen contract, not a smell.
    clippy::new_ret_no_self,
    clippy::too_many_arguments,
    non_snake_case
)]
mod generated {
    use super::*;
    include!(concat!(env!("OUT_DIR"), "/nativefunctions_generated.rs"));
}
pub use generated::*;

/// The VM's native function implementations.
pub struct PackageBamlImpl;

/// A rule-resolved shim callee: one method entry of the receiver's impl rule,
/// with its realized frame.
pub(super) struct ShimRuleMethod {
    /// The resolved body: the impl's provided method, or the interface's
    /// default.
    callee: HeapPtr,
    /// The callee's realized owner frame (`[impl bindings..]` for a
    /// provided method, `[Self, iface args..]` for an adopted default).
    type_args: Vec<bex_vm_types::RealizedTy>,
    /// `true` when `callee` IS the interface's default body — the shims'
    /// no-provided-method case (their structural fallback renders exactly
    /// what the default body delegates to).
    is_default: bool,
}

/// The rule-resolved `method` entry behind a value-position stdlib shim: `v`'s
/// impl of the stdlib interface `iface`, read off the impl-rule tables exactly
/// as `dispatch_op` (ops.rs) reads operators — never by constructing a
/// mangled global name, so blanket and out-of-body impls and runtime-declared
/// classes all resolve. Pure resolution over `&BexVm` with no VM-heap
/// allocation, so it is safe in GC-sensitive collection passes.
///
/// `Ok(None)` = no concrete receiver type or no applicable rule — the shims'
/// structural-fallback case. A frame that fails to realize is an internal
/// error, never a silent fallback.
pub(super) fn shim_rule_method(
    vm: &BexVm,
    v: Value,
    iface: baml_base::LangItem,
    method: &str,
) -> Result<Option<ShimRuleMethod>, VmInternalError> {
    // The interface by identity; `None` only in a program without the stdlib.
    let Some(iface_head) = vm.lang_head(iface) else {
        return Ok(None);
    };
    let Some(self_ty) = vm.value_concrete_ty(v) else {
        return Ok(None);
    };
    let resolver = resolve::ImplResolver::for_value(vm, v);
    let Some((rule, bound_args)) =
        resolver.resolve_implements_rule(&self_ty.into(), iface_head, &[])
    else {
        return Ok(None);
    };
    let resolved = resolver.rule_method_impl(&rule, method)?;
    let type_args = resolver.realize_frame(&resolved.method.frame, &bound_args)?;
    Ok(Some(ShimRuleMethod {
        callee: resolved.method.fqn,
        type_args,
        is_default: resolved.is_default,
    }))
}

/// Bind a [`shim_rule_method`] resolution to its receiver: the curried frame
/// is the rule's realized method frame, which a blanket impl or an adopted
/// default can make different from the receiver's own type arguments that
/// `receiver_type_args` gives a `MakeBoundMethod`.
fn rule_bound_method(vm: &mut BexVm, v: Value, resolved: ShimRuleMethod) -> HeapPtr {
    vm.alloc_bound_method(bex_vm_types::BoundMethod {
        function: resolved.callee,
        receiver: v,
        type_args: resolved.type_args.into_boxed_slice(),
    })
}

/// For a value `v` whose impl of `baml.ToString` provides its own
/// `to_string`, resolve it through the impl rules and return a
/// `BoundMethod { to_string, receiver: v }`. `Ok(None)` when `v`'s type has no
/// rule or its rule adopts the structural default body — the caller then
/// renders `v` with the structural default. Used by the override-honoring
/// walker behind `baml._to_string_default` (`root.rs`), which renders nested
/// values for `string.from`.
pub(super) fn make_to_string_callee(
    vm: &mut BexVm,
    v: Value,
) -> Result<Option<HeapPtr>, VmInternalError> {
    match shim_rule_method(vm, v, crate::lang_items::BAML_TO_STRING, "to_string")? {
        Some(resolved) if !resolved.is_default => Ok(Some(rule_bound_method(vm, v, resolved))),
        _ => Ok(None),
    }
}

/// For a value `v` whose impl of `baml.ToJson` provides its own `to_json`,
/// resolve it through the impl rules and return a
/// `BoundMethod { to_json, receiver: v }`. `Ok(None)` when `v`'s type has no
/// rule or its rule adopts the structural default body — the caller then
/// renders `v` with the structural default. The json analog of
/// [`make_to_string_callee`].
pub(super) fn make_to_json_callee(
    vm: &mut BexVm,
    v: Value,
) -> Result<Option<HeapPtr>, VmInternalError> {
    match shim_rule_method(vm, v, crate::lang_items::BAML_TO_JSON, "to_json")? {
        Some(resolved) if !resolved.is_default => Ok(Some(rule_bound_method(vm, v, resolved))),
        _ => Ok(None),
    }
}

// =============================================================================
// Public module-level function wrappers
//
// `vm.rs` calls these as free functions in the `crate::native` module.
// They delegate to the generated glue methods on `VmNatives`.
// =============================================================================

/// The stdlib packages whose natives this VM implements, each paired with its
/// dispatcher. Every one dispatches through its generated root trait (see `baml_builtins2_codegen`), so no entry can drift from its
/// `.baml` declarations.
///
/// One entry per package drives both resolution and the missing-native check,
/// so adding a package is a single line here plus its `build.rs` generation.
type NativeResolver = fn(&str) -> Option<NativeFunction>;

const VM_NATIVE_PACKAGES: &[(&str, NativeResolver)] = &[
    ("baml.", PackageBamlImpl::get_native_fn),
    (
        "ai.",
        <crate::package_ai::PackageAiImpl as crate::package_ai::BamlPackageAi>::get_native_fn,
    ),
    (
        "reflect.",
        <crate::package_reflect::PackageReflectImpl as crate::package_reflect::BamlPackageReflect>::get_native_fn,
    ),
    (
        "trace.",
        <crate::package_trace::PackageTraceImpl as crate::package_trace::BamlPackageTrace>::get_native_fn,
    ),
    (
        "sap.",
        <crate::package_sap::PackageSapImpl as crate::package_sap::BamlPackageSap>::get_native_fn,
    ),
];

/// Managed error handler for native-only `baml.url.*` functions invoked on the
/// legacy VM: returns a `VmInternalError` through the normal error boundary
/// rather than hitting a Rust panic on `NativeUnresolved`.
fn unsupported_baml_url_in_vm(_vm: &mut BexVm, _args: &[Value]) -> NativeCallResult {
    NativeCallResult::Error(VmRustFnError::InternalError(
        VmInternalError::MissingNativeFunction {
            name: "baml.url (native-only; run with `--native`)".to_string(),
        },
    ))
}

/// Resolves native function pointers for `NativeUnresolved` functions at load.
///
/// Dispatch keys on the function's `native_key` (minted by emit for every
/// `rust function` body), never its display name. Two shapes fail HERE, at
/// load, rather than at first call: an unkeyed native body (no key can ever
/// resolve it) and a VM-owned key with no native behind it (the package's
/// generated trait requires an implementation for every `rust function` it
/// declares). Keyed functions from other stdlib packages (`assert.*`, …)
/// stay `NativeUnresolved` for a future implementation to
/// wire up, and fail only if actually called.
pub fn attach_builtins(object: Object) -> Result<Object, VmInternalError> {
    Ok(match object {
        Object::Function(function) => {
            let kind = match function.kind {
                bex_vm_types::FunctionKind::Bytecode => bex_vm_types::FunctionKind::Bytecode,
                bex_vm_types::FunctionKind::SysOp(op) => bex_vm_types::FunctionKind::SysOp(op),
                bex_vm_types::FunctionKind::NativeUnresolved => {
                    // Dispatch through the dedicated `native_key` (minted by
                    // emit for `rust function` bodies), never the display
                    // name. Every `NativeUnresolved` function IS such a body,
                    // and emit keys every one — an UNKEYED body can never
                    // resolve, so it fails here at load instead of crashing
                    // `NativeUnresolved` at first call.
                    let Some(key) = function.native_key.as_deref() else {
                        return Err(VmInternalError::MissingNativeFunction {
                            name: function.name(),
                        });
                    };
                    // Native-only stdlib namespaces (implemented exclusively in
                    // `std_*` crates for the `bex2` / Cranelift runtime) bind a
                    // managed error stub on the legacy VM so programs referencing
                    // their types (e.g. `baml.http.fetch`'s `string | baml.url.Url`)
                    // still load and run, while invoking a `baml.url.*` native
                    // returns a clean `VmInternalError` instead of panicking.
                    if key.starts_with("baml.url.") {
                        bex_vm_types::FunctionKind::Native(
                            unsupported_baml_url_in_vm as *const (),
                            None,
                        )
                    } else {
                        // Only VM-owned packages resolve here; keyed functions
                        // from other stdlib packages (assert, testing, …) stay
                        // unresolved for a future implementation to wire up.
                        let owner = VM_NATIVE_PACKAGES
                            .iter()
                            .find(|(prefix, _)| key.starts_with(prefix))
                            .map(|(_, resolve)| resolve);
                        match owner {
                            Some(resolve) => match resolve(key) {
                                Some(native_function) => bex_vm_types::FunctionKind::Native(
                                    native_function as *const (),
                                    resolve(&format!("{key}$local"))
                                        .map(|local| local as *const ()),
                                ),
                                // A VM-owned key with no native is a build error,
                                // not a deferral: the package's generated trait
                                // requires an implementation for every
                                // `rust function` it declares. Report the KEY —
                                // it is what the generated dispatch matched on.
                                None => {
                                    return Err(VmInternalError::MissingNativeFunction {
                                        name: key.to_string(),
                                    });
                                }
                            },
                            None => bex_vm_types::FunctionKind::NativeUnresolved,
                        }
                    }
                }
                bex_vm_types::FunctionKind::Native(ptr, local) => {
                    bex_vm_types::FunctionKind::Native(ptr, local)
                }
            };
            Object::Function(Box::new(bex_vm_types::Function {
                identity: function.identity,
                source_file: function.source_file,
                docstring: function.docstring,
                arity: function.arity,
                real_local_count: function.real_local_count,
                bytecode: function.bytecode,
                kind,
                telemetry_function_id: None,
                telemetry_registration: bex_vm_types::FunctionRegistration::default(),
                telemetry_policy_id: function.telemetry_policy_id,
                hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
                local_names: function.local_names,
                debug_locals: function.debug_locals,
                span: function.span,
                return_type: function.return_type,
                param_names: function.param_names,
                param_types: function.param_types,
                param_has_default: function.param_has_default,
                display_type_params: function.display_type_params,
                type_param_names: function.type_param_names,
                generic_param_bounds: function.generic_param_bounds,
                display_param_types: function.display_param_types,
                display_return_type: function.display_return_type,
                throws_type: function.throws_type,
                origin: function.origin,
                native_key: function.native_key,
                body_meta: function.body_meta,
                trace_passthrough: function.trace_passthrough,
                owner: function.owner,
            }))
        }
        other => other,
    })
}
