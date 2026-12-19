use std::sync::Arc;

use bex_vm_types::{
    HeapPtr, LimitInner, LimitSet, ObjectType, RealizedTy, RustPayload,
    cancellation::{CancelTokenState, CancellationSource},
    types::{CancellationToken, Value},
};

use super::{BamlClassSpawnCancelToken, BamlNamespaceSpawn, PackageBamlImpl, copy, view};
use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
};

pub fn cancel_token_members(vm: &BexVm, value: Value) -> Option<Vec<CancellationSource>> {
    match &vm.as_rust_instance(&value).ok()?.payload {
        RustPayload::CancelToken(state) => Some(state.sources().collect()),
        _ => None,
    }
}

pub fn alloc_projected_cancel_token(
    vm: &mut BexVm,
    own: CancellationToken,
    inputs: Vec<CancellationSource>,
) -> Value {
    alloc_cancel_token(vm, CancelTokenState::new(own, inputs))
}

fn alloc_cancel_token(vm: &mut BexVm, state: CancelTokenState) -> Value {
    copy::spawn::CancelToken {
        payload: Arc::new(state),
    }
    .to_value(vm)
}

pub(super) fn clamp_to_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

impl BamlClassSpawnCancelToken for PackageBamlImpl {
    #[allow(clippy::new_ret_no_self)]
    fn new(vm: &mut BexVm) -> Result<Value, VmRustFnError> {
        Ok(alloc_cancel_token(vm, CancelTokenState::fresh()))
    }

    fn any(vm: &mut BexVm, tokens: &[Value]) -> Result<Value, VmRustFnError> {
        let inputs = tokens
            .iter()
            .filter_map(|&token| cancel_token_members(vm, token))
            .flatten()
            .collect::<Vec<_>>();
        Ok(alloc_cancel_token(
            vm,
            CancelTokenState::new(CancellationToken::new(), inputs),
        ))
    }

    fn cancel(vm: &mut BexVm, canceltoken: &Value) -> Result<i64, VmRustFnError> {
        let canceltoken = view::spawn::CancelToken {
            instance: vm.as_rust_instance(canceltoken)?,
        };
        Ok(
            i64::from(canceltoken.payload().cancel()),
        )
    }

    fn is_cancelled(vm: &mut BexVm, canceltoken: &Value) -> Result<bool, VmRustFnError> {
        let canceltoken = view::spawn::CancelToken {
            instance: vm.as_rust_instance(canceltoken)?,
        };
        Ok(canceltoken.payload().is_cancelled())
    }
}

#[derive(Debug)]
pub struct SpawnLaunch {
    pub body: HeapPtr,
    pub name: Option<String>,
    pub returns: RealizedTy,
    pub throws: RealizedTy,
    pub limits: LimitSet,
    pub cancel: Vec<CancellationSource>,
    pub root: bool,
}

pub fn plan_body(vm: &BexVm, plan: Value) -> Result<HeapPtr, VmInternalError> {
    let body = view::spawn::Plan {
        instance: &vm.as_instance(&plan)?,
    }
    .body();
    body.as_object_ptr()
        .ok_or_else(|| VmInternalError::TypeError {
            expected: ObjectType::Closure.into(),
            got: vm.type_of(&body),
        })
}

pub fn spawn_launch(vm: &BexVm, plan: Value) -> Result<SpawnLaunch, VmInternalError> {
    let body = plan_body(vm, plan)?;
    let instance = vm.as_instance(&plan)?;
    let [returns, throws] = instance.type_args() else {
        return Err(VmInternalError::InvalidArgumentCount {
            expected: 2,
            got: instance.type_args().len(),
        });
    };
    let plan = view::spawn::Plan {
        instance: &instance,
    };
    let limits = plan
        .semaphores(vm)
        .iter()
        .try_fold(LimitSet::new(), |limits, &limit| {
            Ok::<_, VmInternalError>(limits.with(&limit_inner(vm, limit)?))
        })?;
    let mut cancel = Vec::new();
    for &token in plan.cancel_tokens(vm).iter() {
        cancel.extend(cancel_token_members(vm, token).ok_or_else(|| {
            VmInternalError::TypeError {
                expected: ObjectType::RustInstance.into(),
                got: vm.type_of(&token),
            }
        })?);
    }
    Ok(SpawnLaunch {
        body,
        name: plan.name(vm).map(str::to_owned),
        returns: returns.clone(),
        throws: throws.clone(),
        limits,
        cancel,
        root: plan.root(),
    })
}

pub(super) fn limit_inner(vm: &BexVm, limit: Value) -> Result<Arc<LimitInner>, VmInternalError> {
    let instance = vm.as_rust_instance(&limit)?;
    Ok(Arc::clone(view::sync::Semaphore { instance }.payload()))
}

impl BamlNamespaceSpawn for PackageBamlImpl {}
