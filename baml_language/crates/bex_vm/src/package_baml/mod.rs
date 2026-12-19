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
mod prompt;
mod random;
mod regex;
pub(crate) mod resolve;
pub(crate) use resolve::ImplResolver;
pub(crate) mod root;
pub(crate) mod sap;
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

pub type NativeFunctionResult = Result<Value, VmRustFnError>;

pub type NativeFunction = fn(&mut BexVm, &[Value]) -> NativeCallResult;

pub enum NativeCallResult {
    Done(Value),
    Error(VmRustFnError),
    YieldToCall {
        callee: HeapPtr,
        args: Vec<Value>,
        type_args: Vec<bex_vm_types::RealizedTy>,
        continuation: Box<dyn Continuation>,
    },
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

pub trait Continuation: RootHaver {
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

pub(crate) struct PassThroughContinuation;

impl RootHaver for PassThroughContinuation {
    fn visit_roots(&mut self, _visitor: &mut dyn RootVisitor) {}
}

impl Continuation for PassThroughContinuation {
    fn call(self: Box<Self>, _vm: &mut BexVm, value: Value) -> NativeCallResult {
        NativeCallResult::Done(value)
    }
}

pub struct ArrayView<'a> {
    pub ty: &'a bex_vm_types::RealizedTy,
    pub data: &'a [Value],
}

impl std::ops::Deref for ArrayView<'_> {
    type Target = [Value];
    fn deref(&self) -> &[Value] {
        self.data
    }
}

pub struct MapView<'a> {
    pub key_ty: &'a bex_vm_types::RealizedTy,
    pub value_ty: &'a bex_vm_types::RealizedTy,
    pub data: &'a bex_vm_types::MapData,
}

impl std::ops::Deref for MapView<'_> {
    type Target = bex_vm_types::MapData;
    fn deref(&self) -> &bex_vm_types::MapData {
        self.data
    }
}

#[allow(
    unused_variables,
    unsafe_code,
    non_camel_case_types,
    clippy::wildcard_imports,
    clippy::pub_underscore_fields,
    clippy::used_underscore_binding,
    clippy::elidable_lifetime_names,
    clippy::get_first,
    clippy::iter_not_returning_iterator,
    clippy::needless_lifetimes,
    clippy::redundant_closure_call,
    clippy::new_ret_no_self,
    clippy::too_many_arguments,
    non_snake_case
)]
mod generated {
    use super::*;
    include!(concat!(env!("OUT_DIR"), "/nativefunctions_generated.rs"));
}
pub use generated::*;

pub struct PackageBamlImpl;

pub(super) struct ShimRuleMethod {
    callee: HeapPtr,
    type_args: Vec<bex_vm_types::RealizedTy>,
    is_default: bool,
}

pub(super) fn shim_rule_method(
    vm: &BexVm,
    v: Value,
    iface: baml_base::LangItem,
    method: &str,
) -> Result<Option<ShimRuleMethod>, VmInternalError> {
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

fn rule_bound_method(vm: &mut BexVm, v: Value, resolved: ShimRuleMethod) -> HeapPtr {
    vm.alloc_bound_method(bex_vm_types::BoundMethod {
        function: resolved.callee,
        receiver: v,
        type_args: resolved.type_args.into_boxed_slice(),
    })
}

pub(super) fn make_to_string_callee(
    vm: &mut BexVm,
    v: Value,
) -> Result<Option<HeapPtr>, VmInternalError> {
    match shim_rule_method(vm, v, crate::lang_items::BAML_TO_STRING, "to_string")? {
        Some(resolved) if !resolved.is_default => Ok(Some(rule_bound_method(vm, v, resolved))),
        _ => Ok(None),
    }
}

pub(super) fn make_to_json_callee(
    vm: &mut BexVm,
    v: Value,
) -> Result<Option<HeapPtr>, VmInternalError> {
    match shim_rule_method(vm, v, crate::lang_items::BAML_TO_JSON, "to_json")? {
        Some(resolved) if !resolved.is_default => Ok(Some(rule_bound_method(vm, v, resolved))),
        _ => Ok(None),
    }
}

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
];

fn unsupported_baml_url_in_vm(_vm: &mut BexVm, _args: &[Value]) -> NativeCallResult {
    NativeCallResult::Error(VmRustFnError::InternalError(
        VmInternalError::MissingNativeFunction {
            name: "baml.url (native-only; run with `--native`)".to_string(),
        },
    ))
}

pub fn attach_builtins(object: Object) -> Result<Object, VmInternalError> {
    Ok(match object {
        Object::Function(function) => {
            let kind = match function.kind {
                bex_vm_types::FunctionKind::Bytecode => bex_vm_types::FunctionKind::Bytecode,
                bex_vm_types::FunctionKind::SysOp(op) => bex_vm_types::FunctionKind::SysOp(op),
                bex_vm_types::FunctionKind::NativeUnresolved => {
                    let Some(key) = function.native_key.as_deref() else {
                        return Err(VmInternalError::MissingNativeFunction {
                            name: function.name(),
                        });
                    };
                    if key.starts_with("baml.url.") {
                        bex_vm_types::FunctionKind::Native(
                            unsupported_baml_url_in_vm as *const (),
                            None,
                        )
                    } else {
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
