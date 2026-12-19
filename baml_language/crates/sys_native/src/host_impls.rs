use std::sync::Arc;

use bex_heap::BexHeap;
use bridge_ctypes::CffiHandleTableOptions;
use prost::Message as _;
use sys_ops::io::{self, BexExternalValue, CallId, SysOpContext, SysOpOutput};
use sys_types::{CompletionHandle, OpError, SapTy as RuntimeTy, SysOp, VmInternalError};

use crate::{NativeSysOps, host_dispatch};

impl io::IoNamespaceHost for NativeSysOps {
    fn _call_host_value(
        &self,
        _heap: &Arc<BexHeap>,
        origin_call_id: CallId,
        handle: BexExternalValue,
        args: Vec<BexExternalValue>,
        _type_arg_0: RuntimeTy,
        _type_arg_1: RuntimeTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<BexExternalValue> {
        let host_arc = match handle {
            BexExternalValue::HostValue(arc)
                if arc.kind == bex_external_types::HostValueKind::Callable =>
            {
                arc
            }
            BexExternalValue::HostValue(arc) => {
                return SysOpOutput::err(VmInternalError::BridgeFailure {
                    message: format!(
                        "expected a host callable, got a HostValue of kind {:?}",
                        arc.kind,
                    ),
                });
            }
            other => {
                return SysOpOutput::err(VmInternalError::BridgeFailure {
                    message: format!("expected HostValue, got {other:?}"),
                });
            }
        };

        let options = CffiHandleTableOptions::for_wire();
        let mut pack = args.into_iter();
        let positional = match pack.next() {
            Some(BexExternalValue::Array { items, .. }) => items,
            other => {
                return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                    message: format!(
                        "host-call args pack[0] must be the positional array, got {other:?}"
                    ),
                });
            }
        };
        let optional = match pack.next() {
            Some(BexExternalValue::Map { entries, .. }) => entries,
            other => {
                return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                    message: format!(
                        "host-call args pack[1] must be the optional map, got {other:?}"
                    ),
                });
            }
        };
        let mut encoded_args = bridge_ctypes::OwnedHostArguments(Some(
            match bridge_ctypes::build_to_host_call(&positional, &optional, &options) {
                Ok(to_host_call) => to_host_call,
                Err(e) => {
                    return SysOpOutput::err(sys_types::VmInternalError::BridgeFailure {
                        message: format!("failed to encode host-call arguments: {e}"),
                    });
                }
            },
        ));
        let encoded = encoded_args.0.as_ref().unwrap().encode_to_vec();

        let call_id = host_dispatch::next_call_id();
        let Some(capture) = ctx.spawner.capture_invocation() else {
            return SysOpOutput::err(VmInternalError::BridgeFailure {
                message: "host dispatch requires an effective invocation frame".into(),
            });
        };
        let mut frame = bridge_ctypes::OwnedHostInvocation(
            match bridge_ctypes::build_host_invocation(
                Arc::clone(&capture),
                host_arc.key,
                call_id,
                encoded,
            ) {
                Ok(envelope) => envelope,
                Err(error) => {
                    return SysOpOutput::err(VmInternalError::BridgeFailure {
                        message: error.to_string(),
                    });
                }
            },
        );
        let envelope = frame.0.encode_to_vec();
        let (result, completion) = CompletionHandle::pending(SysOp::BamlHostCallHostValue);

        let guard = if host_dispatch::insert_with_capture(
            call_id,
            origin_call_id,
            completion,
            Box::new((ctx.clone(), host_arc, positional, optional)),
            Some(capture),
        ) {
            let guard = host_dispatch::InflightGuard::new(call_id);

            host_dispatch::retain_abi_execution(call_id);
            if !host_dispatch::fire_dispatch_v2(&envelope) {
                host_dispatch::complete_with_error(
                    call_id,
                    OpError::new(
                        SysOp::BamlHostCallHostValue,
                        sys_types::VmInternalError::BridgeFailure {
                            message: "no host bridge registered for host-value dispatch"
                                .to_string(),
                        },
                    ),
                );
            } else {
                frame.handoff();
                encoded_args.0 = None;
            }
            Some(guard)
        } else {
            None
        };

        SysOpOutput::async_op_with_throw(async move {
            let _guard = guard;
            Ok(result.await?)
        })
    }
}

#[cfg(test)]
mod tests {
    use sys_ops::io::{BexExternalValue, CallId, IoNamespaceHost as _, SysOpContext, SysOpOutput};
    use sys_types::{OpError, SapTy as RuntimeTy, SysOp, SysOpResult, VmBamlError, VmRustFnError};

    use super::*;
    use crate::host_dispatch;

    fn make_heap() -> Arc<BexHeap> {
        BexHeap::new(vec![])
    }

    fn int_ty() -> RuntimeTy {
        RuntimeTy::Int
    }

    #[tokio::test]
    async fn wrong_type_returns_type_error() {
        let ops = NativeSysOps::default();
        let heap = make_heap();
        let ctx = SysOpContext::empty();
        let output = ops._call_host_value(
            &heap,
            CallId::next(),
            BexExternalValue::String("not a host value".to_string().into()),
            vec![],
            int_ty(),
            RuntimeTy::unknown(),
            &ctx,
        );
        let result = match output {
            SysOpOutput::Ready(r) => r,
            SysOpOutput::Async(fut) => fut.await.map_err(|body| match body.payload {
                sys_types::OpErrorPayload::Vm(kind) => kind,
                sys_types::OpErrorPayload::Engine(_) | sys_types::OpErrorPayload::Host(_) => {
                    panic!("expected a Vm payload, got a thrown value")
                }
            }),
        };
        let err = result.expect_err("expected type error");
        assert!(
            matches!(
                err,
                VmRustFnError::InternalError(VmInternalError::BridgeFailure { .. })
            ),
            "expected BridgeFailure, got {err:?}"
        );
    }

    #[tokio::test]
    async fn completion_table_success_round_trip() {
        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = host_dispatch::next_call_id();
        assert!(
            host_dispatch::insert(call_id, completion),
            "fresh id must insert cleanly"
        );

        host_dispatch::complete_with_value(call_id, BexExternalValue::Int(42));

        let value = match result {
            SysOpResult::Async(fut) => fut.await.expect("expected Ok"),
            SysOpResult::Ready(Ok(v)) => v,
            SysOpResult::Ready(Err(e)) => panic!("unexpected error: {e}"),
        };
        assert!(
            matches!(
                value,
                sys_types::OpValue::External(BexExternalValue::Int(42))
            ),
            "unexpected value: {value:?}"
        );
    }

    #[tokio::test]
    async fn completion_table_host_callable_error_round_trip() {
        let (result, completion) = SysOpResult::pending(SysOp::BamlHostCallHostValue);
        let call_id = host_dispatch::next_call_id();
        assert!(
            host_dispatch::insert(call_id, completion),
            "fresh id must insert cleanly"
        );

        host_dispatch::complete_with_error(
            call_id,
            OpError::new(
                SysOp::BamlHostCallHostValue,
                VmBamlError::HostCallable {
                    class_name: "RuntimeError".to_string(),
                    message: "host raised".to_string(),
                    traceback: Some("at line 1".to_string()),
                    language: Some("python".to_string()),
                    handle: bex_resource_types::HostValueArc::new(
                        bex_resource_types::HostKey::new(42).expect("nonzero"),
                        bex_resource_types::HostValueKind::Opaque,
                    ),
                },
            ),
        );

        let err = match result {
            SysOpResult::Async(fut) => fut.await.expect_err("expected error"),
            SysOpResult::Ready(Err(e)) => e,
            SysOpResult::Ready(Ok(_)) => panic!("expected error"),
        };
        match &err.payload {
            sys_types::OpErrorPayload::Vm(VmRustFnError::BamlError(
                VmBamlError::HostCallable {
                    class_name,
                    language,
                    ..
                },
            )) => {
                assert_eq!(class_name, "RuntimeError");
                assert_eq!(language.as_deref(), Some("python"));
            }
            other => panic!("expected HostCallable, got {other:?}"),
        }
    }

    #[test]
    fn completion_table_unknown_id_does_not_panic() {
        host_dispatch::complete_with_value(u32::MAX - 2, BexExternalValue::Null);
        host_dispatch::complete_with_error(
            u32::MAX - 3,
            OpError::new(
                SysOp::BamlHostCallHostValue,
                VmBamlError::Io {
                    message: "unknown id".to_string(),
                },
            ),
        );
    }
}
