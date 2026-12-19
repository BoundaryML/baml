#![allow(unsafe_code)]

mod common;

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

use baml_type::{Name, TypeName};
use bex_engine::{
    BexEngine, BexExternalValue, CancellationToken, EngineError, FunctionCallContextBuilder,
};
use bex_external_types::{WireFunctionParamTy, WireHead, WireTy};
use bex_resource_types::{HostValueArc, HostValueKind};
use bridge_ctypes::{
    OwnedHostInvocation,
    baml_bridge::cffi::{BamlOutboundValue, BamlToHostCall, HostInvocation, baml_outbound_value},
};
use common::compile_for_engine;
use indexmap::IndexMap;
use prost::Message;
use sys_native::SysOpsExt;

#[ignore = "documents a compiler gap: generic-typed patterns don't substitute T at runtime"]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn smoke_generic_pattern_in_match_substitutes_t() {
    let source = r#"
        function pick<T>(v: unknown, fallback: T) -> T {
            if let x: T = v {
                x
            } else {
                fallback
            }
        }

        // Positive: v is int(42), T=int → pattern binds, returns 42.
        function smoke_match_hit() -> int {
            return pick<int>(42, -1);
        }

        // Negative: v is string, T=int → pattern misses, returns fallback -1.
        function smoke_match_miss() -> int {
            return pick<int>("nope", -1);
        }
    "#;
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let hit = engine
        .call_function(
            "smoke_match_hit",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    assert!(
        matches!(hit, Ok(BexExternalValue::Int(42))),
        "match arm `let x: T` with T=int and v=Int(42) should bind + return 42; got {hit:?}"
    );

    let miss = engine
        .call_function(
            "smoke_match_miss",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    assert!(
        matches!(miss, Ok(BexExternalValue::Int(-1))),
        "match arm `let x: T` with T=int and v=String should NOT match → fallback -1; got {miss:?}"
    );
}

enum FakeReturn {
    Ok(BexExternalValue),
    Err { class_name: String, message: String },
    Throw(BexExternalValue),
    BridgeFailure { message: String },
    NeverComplete,
}

type Behaviour = Arc<dyn Fn(Vec<BamlOutboundValue>) -> FakeReturn + Send + Sync>;

static BEHAVIOUR_TABLE: OnceLock<Mutex<HashMap<u64, Behaviour>>> = OnceLock::new();
static NEXT_KEY: AtomicU64 = AtomicU64::new(1);
static DISPATCH_REGISTERED: OnceLock<()> = OnceLock::new();
static PENDING_CALL_ID: OnceLock<Mutex<HashMap<u64, std::sync::mpsc::Sender<u32>>>> =
    OnceLock::new();

fn table() -> &'static Mutex<HashMap<u64, Behaviour>> {
    BEHAVIOUR_TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pending_call_ids() -> &'static Mutex<HashMap<u64, std::sync::mpsc::Sender<u32>>> {
    PENDING_CALL_ID.get_or_init(|| Mutex::new(HashMap::new()))
}

fn next_host_key() -> u64 {
    loop {
        let k = NEXT_KEY.fetch_add(1, Ordering::Relaxed);
        if k != 0 {
            return k;
        }
    }
}

fn ensure_dispatch_registered() {
    DISPATCH_REGISTERED.get_or_init(|| {
        sys_native::host_dispatch::set_dispatch_v2(global_dispatch_v2);
        sys_native::host_dispatch::set_cancel_fn(cancel_fake_dispatch);
    });
}

extern "C" fn cancel_fake_dispatch(call_id: u32) {
    sys_native::host_dispatch::finish_abi_execution(call_id);
}

extern "C" fn global_dispatch_v2(request: *const u8, length: usize) {
    let bytes = unsafe { std::slice::from_raw_parts(request, length) };
    let frame = OwnedHostInvocation(HostInvocation::decode(bytes).expect("valid host invocation"));
    global_dispatch(
        frame.0.host_value_key,
        frame.0.callback_id,
        frame.0.application_args.as_ptr(),
        frame.0.application_args.len(),
    );
}

extern "C" fn global_dispatch(host_value_key: u64, call_id: u32, args: *const u8, length: usize) {
    let bytes: Vec<u8> = if length == 0 || args.is_null() {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(args, length) }.to_vec()
    };

    let to_host_call = match BamlToHostCall::decode(bytes.as_slice()) {
        Ok(v) => v,
        Err(e) => {
            complete_with_test_error(call_id, "DecodeError", &format!("decode failure: {e}"));
            return;
        }
    };
    let items: Vec<BamlOutboundValue> = to_host_call
        .args
        .into_iter()
        .filter_map(|arg| arg.value)
        .collect();

    let behaviour = table().lock().unwrap().get(&host_value_key).cloned();
    let Some(behaviour) = behaviour else {
        complete_with_test_error(
            call_id,
            "KeyError",
            &format!("no registered behaviour for host_value_key {host_value_key}"),
        );
        return;
    };

    match behaviour(items) {
        FakeReturn::Ok(value) => {
            sys_native::host_dispatch::complete_with_value(call_id, value);
        }
        FakeReturn::Err {
            class_name,
            message,
        } => {
            complete_with_test_error(call_id, &class_name, &message);
        }
        FakeReturn::Throw(value) => {
            sys_native::host_dispatch::complete_with_outcome(
                call_id,
                sys_types::HostOutcome::Thrown(Box::new(value)),
            );
        }
        FakeReturn::BridgeFailure { message } => {
            sys_native::host_dispatch::complete_with_error(
                call_id,
                sys_types::OpError::new(
                    sys_types::SysOp::BamlHostCallHostValue,
                    sys_types::VmInternalError::BridgeFailure { message },
                ),
            );
        }
        FakeReturn::NeverComplete => {
            if let Some(slot) = PENDING_CALL_ID.get() {
                if let Some(tx) = slot.lock().unwrap().get(&host_value_key) {
                    let _ = tx.send(call_id);
                }
            }
        }
    }
}

fn complete_with_test_error(call_id: u32, class_name: &str, message: &str) {
    sys_native::host_dispatch::complete_with_outcome(
        call_id,
        sys_types::HostOutcome::Raised(Box::new(sys_types::HostException {
            message: message.to_string(),
            class_name: class_name.to_string(),
            language: "rust".to_string(),
            traceback: None,
            handle: HostValueArc::new(
                bex_resource_types::HostKey::new(next_host_key()).expect("nonzero"),
                HostValueKind::Opaque,
            ),
        })),
    );
}

fn callable(
    arc: &Arc<HostValueArc>,
    params: &[WireTy],
    ret: WireTy,
    throws: WireTy,
) -> BexExternalValue {
    BexExternalValue::HostCallable {
        handle: Arc::clone(arc),
        params: params
            .iter()
            .map(|ty| WireFunctionParamTy::required(None, ty.clone()))
            .collect(),
        ret: Box::new(ret),
        throws: Box::new(throws),
    }
}

fn interface(name: &str) -> WireTy {
    WireTy::static_interface(TypeName::from_dotted_path(name))
}

fn register_host_callable<F>(behaviour: F) -> Arc<HostValueArc>
where
    F: Fn(Vec<BamlOutboundValue>) -> FakeReturn + Send + Sync + 'static,
{
    ensure_dispatch_registered();
    let key = next_host_key();
    table().lock().unwrap().insert(key, Arc::new(behaviour));
    HostValueArc::new(
        bex_resource_types::HostKey::new(key).expect("nonzero"),
        HostValueKind::Callable,
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_returns_int_result() {
    let source = r#"
        function add_one(f: (int) -> int, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|items| {
        let n = match items.first().and_then(|v| v.value.as_ref()) {
            Some(baml_outbound_value::Value::IntValue(i)) => *i,
            other => {
                return FakeReturn::Err {
                    class_name: "TypeError".to_string(),
                    message: format!("expected int arg, got {other:?}"),
                };
            }
        };
        FakeReturn::Ok(BexExternalValue::Int(n + 1))
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "add_one",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
                BexExternalValue::Int(41),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("call_function should succeed");

    match result {
        BexExternalValue::Int(42) => {}
        other => panic!("expected Int(42), got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_handle_can_be_invoked_as_engine_entry_point() {
    let source = r#"
        function retain_callable(f: (int) -> int throws never) -> (int) -> int throws never {
            return f;
        }
    "#;
    let arc = register_host_callable(|items| {
        let n = match items.first().and_then(|v| v.value.as_ref()) {
            Some(baml_outbound_value::Value::IntValue(i)) => *i,
            other => {
                return FakeReturn::Err {
                    class_name: "TypeError".to_string(),
                    message: format!("expected int arg, got {other:?}"),
                };
            }
        };
        FakeReturn::Ok(BexExternalValue::Int(n + 1))
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("engine construction"),
    );

    let retained = engine
        .call_function(
            "retain_callable",
            vec![callable(&arc, &[WireTy::Int], WireTy::Int, WireTy::Never)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            false,
        )
        .await
        .expect("retaining the host callable should succeed");
    let BexExternalValue::Handle(handle) = retained else {
        panic!("retained callable should cross the boundary as a handle");
    };

    let result = engine
        .call_callable(
            handle,
            vec![BexExternalValue::Int(41)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("host callable handle should be invokable");
    assert_eq!(result, BexExternalValue::Int(42));
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_explicit_type_argument_wins_over_a_live_handles_type() {
    let source = r#"
        function make_adder(offset: int) -> (value: int) -> int throws never {
            return (x: int) -> int { offset + x }
        }
        function wrap<T>(x: T) -> T[] { [x] }
    "#;
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("engine construction"),
    );
    let returned = engine
        .call_function(
            "make_adder",
            vec![BexExternalValue::Int(10)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            false,
        )
        .await
        .expect("returning the closure should succeed");
    let BexExternalValue::Handle(_) = &returned else {
        panic!("returned closure should cross the boundary as a handle");
    };
    let closure_ty = WireTy::Function {
        params: Box::new([WireFunctionParamTy::required(None, WireTy::int())]),
        ret: Box::new(WireTy::int()),
        throws: Box::new(WireTy::Never),
    };
    let wide = WireTy::Union(Box::new([closure_ty, WireTy::Null]));
    let wrapped = engine
        .call_function(
            "wrap",
            vec![returned],
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_type_args(IndexMap::from([("T".to_string(), wide.clone())]))
                .build(),
            true,
        )
        .await
        .expect("the closure inhabits the wider explicit `T`");
    let BexExternalValue::Array {
        element_type,
        items,
    } = wrapped
    else {
        panic!("expected a list, got {wrapped:?}");
    };
    assert_eq!(items.len(), 1);
    assert_eq!(element_type, wide);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_callable_value_takes_no_type_arguments() {
    let source = r#"
        function make_adder(offset: int) -> (value: int) -> int throws never {
            return (x: int) -> int { offset + x }
        }
    "#;
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("engine construction"),
    );
    let returned = engine
        .call_function(
            "make_adder",
            vec![BexExternalValue::Int(10)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            false,
        )
        .await
        .expect("returning the closure should succeed");
    let BexExternalValue::Handle(handle) = returned else {
        panic!("returned closure should cross the boundary as a handle");
    };
    let err = engine
        .call_callable(
            handle,
            vec![BexExternalValue::Int(5)],
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_type_args(IndexMap::from([("T".to_string(), WireTy::int())]))
                .build(),
            true,
        )
        .await
        .expect_err("a type argument on a callable value is refused");
    let EngineError::TypeMismatch { message } = err else {
        panic!("expected a type mismatch, got {err:?}");
    };
    assert!(message.contains("takes no type arguments"), "{message}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn returned_closure_required_arguments_bind_by_position_not_source_name() {
    let source = r#"
        function make_adder(offset: int) -> (value: int) -> int throws never {
            return (x: int) -> int { offset + x }
        }
    "#;
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("engine construction"),
    );
    let returned = engine
        .call_function(
            "make_adder",
            vec![BexExternalValue::Int(10)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            false,
        )
        .await
        .expect("returning the closure should succeed");
    let BexExternalValue::Handle(handle) = returned else {
        panic!("returned closure should cross the boundary as a handle");
    };

    let result = engine
        .call_callable_named(
            handle,
            indexmap::IndexMap::from([("value".to_string(), BexExternalValue::Int(5))]),
            indexmap::IndexMap::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("declared and implementation parameter names may differ");
    assert_eq!(result, BexExternalValue::Int(15));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_arguments_preserve_closed_union_selected_arm_on_wire() {
    let source = r#"
        function round_trip(
            f: (int | string) -> int | string,
            value: int | string,
        ) -> int | string {
            f(value)
        }
    "#;
    let union_ty = WireTy::Union(Box::new([WireTy::Int, WireTy::String]));
    let arc = register_host_callable(|items| {
        let Some(baml_outbound_value::Value::UnionVariantValue(union)) =
            items.first().and_then(|value| value.value.as_ref())
        else {
            panic!("expected selected union envelope, got {:?}", items.first())
        };
        assert_eq!(union.value_option_name, "int");
        assert_eq!(union.selected_option_index, Some(0));
        assert!(matches!(
            union
                .value
                .as_deref()
                .and_then(|value| value.value.as_ref()),
            Some(baml_outbound_value::Value::IntValue(7))
        ));
        FakeReturn::Ok(BexExternalValue::String("seven".into()))
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );
    let result = engine
        .call_function(
            "round_trip",
            vec![
                callable(
                    &arc,
                    std::slice::from_ref(&union_ty),
                    union_ty.clone(),
                    WireTy::unknown(),
                ),
                BexExternalValue::Int(7),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("closed-union callback should succeed");
    let BexExternalValue::Union { value, metadata } = result else {
        panic!("expected selected union result")
    };
    assert_eq!(metadata.union_type, union_ty);
    assert_eq!(metadata.selected_option, WireTy::string());
    assert!(matches!(*value, BexExternalValue::String(ref text) if text.as_str() == "seven"));
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_argument_selects_implemented_interface_arm_on_wire() {
    let source = r#"
        interface Failure {}
        class ProviderFailure {
            message string
        }
        implement Failure for ProviderFailure {}

        function invoke(f: (Failure | string) -> string) -> string {
            f(ProviderFailure { message: "boom" })
        }
    "#;
    let arc = register_host_callable(|items| {
        let Some(baml_outbound_value::Value::UnionVariantValue(union)) =
            items.first().and_then(|value| value.value.as_ref())
        else {
            panic!("expected selected interface-union envelope, got {items:?}")
        };
        assert_eq!(union.selected_option_index, Some(0));
        assert!(matches!(
            union
                .value
                .as_deref()
                .and_then(|value| value.value.as_ref()),
            Some(baml_outbound_value::Value::ClassValue(class))
                if class.name == "user.ProviderFailure"
        ));
        FakeReturn::Ok(BexExternalValue::String("handled".into()))
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "invoke",
            vec![callable(
                &arc,
                &[WireTy::Union(Box::new([
                    interface("Failure"),
                    WireTy::String,
                ]))],
                WireTy::String,
                WireTy::Unknown,
            )],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("interface-union callback should succeed");

    assert!(matches!(
        result,
        BexExternalValue::String(ref value) if value.as_str() == "handled"
    ));
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_union_envelope_preserves_empty_container_arm_identity() {
    let source = r#"
        function round_trip(
            f: (int[] | string[]) -> int[] | string[],
            value: int[] | string[],
        ) -> int[] | string[] {
            f(value)
        }
    "#;
    let int_list = WireTy::List(Box::new(WireTy::int()));
    let string_list = WireTy::List(Box::new(WireTy::string()));
    let arc = register_host_callable(|items| {
        let Some(baml_outbound_value::Value::UnionVariantValue(union)) =
            items.first().and_then(|value| value.value.as_ref())
        else {
            panic!(
                "expected selected list-union envelope, got {:?}",
                items.first()
            )
        };
        assert_eq!(union.value_option_name, "int[]");
        let Some(baml_outbound_value::Value::ListValue(list)) = union
            .value
            .as_deref()
            .and_then(|value| value.value.as_ref())
        else {
            panic!("expected list payload")
        };
        assert!(list.items.is_empty());
        FakeReturn::Ok(BexExternalValue::Array {
            element_type: WireTy::string(),
            items: vec![],
        })
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );
    let result = engine
        .call_function(
            "round_trip",
            vec![
                callable(
                    &arc,
                    &[WireTy::Union(Box::new([
                        int_list.clone(),
                        string_list.clone(),
                    ]))],
                    WireTy::Union(Box::new([int_list.clone(), string_list.clone()])),
                    WireTy::Unknown,
                ),
                BexExternalValue::Array {
                    element_type: WireTy::int(),
                    items: vec![],
                },
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("empty selected container callback should succeed");
    let BexExternalValue::Union { value, metadata } = result else {
        panic!("expected selected union result")
    };
    assert_eq!(metadata.selected_option, string_list);
    assert!(matches!(*value, BexExternalValue::Array { ref items, .. } if items.is_empty()));
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_optional_union_is_omitted_or_sent_with_selected_arm() {
    let source = r#"
        function invoke(f: (value?: int | string) -> int) -> int[] {
            [f(), f(value = "supplied")]
        }
    "#;
    let call_count = Arc::new(AtomicU64::new(0));
    let arc = register_host_callable({
        let call_count = Arc::clone(&call_count);
        move |items| {
            let call = call_count.fetch_add(1, Ordering::SeqCst);
            match call {
                0 => assert!(items.is_empty(), "omitted optional must not be sent"),
                1 => {
                    let Some(baml_outbound_value::Value::UnionVariantValue(union)) =
                        items.first().and_then(|value| value.value.as_ref())
                    else {
                        panic!("expected supplied optional union envelope")
                    };
                    assert_eq!(union.value_option_name, "string");
                    assert!(matches!(
                        union
                            .value
                            .as_deref()
                            .and_then(|value| value.value.as_ref()),
                        Some(baml_outbound_value::Value::StringValue(value))
                            if value == "supplied"
                    ));
                }
                _ => panic!("callback invoked more than twice"),
            }
            FakeReturn::Ok(BexExternalValue::Int(
                i64::try_from(call).expect("test callback count fits in i64"),
            ))
        }
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );
    let result = engine
        .call_function(
            "invoke",
            vec![BexExternalValue::HostCallable {
                handle: Arc::clone(&arc),
                params: Box::new([WireFunctionParamTy::optional(
                    Some(Name::new("value")),
                    WireTy::Union(Box::new([WireTy::Int, WireTy::String])),
                )]),
                ret: Box::new(WireTy::int()),
                throws: Box::new(WireTy::unknown()),
            }],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("optional union callback should succeed");
    assert!(matches!(
        result,
        BexExternalValue::Array { ref items, .. }
            if matches!(items.as_slice(), [BexExternalValue::Int(0), BexExternalValue::Int(1)])
    ));
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_invoked_from_native_map_continuation() {
    let source = r#"
        function map_double(f: (int) -> int, xs: int[]) -> int[] {
            return xs.map(f);
        }
    "#;

    let arc = register_host_callable(|items| {
        let n = match items.first().and_then(|v| v.value.as_ref()) {
            Some(baml_outbound_value::Value::IntValue(i)) => *i,
            other => {
                return FakeReturn::Err {
                    class_name: "TypeError".to_string(),
                    message: format!("expected int arg, got {other:?}"),
                };
            }
        };
        FakeReturn::Ok(BexExternalValue::Int(n * 2))
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let xs = BexExternalValue::Array {
        element_type: baml_type::WireTy::int(),
        items: vec![
            BexExternalValue::Int(1),
            BexExternalValue::Int(2),
            BexExternalValue::Int(3),
        ],
    };
    let result = engine
        .call_function(
            "map_double",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
                xs,
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("call_function should succeed");

    match result {
        BexExternalValue::Array { items, .. } => {
            let got: Vec<i64> = items
                .iter()
                .map(|v| match v {
                    BexExternalValue::Int(i) => *i,
                    other => panic!("expected Int element, got {other:?}"),
                })
                .collect();
            assert_eq!(
                got,
                vec![2, 4, 6],
                "each element must be doubled by the host callable dispatched through map"
            );
        }
        other => panic!("expected Array result, got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_sysop_operand_layout_is_pinned() {
    let source = r#"
        function add_two(f: (int, int) -> int, a: int, b: int) -> int {
            return f(a, b);
        }
    "#;

    let arc = register_host_callable(|items| {
        assert_eq!(
            items.len(),
            2,
            "args[1] (args array) must decode to exactly the two user args; got {} items",
            items.len()
        );
        let decode_int = |v: &BamlOutboundValue| match v.value.as_ref() {
            Some(baml_outbound_value::Value::IntValue(i)) => *i,
            other => panic!("expected IntValue in args array, got {other:?}"),
        };
        let a = decode_int(&items[0]);
        let b = decode_int(&items[1]);
        assert_eq!(a, 7, "args[1][0] must be the first user arg (7), got {a}");
        assert_eq!(b, 8, "args[1][1] must be the second user arg (8), got {b}");
        FakeReturn::Ok(BexExternalValue::Int(a + b))
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "add_two",
            vec![
                callable(
                    &arc,
                    &[WireTy::int(), WireTy::int()],
                    WireTy::int(),
                    WireTy::unknown(),
                ),
                BexExternalValue::Int(7),
                BexExternalValue::Int(8),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("call_function should succeed");

    match result {
        BexExternalValue::Int(15) => {}
        other => panic!("expected Int(15), got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_int_returned_for_float_is_a_contract_violation() {
    let source = r#"
        class Size {
            width float
        }
        function measure(f: () -> float, g: () -> Size) -> float {
            return f() + g().width;
        }
    "#;

    let float = register_host_callable(|_items| FakeReturn::Ok(BexExternalValue::Float(1.0)));
    let size = register_host_callable(|_items| {
        FakeReturn::Ok(BexExternalValue::Instance {
            class_name: "Size".to_string(),
            type_args: vec![],
            fields: IndexMap::from([("width".to_string(), BexExternalValue::Int(612))]),
        })
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "measure",
            vec![
                callable(&float, &[], WireTy::Float, WireTy::Unknown),
                callable(&size, &[], WireTy::static_class("Size"), WireTy::unknown()),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Instance {
                class_name, fields, ..
            } => {
                assert_eq!(class_name, "baml.panics.HostContractViolation");
                match fields.get("message") {
                    Some(BexExternalValue::String(m)) => assert!(
                        m.contains("float") && m.contains("int"),
                        "message should describe the float/int mismatch, got {m:?}"
                    ),
                    other => panic!("expected a message field, got {other:?}"),
                }
            }
            other => panic!("expected Instance, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow(HostContractViolation), got {other:?}"),
    }
    drop((float, size));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_thrown_panic_stays_a_panic_whatever_the_callable_declares() {
    let source = r#"
        function run(f: () -> int throws never) -> int {
            return f();
        }
    "#;

    let exits = register_host_callable(|_items| {
        FakeReturn::Throw(BexExternalValue::Instance {
            class_name: "baml.panics.Exit".to_string(),
            type_args: vec![],
            fields: IndexMap::from([("code".to_string(), BexExternalValue::Int(3))]),
        })
    });
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "run",
            vec![callable(&exits, &[], WireTy::int(), WireTy::Never)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert!(
        matches!(result, Err(EngineError::Exit { code: 3 })),
        "a host-thrown Exit panic surfaces as the Exit, got {result:?}"
    );
    drop(exits);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_thrown_user_panic_bypasses_throws_never_while_user_error_triggers_contract_violation()
{
    let source = r#"
        class MyPanic {
            code: int,
            implements baml.panics.Panic {}
        }

        class MyError {
            code: int,
        }

        function run(f: () -> int throws never) -> int throws never {
            return f();
        }
    "#;

    let throws_user_panic = register_host_callable(|_items| {
        FakeReturn::Throw(BexExternalValue::Instance {
            class_name: "MyPanic".to_string(),
            type_args: vec![],
            fields: IndexMap::from([("code".to_string(), BexExternalValue::Int(99))]),
        })
    });
    let throws_user_error = register_host_callable(|_items| {
        FakeReturn::Throw(BexExternalValue::Instance {
            class_name: "MyError".to_string(),
            type_args: vec![],
            fields: IndexMap::from([("code".to_string(), BexExternalValue::Int(400))]),
        })
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let panic_res = engine
        .call_function(
            "run",
            vec![callable(
                &throws_user_panic,
                &[],
                WireTy::int(),
                WireTy::Never,
            )],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    match panic_res {
        Err(EngineError::UnhandledThrow {
            value, is_panic, ..
        }) => {
            assert!(
                is_panic,
                "user panic thrown from host callback must be a panic"
            );
            match value.as_ref() {
                BexExternalValue::Instance {
                    class_name, fields, ..
                } => {
                    assert_eq!(class_name, "user.MyPanic");
                    assert_eq!(fields.get("code"), Some(&BexExternalValue::Int(99)));
                }
                other => panic!("expected MyPanic instance, got {other:?}"),
            }
        }
        other => panic!("expected UnhandledThrow(MyPanic), got {other:?}"),
    }

    let err_res = engine
        .call_function(
            "run",
            vec![callable(
                &throws_user_error,
                &[],
                WireTy::int(),
                WireTy::Never,
            )],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    match err_res {
        Err(EngineError::UnhandledThrow {
            value, is_panic, ..
        }) => {
            assert!(is_panic, "HostContractViolation must be a panic");
            match value.as_ref() {
                BexExternalValue::Instance { class_name, .. } => {
                    assert_eq!(class_name, "baml.panics.HostContractViolation");
                }
                other => panic!("expected HostContractViolation, got {other:?}"),
            }
        }
        other => panic!("expected UnhandledThrow(HostContractViolation), got {other:?}"),
    }

    drop((throws_user_panic, throws_user_error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_wrong_return_type_panics_as_host_contract_violation() {
    let source = r#"
        function add_one(f: (int) -> int, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| {
        FakeReturn::Ok(BexExternalValue::String("not-an-int".to_string().into()))
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "add_one",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
                BexExternalValue::Int(41),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Instance {
                class_name, fields, ..
            } => {
                assert_eq!(
                    class_name, "baml.panics.HostContractViolation",
                    "expected baml.panics.HostContractViolation instance, got {class_name}"
                );
                match fields.get("message") {
                    Some(BexExternalValue::String(m)) => {
                        assert!(
                            m.contains("string") && m.contains("int"),
                            "message should describe the int/string mismatch, got {m:?}"
                        );
                    }
                    other => panic!("expected a non-empty message field, got {other:?}"),
                }
            }
            other => panic!("expected Instance, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow(HostContractViolation), got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_wrong_return_with_declared_throws_keeps_return_diagnostic() {
    let source = r#"
        class ParseError {
            detail string
        }
        function add_one(f: (int) -> int throws ParseError, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| {
        FakeReturn::Ok(BexExternalValue::String("not-an-int".to_string().into()))
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "add_one",
            vec![
                callable(
                    &arc,
                    &[WireTy::int()],
                    WireTy::int(),
                    WireTy::static_class("ParseError"),
                ),
                BexExternalValue::Int(41),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Instance {
                class_name, fields, ..
            } => {
                assert_eq!(
                    class_name, "baml.panics.HostContractViolation",
                    "expected baml.panics.HostContractViolation, got {class_name}"
                );
                match fields.get("message") {
                    Some(BexExternalValue::String(m)) => {
                        assert!(
                            m.contains("string") && m.contains("int"),
                            "expected the int/string return-type diagnostic, got {m:?} \
                             (this means the panic was re-validated against `ParseError` \
                             and the original message was overwritten)"
                        );
                        assert!(
                            !m.contains("ParseError"),
                            "diagnostic should not mention the throws contract, got {m:?}"
                        );
                    }
                    other => panic!("expected a non-empty message field, got {other:?}"),
                }
            }
            other => panic!("expected Instance, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow(HostContractViolation), got {other:?}"),
    }
    drop(arc);
}

fn assert_host_callable_throw(result: &Result<BexExternalValue, EngineError>) {
    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Instance {
                class_name, fields, ..
            } => {
                assert_eq!(
                    class_name, "baml.errors.HostCallable",
                    "expected baml.errors.HostCallable instance, got {class_name}"
                );
                assert!(
                    matches!(
                        fields.get("message"),
                        Some(BexExternalValue::String(m)) if !m.is_empty()
                    ),
                    "expected a non-empty message field, got {:?}",
                    fields.get("message")
                );
                assert!(
                    matches!(
                        fields.get("_handle"),
                        Some(BexExternalValue::HostValue(host)) if host.kind == HostValueKind::Opaque
                    ),
                    "expected the opaque host value, got {:?}",
                    fields.get("_handle")
                );
            }
            other => panic!("expected Instance, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow(HostCallable), got {other:?}"),
    }
}

fn assert_host_contract_violation_panic(result: &Result<BexExternalValue, EngineError>) {
    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Instance {
                class_name, fields, ..
            } => {
                assert_eq!(
                    class_name, "baml.panics.HostContractViolation",
                    "expected baml.panics.HostContractViolation instance, got {class_name}"
                );
                assert!(
                    matches!(
                        fields.get("message"),
                        Some(BexExternalValue::String(m)) if !m.is_empty()
                    ),
                    "expected a non-empty message field, got {:?}",
                    fields.get("message")
                );
            }
            other => panic!("expected Instance, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow(HostContractViolation), got {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_wrong_class_field_type_panics_as_host_contract_violation() {
    let source = r#"
        class Point {
            x int
            y int
        }
        function make_point(f: () -> Point) -> Point {
            return f();
        }
    "#;

    let arc = register_host_callable(|_items| {
        let mut fields = IndexMap::new();
        fields.insert(
            "x".to_string(),
            BexExternalValue::String("oops".to_string().into()),
        );
        fields.insert("y".to_string(), BexExternalValue::Int(2));
        FakeReturn::Ok(BexExternalValue::Instance {
            class_name: "Point".to_string(),
            type_args: vec![],
            fields,
        })
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "make_point",
            vec![callable(
                &arc,
                &[],
                WireTy::static_class("Point"),
                WireTy::unknown(),
            )],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_host_contract_violation_panic(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_wrong_generic_class_field_type_panics_as_host_contract_violation() {
    let source = r#"
        class Box<T> {
            value T
        }
        function make_box(f: () -> Box<int>) -> Box<int> {
            return f();
        }
    "#;

    let arc = register_host_callable(|_items| {
        let mut fields = IndexMap::new();
        fields.insert(
            "value".to_string(),
            BexExternalValue::String("oops".to_string().into()),
        );
        FakeReturn::Ok(BexExternalValue::Instance {
            class_name: "Box".to_string(),
            type_args: vec![WireTy::int()],
            fields,
        })
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "make_box",
            vec![callable(
                &arc,
                &[],
                WireTy::Class(
                    WireHead::Static(TypeName::from_dotted_path("Box")),
                    Box::new([WireTy::int()]),
                ),
                WireTy::unknown(),
            )],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_host_contract_violation_panic(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_bridge_failure_surfaces_as_internal_error() {
    let source = r#"
        function call_cb(f: (int) -> int, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::BridgeFailure {
        message: "synthetic wire-protocol fault".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_cb",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(
            EngineError::VmInternalError(sys_types::VmInternalError::BridgeFailure { message })
            | EngineError::TracedVmInternalError {
                source: sys_types::VmInternalError::BridgeFailure { message },
                ..
            },
        ) => {
            assert!(
                message.contains("synthetic wire-protocol fault"),
                "expected the bridge-supplied diagnostic to round-trip onto the internal \
                 error, got {message:?}"
            );
        }
        other => panic!(
            "expected EngineError::VmInternalError / TracedVmInternalError carrying \
             BridgeFailure; got {other:?}"
        ),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_off_contract_throw_panics_as_host_contract_violation() {
    let source = r#"
        class ParseError {
            detail string
        }
        function call_typed(f: (int) -> int throws ParseError, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "RuntimeError".to_string(),
        message: "boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_typed",
            vec![
                callable(
                    &arc,
                    &[WireTy::int()],
                    WireTy::int(),
                    WireTy::static_class("ParseError"),
                ),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_host_contract_violation_panic(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_throw_implementing_interface_contract_is_on_contract() {
    let source = r#"
        interface Failure {
            function kind(self) -> string throws never
        }
        implement Failure for baml.errors.HostCallable {
            function kind(self) -> string throws never { "host" }
        }
        function call_typed(f: (int) -> int throws Failure, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "RuntimeError".to_string(),
        message: "boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_typed",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), interface("Failure")),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_host_callable_throw(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unhandled_throw_selects_implemented_interface_arm_in_throws_union() {
    let source = r#"
        interface Failure {
            function kind(self) -> string throws never
        }
        implement Failure for baml.errors.HostCallable {
            function kind(self) -> string throws never { "host" }
        }
        function call_typed(
            f: (int) -> int throws Failure,
            x: int,
        ) -> int throws Failure | baml.errors.UnknownError {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "RuntimeError".to_string(),
        message: "boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_typed",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), interface("Failure")),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(EngineError::UnhandledThrow { value, .. }) => match value.as_ref() {
            BexExternalValue::Union { value, metadata } => {
                assert!(
                    matches!(
                        &metadata.selected_option,
                        WireTy::Interface(WireHead::Static(name), _, _) if name.to_string() == "user.Failure"
                    ),
                    "expected the Failure interface arm, got {:?}",
                    metadata.selected_option,
                );
                assert!(
                    matches!(
                        value.as_ref(),
                        BexExternalValue::Instance { class_name, .. }
                            if class_name == "baml.errors.HostCallable"
                    ),
                    "expected the concrete HostCallable throw, got {value:?}",
                );
            }
            other => panic!("expected union-wrapped HostCallable throw, got {other:?}"),
        },
        other => panic!("expected UnhandledThrow, got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn root_return_selects_implemented_interface_arm_in_union() {
    let source = r#"
        interface Failure {}
        class ProviderFailure {
            message string
        }
        implement Failure for ProviderFailure {}

        function provider_failure() -> Failure | string {
            ProviderFailure { message: "boom" }
        }
    "#;
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "provider_failure",
            vec![],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("interface-union return should succeed");

    let BexExternalValue::Union { value, metadata } = result else {
        panic!("expected selected interface-union return")
    };
    assert!(matches!(
        &metadata.selected_option,
        WireTy::Interface(WireHead::Static(name), _, _) if name.to_string() == "user.Failure"
    ));
    assert!(matches!(
        value.as_ref(),
        BexExternalValue::Instance { class_name, .. }
            if class_name == "user.ProviderFailure"
    ));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_undeclared_callback_accepts_native_throw_as_opaque() {
    let source = r#"
        function call_untyped(f: (int) -> int, x: int) -> int {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "ValueError".to_string(),
        message: "native exception from host".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_untyped",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_host_callable_throw(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_throw_caught_in_baml() {
    let source = r#"
        function call_and_catch(
            f: (int) -> string throws baml.errors.HostCallable,
            x: int,
        ) -> string {
            f(x) catch (e) {
                _ => "caught:" + e.class_name
            }
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "RuntimeError".to_string(),
        message: "boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_and_catch",
            vec![
                callable(
                    &arc,
                    &[WireTy::int()],
                    WireTy::string(),
                    WireTy::Class(
                        WireHead::Static(TypeName::from_dotted_path("baml.errors.HostCallable")),
                        Box::new([]),
                    ),
                ),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match &result {
        Ok(BexExternalValue::String(s)) => {
            assert_eq!(
                &**s, "caught:RuntimeError",
                "the in-BAML catch should run with e.class_name = the host class"
            );
        }
        other => panic!("expected the catch's recovery string, got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_throw_normalized_as_unknown_error_preserves_context() {
    let source = r#"
        function invoke_host(
            f: (int) -> string throws baml.errors.HostCallable,
            x: int,
        ) -> string {
            f(x)
        }

        function normalize_host_throw(
            f: (int) -> string throws baml.errors.HostCallable,
            x: int,
        ) -> string throws baml.errors.UnknownError {
            invoke_host(f, x) catch_all (error) {
                _ => throw baml.errors.UnknownError.with_message<never>(
                    error,
                    "host callback failed",
                ),
            }
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "RuntimeError".to_string(),
        message: "boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "normalize_host_throw",
            vec![
                callable(
                    &arc,
                    &[WireTy::int()],
                    WireTy::string(),
                    WireTy::Class(
                        WireHead::Static(TypeName::from_dotted_path("baml.errors.HostCallable")),
                        Box::new([]),
                    ),
                ),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    match result {
        Err(EngineError::UnhandledThrow { value, trace, .. }) => {
            let BexExternalValue::Instance {
                class_name, fields, ..
            } = value.as_ref()
            else {
                panic!("expected UnknownError instance, got {value:?}");
            };
            assert_eq!(class_name, "baml.errors.UnknownError");
            assert!(matches!(
                fields.get("data"),
                Some(BexExternalValue::Instance { class_name, .. })
                    if class_name == "baml.errors.HostCallable"
            ));
            assert!(matches!(
                fields.get("message"),
                Some(BexExternalValue::Array { items, .. })
                    if matches!(items.as_slice(), [BexExternalValue::String(message)] if &**message == "host callback failed")
            ));
            assert!(
                trace
                    .iter()
                    .any(|frame| frame.function_name.ends_with("invoke_host")),
                "expected the original host-call frame in {trace:?}"
            );
        }
        other => panic!("expected UnhandledThrow(UnknownError), got {other:?}"),
    }
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_cancel_evicts_in_flight_entry() {
    let source = r#"
        function add_one(f: (int) -> int, x: int) -> int {
            return f(x);
        }
    "#;

    let (tx, rx) = std::sync::mpsc::channel::<u32>();

    let arc = register_host_callable(|_items| FakeReturn::NeverComplete);
    pending_call_ids().lock().unwrap().insert(arc.key.get(), tx);

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let cancel = CancellationToken::new();
    let ctx = FunctionCallContextBuilder::new(sys_types::CallId::next())
        .with_cancel_token(cancel.clone())
        .build();

    let engine_for_call = Arc::clone(&engine);
    let arc_for_call = Arc::clone(&arc);
    let call = tokio::spawn(async move {
        engine_for_call
            .call_function(
                "add_one",
                vec![
                    callable(&arc_for_call, &[WireTy::Int], WireTy::Int, WireTy::Unknown),
                    BexExternalValue::Int(41),
                ],
                ctx,
                true,
            )
            .await
    });

    let call_id = tokio::task::spawn_blocking(move || {
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("host dispatch should fire within 10s")
    })
    .await
    .expect("join spawn_blocking");

    cancel.cancel();
    let result = call.await.expect("join call task");
    assert!(
        matches!(result, Err(EngineError::UnhandledThrow { .. })),
        "cancelled call should surface as an UnhandledThrow, got {result:?}"
    );

    assert!(
        sys_native::host_dispatch::take(call_id).is_none(),
        "cancel must evict the in-flight entry (no leak); call_id {call_id}"
    );

    pending_call_ids().lock().unwrap().remove(&arc.key.get());
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_wrong_enum_identity_panics_as_host_contract_violation() {
    let source = r#"
        enum Color {
            Red
            Green
        }
        enum Status {
            Ok
            Bad
        }
        function pick_color(f: () -> Color) -> Color {
            return f();
        }
    "#;

    let arc =
        register_host_callable(|_items| FakeReturn::Ok(BexExternalValue::variant("Status", "Ok")));

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "pick_color",
            vec![callable(
                &arc,
                &[],
                WireTy::Enum(WireHead::Static(TypeName::from_dotted_path("Color"))),
                WireTy::unknown(),
            )],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert_host_contract_violation_panic(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_returning_a_callable_can_be_invoked() {
    let source = r#"
        function call_returns_callable(f: (int) -> (() -> int throws never), x: int) -> int {
            return f(x)();
        }
    "#;

    let returned = register_host_callable(|_items| FakeReturn::Ok(BexExternalValue::Int(99)));
    let returned_for_cb = Arc::clone(&returned);
    let arc = register_host_callable(move |_items| {
        FakeReturn::Ok(callable(&returned_for_cb, &[], WireTy::Int, WireTy::Never))
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "call_returns_callable",
            vec![
                callable(
                    &arc,
                    &[WireTy::int()],
                    WireTy::Function {
                        params: Box::new([]),
                        ret: Box::new(WireTy::int()),
                        throws: Box::new(WireTy::Never),
                    },
                    WireTy::unknown(),
                ),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert!(
        matches!(result, Ok(BexExternalValue::Int(99))),
        "returned host callable should remain callable, got {result:?}"
    );
    drop(arc);
    drop(returned);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_call_ret_ty_survives_gc_during_await() {
    let source = r#"
        function add_one(f: (int) -> int, x: int) -> int {
            return f(x);
        }
    "#;

    let (tx, rx) = std::sync::mpsc::channel::<u32>();

    let arc = register_host_callable(|_items| FakeReturn::NeverComplete);
    pending_call_ids().lock().unwrap().insert(arc.key.get(), tx);

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let engine_for_call = Arc::clone(&engine);
    let arc_for_call = Arc::clone(&arc);
    let call = tokio::spawn(async move {
        engine_for_call
            .call_function(
                "add_one",
                vec![
                    callable(&arc_for_call, &[WireTy::Int], WireTy::Int, WireTy::Unknown),
                    BexExternalValue::Int(41),
                ],
                FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                true,
            )
            .await
    });

    let call_id = tokio::task::spawn_blocking(move || {
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("host dispatch should fire within 10s")
    })
    .await
    .expect("join spawn_blocking");

    engine.collect_garbage().await;

    sys_native::host_dispatch::complete_with_value(
        call_id,
        BexExternalValue::String("not-an-int".to_string().into()),
    );

    let result = call.await.expect("join call task");
    assert_host_contract_violation_panic(&result);

    pending_call_ids().lock().unwrap().remove(&arc.key.get());
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_throw_in_spawn_settles_child_does_not_hang() {
    let source = r#"
        function spawn_and_await(f: (int) -> int, x: int) -> int {
            let fut = spawn { f(x) };
            await fut
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "ValueError".to_string(),
        message: "boom from host".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let call = engine.call_function(
        "spawn_and_await",
        vec![
            callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
            BexExternalValue::Int(1),
        ],
        FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
        true,
    );

    let result = tokio::time::timeout(std::time::Duration::from_secs(10), call)
        .await
        .expect("spawn + throwing host callable hung — child future never settled");

    assert_host_callable_throw(&result);
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn host_callable_with_generic_return_is_rejected() {
    let source = r#"
        function apply_generic<T>(f: (T) -> T, x: T) -> T {
            return f(x);
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::Ok(BexExternalValue::Int(1)));

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "apply_generic",
            vec![
                callable(&arc, &[WireTy::int()], WireTy::int(), WireTy::unknown()),
                BexExternalValue::Int(1),
            ],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;

    assert!(
        matches!(result, Err(EngineError::TypeMismatch { .. })),
        "a generic-return host callable must be rejected at bind, got {result:?}"
    );
    drop(arc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn spawned_awaiter_of_internal_error_future_does_not_wedge() {
    let source = r#"
        function main(boom: () -> string) -> string {
            // `f` yields (so its awaiter parks) then hits an uncatchable
            // host-bridge internal error.
            let f = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
                boom()
            };
            // `g` is a SPAWN that awaits `f`: its `r?`-propagated engine error
            // is what used to leak. Nesting under a spawn is essential — a plain
            // root `await` surfaces the error fine.
            let g = spawn { await f };
            await g
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::BridgeFailure {
        message: "boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let call = engine.call_function(
        "main",
        vec![callable(&arc, &[], WireTy::string(), WireTy::unknown())],
        FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
        true,
    );
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), call).await;

    let result =
        outcome.expect("engine wedged: call_function never resolved (the spawn-leak regressed)");
    assert!(
        matches!(
            result,
            Err(
                EngineError::VmInternalError(sys_types::VmInternalError::BridgeFailure { .. })
                    | EngineError::TracedVmInternalError {
                        source: sys_types::VmInternalError::BridgeFailure { .. },
                        ..
                    }
            )
        ),
        "expected the `BridgeFailure` internal error to surface after the fix, got {result:?}"
    );
    drop(arc);
}

#[tokio::test]
async fn spawn_in_map_closure_with_erroring_child_does_not_wedge() {
    let source = r#"
        function main(boom: () -> string) -> string {
            let parent = spawn {
                let tok = baml.spawn.CancelToken.new();
                let items = [1, 2, 3];
                let futures = items.map((n: int) -> baml.future.Future<string, never> {
                    spawn with tok {
                        if (n == 2) {
                            // parks the awaiter first, then faults the bridge
                            baml.sys.sleep(baml.time.Duration.from_milliseconds(50n)) catch_all (e) {
                                _ => null
                            };
                            boom() catch_all (e) {
                                _ => "boom-absorbed"
                            }
                        } else {
                            baml.sys.sleep(baml.time.Duration.from_milliseconds(150n)) catch_all (e) {
                                _ => null
                            };
                            "guard-" + n.to_string()
                        }
                    }
                });
                let all = (await baml.future.all(futures)) catch_all (e) {
                    _ => ["all-failed"]
                };
                tok.cancel();
                all.join(",")
            };
            await parent
        }
    "#;

    let arc = register_host_callable(|_items| FakeReturn::BridgeFailure {
        message: "guard boom".to_string(),
    });

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let call = engine.call_function(
        "main",
        vec![callable(&arc, &[], WireTy::string(), WireTy::unknown())],
        FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
        true,
    );
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), call).await;

    let _result = outcome.expect(
        "engine wedged: spawn-in-map guard topology never resolved (the spawn-leak regressed)",
    );
}

#[tokio::test]
async fn shutdown_deadline_abandons_leaked_spawn_and_reports_origin() {
    let source = r#"
        function main() -> string {
            let _leak = spawn {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n)) catch_all (e) {
                    _ => null
                };
                "never observed"
            };
            "done"
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let result = engine
        .call_function(
            "main",
            Vec::new(),
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
        .expect("main should return");
    assert_eq!(result, BexExternalValue::String("done".into()));

    let started = std::time::Instant::now();
    let leaks: Arc<std::sync::Mutex<Vec<bex_engine::LeakedFuture>>> = Arc::default();
    let leaks_out = Arc::clone(&leaks);
    let shutdown = engine.shutdown_with_deadline(
        Some(std::time::Duration::from_millis(500)),
        |_count| {},
        move |observed| {
            leaks_out
                .lock()
                .expect("leak sink lock")
                .extend(observed.iter().cloned());
        },
    );
    tokio::time::timeout(std::time::Duration::from_secs(20), shutdown)
        .await
        .expect("shutdown wedged: the deadline did not bound the leaked-spawn wait");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "shutdown took {:?}",
        started.elapsed()
    );

    let leaks = leaks.lock().expect("leak sink lock");
    assert_eq!(leaks.len(), 1, "expected exactly one leaked future");
    assert_eq!(
        leaks[0].origin.as_ref(),
        "user.main",
        "leak should be attributed to the spawning function"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_deadline_abandons_a_call_whose_cleanup_outlasts_it() {
    let source = r#"
        function slow_cleanup() -> int {
            defer {
                baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
            }
            baml.sys.sleep(baml.time.Duration.from_milliseconds(60000n));
            0
        }
    "#;

    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );

    let call_engine = Arc::clone(&engine);
    let call = tokio::spawn(async move {
        call_engine
            .call_function(
                "slow_cleanup",
                Vec::new(),
                FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
                true,
            )
            .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(!call.is_finished(), "the call should still be running");

    let started = std::time::Instant::now();
    let shutdown = engine.shutdown_with_deadline(
        Some(std::time::Duration::from_millis(300)),
        |_count| {},
        |_leaks| {},
    );
    tokio::time::timeout(std::time::Duration::from_secs(30), shutdown)
        .await
        .expect("shutdown wedged: the deadline did not bound the in-flight call");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(15),
        "shutdown took {:?}",
        started.elapsed()
    );
    assert!(
        !call.is_finished(),
        "the call's cleanup should still be running"
    );
    call.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_never_host_callback_rejects_native_throw() {
    let source = r#"
        function invoke(f: () -> int throws never) -> int throws never {
            f()
        }
    "#;
    let arc = register_host_callable(|_items| FakeReturn::Err {
        class_name: "ValueError".to_string(),
        message: "unexpected native exception".to_string(),
    });
    let engine = Arc::new(
        BexEngine::new(
            compile_for_engine(source),
            Arc::new(sys_native::SysOps::native()),
            Vec::new(),
        )
        .expect("Failed to create engine"),
    );
    let result = engine
        .call_function(
            "invoke",
            vec![callable(&arc, &[], WireTy::int(), WireTy::Never)],
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await;
    assert_host_contract_violation_panic(&result);
}
