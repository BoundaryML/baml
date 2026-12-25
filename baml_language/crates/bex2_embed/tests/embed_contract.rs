//! Conformance test suite pinning the `bex2_embed` zero-Rust-frame contract,
//! unified `sysops` model, and `ExportTable` v3 `describe` reader.

#![allow(unsafe_code)]
#![cfg_attr(
    not(all(unix, any(target_arch = "aarch64", target_arch = "x86_64"))),
    allow(dead_code, unused_imports)
)]

use std::{
    ffi::c_void,
    ptr,
    sync::{Arc, Condvar, Mutex},
    thread,
    time::Duration,
};

use bex2_embed::{
    call::{BootSlots, Engine, ProgramTables, RootCall, RootCallEnd, TrampolineFn},
    describe::{DescribeError, describe_export_table},
    exports::{EXPORT_TABLE_VERSION, ExportTable, ExportedFunc, ExportedParam},
    heap::{OSWorker, RealizedTy, Value, Worker},
    hostfn::{AsyncStart, OpPoll, OpState, OpWaker, alloc_async_closure, closure_capture},
    inline::DEFAULT_GUEST_STACK_BYTES,
    sysops::{
        ClockMode, DelegatedMode, EnvMode, HostSysops, OpId, OsHost, SysopHost, SysopKind,
        SysopPolicy, SysopPolicyTable, SysopProfile, SysopStatus, complete_sysop,
    },
    version::{CONTRACT_VERSION, runtime_contract_version},
};
use bex2_heap_types::{AbiFn, AbiPtr};

static SYSOPS_LOCK: Mutex<()> = Mutex::new(());

fn empty_tables() -> ProgramTables {
    ProgramTables {
        stack_maps: ptr::null(),
        unwind_table: ptr::null(),
        init: None,
        global_count: 0,
        sysops: HostSysops::default(),
    }
}

#[test]
fn contract_version_and_sysops_profiles() {
    assert_eq!(runtime_contract_version(), CONTRACT_VERSION);
    assert_eq!(CONTRACT_VERSION, (1, 0));

    let native = SysopPolicyTable::from_profile(SysopProfile::NativeFull);
    for kind in SysopKind::ALL {
        assert_eq!(native.get(kind), SysopPolicy::Native);
        assert!(native.is_allowed(kind));
    }

    let wasm = SysopPolicyTable::from_profile(SysopProfile::WasmSandboxed);
    assert_eq!(wasm.get(SysopKind::Http), SysopPolicy::HostDelegated);
    assert_eq!(wasm.get(SysopKind::Net), SysopPolicy::Denied);
    assert_eq!(wasm.get(SysopKind::Process), SysopPolicy::Denied);
    assert!(!wasm.is_allowed(SysopKind::Process));

    let custom = SysopPolicyTable::from_profile(SysopProfile::PureCompute)
        .with(SysopKind::Http, SysopPolicy::HostDelegated);
    assert!(custom.is_allowed(SysopKind::Clock));
    assert!(custom.is_allowed(SysopKind::Http));
    assert!(!custom.is_allowed(SysopKind::Filesystem));

    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let host_sysops = HostSysops::from_profile(SysopProfile::PureCompute)
        .with_http(DelegatedMode::Delegated(Arc::new(OsHost)));
    // `try_from_wire` must reject Output = HostDelegated and providerless Env = HostDelegated.
    assert!(
        HostSysops::try_from_wire(
            SysopPolicyTable::default().with(SysopKind::Output, SysopPolicy::HostDelegated),
            Some(Arc::new(OsHost)),
            None,
        )
        .is_err()
    );
    assert!(
        HostSysops::try_from_wire(
            SysopPolicyTable::default().with(SysopKind::Env, SysopPolicy::HostDelegated),
            None,
            None,
        )
        .is_err()
    );
    let engine = unsafe {
        Engine::start(
            ProgramTables {
                sysops: host_sysops,
                ..empty_tables()
            },
            1,
        )
    }
    .expect("engine start with custom sysops");
    assert_eq!(engine.sysops().policy(), custom);
    assert!(bex2_embed::sysops::is_sysop_allowed_raw(
        SysopKind::Clock as u8
    ));
    assert!(bex2_embed::sysops::is_sysop_allowed_raw(
        SysopKind::Http as u8
    ));
    assert!(!bex2_embed::sysops::is_sysop_allowed_raw(
        SysopKind::Filesystem as u8
    ));
    assert_eq!(
        bex2_embed::sysops::active_sysop_policy_raw(SysopKind::Http as u8),
        SysopPolicy::HostDelegated as u8
    );
    assert_eq!(
        bex2_embed::sysops::active_sysop_policy_raw(SysopKind::Filesystem as u8),
        SysopPolicy::Denied as u8
    );
    assert_eq!(
        SysopPolicyTable::from_policy_mask(custom.policy_mask()),
        custom
    );
    // Restore default permissive policy so sibling tests in the same process are unaffected.
    HostSysops::default().apply();
}

unsafe extern "C" fn dummy_trampoline(
    _worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let sum: i64 = (0..arg_count)
        .filter_map(|i| unsafe { (*args.add(i)).as_int() })
        .sum();
    if !out.is_null() {
        unsafe { *out = Value::int(sum) };
    }
}

#[test]
fn export_table_v3_describe_reads_throws_ty_and_rejects_old_versions() {
    let fname = b"greet";
    let fdoc = b"Says hello";
    let pname = b"name";
    let param = ExportedParam {
        name_ptr: AbiPtr::new(pname.as_ptr()),
        name_len: pname.len() as u64,
        ty: AbiPtr::new(ptr::null()),
        has_default: 1,
        _pad: [0; 7],
    };
    let sentinel_throws = 0x1234usize as *const bex2_embed::heap::TypeObject;
    let func = ExportedFunc {
        name_ptr: AbiPtr::new(fname.as_ptr()),
        name_len: fname.len() as u64,
        doc_ptr: AbiPtr::new(fdoc.as_ptr()),
        doc_len: fdoc.len() as u64,
        trampoline: AbiFn::new(dummy_trampoline),
        params_ptr: AbiPtr::new(&raw const param),
        param_count: 1,
        return_ty: AbiPtr::new(ptr::null()),
        throws_ty: AbiPtr::new(sentinel_throws),
    };
    let table = ExportTable {
        version: EXPORT_TABLE_VERSION,
        _pad: 0,
        funcs_ptr: AbiPtr::new(&raw const func),
        func_count: 1,
        types_ptr: AbiPtr::new(ptr::null()),
        type_count: 0,
        globals_ptr: AbiPtr::new(ptr::null()),
        global_count: 0,
    };

    let info = unsafe { describe_export_table(&raw const table) }.expect("valid v3 table");
    assert_eq!(info.version, 3);
    assert_eq!(info.funcs.len(), 1);
    assert_eq!(info.funcs[0].name, "greet");
    assert_eq!(info.funcs[0].doc, "Says hello");
    assert_eq!(info.funcs[0].params.len(), 1);
    assert_eq!(info.funcs[0].params[0].name, "name");
    assert!(info.funcs[0].params[0].has_default);
    assert_eq!(info.funcs[0].throws_ty, sentinel_throws);

    let old_table = ExportTable {
        version: 2,
        ..table
    };
    assert_eq!(
        unsafe { describe_export_table(&raw const old_table) }.unwrap_err(),
        DescribeError::UnsupportedVersion {
            found: 2,
            expected: 3,
        }
    );
    assert_eq!(
        unsafe { describe_export_table(ptr::null()) }.unwrap_err(),
        DescribeError::NullTable
    );
}

unsafe extern "C" fn yield_outside_task_trampoline(
    worker: *mut c_void,
    _args: *const Value,
    _arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // Set pinned worker register and invoke `baml_rt_yield` via `task_yield`,
    // mimicking a compiled function that unexpectedly tries to park on a Guest.
    let _ = unsafe { bex2_scheduler::task_yield(worker.cast::<OSWorker>()) };
    if !out.is_null() {
        unsafe { *out = Value::int(999) };
    }
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn guest_inline_call_and_accidental_park_raises_error_instead_of_abort() {
    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let engine = unsafe { Engine::start(empty_tables(), 2) }.expect("engine start");
    let mut guest = engine.new_guest(DEFAULT_GUEST_STACK_BYTES);

    // 1. Normal inline sync call on the host thread succeeds.
    let sum = guest
        .run(|w| {
            let args = [Value::int(19), Value::int(23)];
            let res = unsafe { w.call_trampoline(dummy_trampoline, &args, &[]) };
            assert!(!w.has_exception());
            res.as_int().expect("int result")
        })
        .expect("guest run did not panic");
    assert_eq!(sum, 42);

    // 2. Guest can be sent to another host thread and reused (`bind_current_thread`).
    let handle = thread::spawn(move || {
        guest
            .run(|w| {
                let _ = unsafe { w.call_trampoline(yield_outside_task_trampoline, &[], &[]) };
                let (exc, _ctx) = w
                    .take_exception()
                    .expect("accidental park on Guest must raise a catchable exception");
                w.format(exc).unwrap_or_default()
            })
            .expect("guest run did not panic")
    });
    let msg = handle.join().expect("thread did not abort");
    assert!(
        msg.contains("cannot park/wait inside an inline"),
        "unexpected inline park exception message: {msg}"
    );
}

#[test]
fn heap_roundtrip_scalars_containers_and_typed_rust_payload() {
    struct MyHandle(u64);
    struct OtherHandle;

    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let engine = unsafe { Engine::start(empty_tables(), 1) }.expect("engine start");
    let mut guest = engine.new_guest(DEFAULT_GUEST_STACK_BYTES);

    guest
        .run(|w| {
            let s = w.alloc_string("hello embed");
            assert_eq!(w.str(s), Some("hello embed"));

            let b = w.alloc_bytes(&[1, 2, 3, 255]);
            assert_eq!(w.bytes(b), Some(vec![1, 2, 3, 255]));

            // BigInt roundtrip: positive > u64::MAX, negative, zero.
            let big_pos_bytes = vec![0xEF, 0xCD, 0xAB, 0x89, 0x67, 0x45, 0x23, 0x01, 0x01];
            let bp = w.alloc_bigint(false, &big_pos_bytes);
            assert_eq!(Worker::bigint_le(bp), Some((false, big_pos_bytes)));

            let big_neg_bytes = vec![0x42, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x80];
            let bn = w.alloc_bigint(true, &big_neg_bytes);
            assert_eq!(Worker::bigint_le(bn), Some((true, big_neg_bytes)));

            let bz = w.alloc_bigint(false, &[]);
            assert_eq!(Worker::bigint_le(bz), Some((false, vec![])));

            let int_ty = w.type_of(RealizedTy::Int);
            let str_ty = w.type_of(RealizedTy::String);

            let list = w.alloc_list(int_ty, &[Value::int(10), Value::int(20)]);
            assert_eq!(Worker::list_len(list), Some(2));
            assert_eq!(Worker::list_get(list, 1).and_then(Value::as_int), Some(20));
            assert!(Worker::list_get(list, 2).is_none());

            let k1 = w.alloc_string("alpha");
            let r_k1 = w.push_root(k1);
            let map = w.alloc_map(str_ty, int_ty, &[(w.get_root(r_k1), Value::int(7))]);
            let entries = w.map_entries(map).expect("map entries");
            assert_eq!(entries.len(), 1);
            assert_eq!(w.str(entries[0].0), Some("alpha"));
            assert_eq!(entries[0].1.as_int(), Some(7));

            let tup = w.alloc_tuple(&[(int_ty, Value::int(5)), (int_ty, Value::int(6))]);
            assert_eq!(Worker::tuple_len(tup), Some(2));
            assert_eq!(Worker::tuple_get(tup, 0).and_then(Value::as_int), Some(5));
            assert_eq!(Worker::tuple_get(tup, 1).and_then(Value::as_int), Some(6));

            // Typed Rust payload safety check (wrong type returns None, no UB).
            let anon_cls = w.raw().ext.runtime.anonymous_rust_class();
            let boxed = w.box_rust(anon_cls, Arc::new(MyHandle(0xCAFE)));
            assert_eq!(
                Worker::rust_payload::<MyHandle>(boxed).map(|h| h.0),
                Some(0xCAFE)
            );
            assert!(Worker::rust_payload::<OtherHandle>(boxed).is_none());
        })
        .expect("guest run ok");
}

unsafe extern "C" fn echo_embedder_word_and_first_arg(
    worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let os = unsafe { &mut *worker.cast::<OSWorker>() };
    let w = Worker::new(os);
    let word = w.embedder_word();
    let arg0 = if arg_count > 0 {
        unsafe { (*args).as_int().unwrap_or(0) }
    } else {
        0
    };
    if !out.is_null() {
        unsafe { *out = Value::int(arg0 + i64::try_from(word).unwrap_or(0)) };
    }
}

struct SyncSlot<T> {
    state: Mutex<Option<T>>,
    cv: Condvar,
}

impl<T> SyncSlot<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(None),
            cv: Condvar::new(),
        })
    }

    fn put(&self, val: T) {
        let mut g = self.state.lock().unwrap();
        *g = Some(val);
        self.cv.notify_all();
    }

    fn wait(&self) -> T {
        let mut g = self.state.lock().unwrap();
        while g.is_none() {
            g = self.cv.wait(g).unwrap();
        }
        g.take().unwrap()
    }
}

struct EchoRootCall {
    input: Option<i64>,
    result: Arc<SyncSlot<Result<i64, &'static str>>>,
}

impl RootCall for EchoRootCall {
    fn prepare(&mut self, w: &mut Worker<'_>, boot: &mut BootSlots<'_>) -> Option<TrampolineFn> {
        let val = self.input?;
        // Push a GC-allocated string too and force a minor GC to verify BootSlots are traced.
        let s = w.alloc_string("gc-traced-boot-arg");
        boot.args.push(Value::int(val));
        boot.args.push(s);
        let _ = w.raw_mut().collect_minor(0);
        Some(echo_embedder_word_and_first_arg)
    }

    fn complete(self: Box<Self>, _w: &mut Worker<'_>, end: RootCallEnd) {
        let out = match end {
            RootCallEnd::Returned(v) => Ok(v.as_int().unwrap_or(-1)),
            RootCallEnd::Threw { .. } => Err("threw"),
            RootCallEnd::NotStarted => Err("not_started"),
            RootCallEnd::CancelledBeforeStart => Err("cancelled_before_start"),
        };
        self.result.put(out);
    }
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn serve_and_spawn_root_call_prepare_complete_embedder_word_and_shutdown() {
    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let engine = unsafe { Engine::start(empty_tables(), 2) }.expect("engine start");
    let driver_engine = Arc::clone(&engine);
    let driver = thread::spawn(move || {
        driver_engine.serve();
    });

    // 1. Concurrent root call with embedder_word = 1000 and arg = 23 -> 1023.
    let res1 = SyncSlot::new();
    let _h1 = engine.spawn_root_call(
        Box::new(EchoRootCall {
            input: Some(23),
            result: Arc::clone(&res1),
        }),
        1000,
    );
    assert_eq!(res1.wait(), Ok(1023));

    // 2. `prepare` returning `None` triggers `complete(NotStarted)`.
    let res2 = SyncSlot::new();
    let _h2 = engine.spawn_root_call(
        Box::new(EchoRootCall {
            input: None,
            result: Arc::clone(&res2),
        }),
        0,
    );
    assert_eq!(res2.wait(), Err("not_started"));

    engine.shutdown();
    driver.join().expect("serve thread exited cleanly");
}

struct HostReplyState {
    reply: Arc<Mutex<Option<String>>>,
}

impl OpState for HostReplyState {
    fn poll(&mut self, w: &mut Worker<'_>, out: &mut Value) -> OpPoll {
        let maybe_msg = self.reply.lock().unwrap().take();
        if let Some(msg) = maybe_msg {
            *out = w.alloc_string(&msg);
            OpPoll::Done
        } else {
            OpPoll::Wait
        }
    }
}

type HostWakerPayload = (OpWaker, Arc<Mutex<Option<String>>>, u64);

static HOST_WAKER_CHANNEL: Mutex<Option<HostWakerPayload>> = Mutex::new(None);

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
unsafe extern "C" fn host_callback_start(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    _out: *mut Value,
) -> bex2_scheduler::RustAsyncStartOutcome {
    let os = unsafe { &mut *worker };
    let mut w = Worker::new(os);
    // Verify capture[0] (tag 77) and embedder_word (555) are accessible in start.
    assert!(arg_count >= 2);
    let clo = unsafe { *args };
    let cap0 = closure_capture(clo, 0).and_then(Value::as_int);
    assert_eq!(cap0, Some(77));
    let prefix_num = unsafe { (*args.add(1)).as_int().unwrap_or(0) };
    let embedder_word = w.embedder_word();

    let reply_slot = Arc::new(Mutex::new(None));
    let (op, waker) = w.start_op(Box::new(HostReplyState {
        reply: Arc::clone(&reply_slot),
    }));
    *HOST_WAKER_CHANNEL.lock().unwrap() = Some((
        waker,
        reply_slot,
        embedder_word + u64::try_from(prefix_num).unwrap_or(0),
    ));
    AsyncStart::Pending(op).into_outcome()
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
struct AsyncClosureRootCall {
    result: Arc<SyncSlot<String>>,
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
impl RootCall for AsyncClosureRootCall {
    fn prepare(&mut self, w: &mut Worker<'_>, boot: &mut BootSlots<'_>) -> Option<TrampolineFn> {
        let clo = alloc_async_closure(w, host_callback_start, &[Value::int(77)]);
        let (entry, first_arg) = Worker::callable_entry(clo).expect("async closure callable");
        boot.args.push(first_arg.expect("closure first arg"));
        boot.args.push(Value::int(45));
        Some(entry)
    }

    fn complete(self: Box<Self>, w: &mut Worker<'_>, end: RootCallEnd) {
        let text = match end {
            RootCallEnd::Returned(v) => w.str(v).unwrap_or("<non-str>").to_owned(),
            RootCallEnd::Threw { value, .. } => {
                format!("THREW: {}", w.format(value).unwrap_or_default())
            }
            RootCallEnd::NotStarted => "NOT_STARTED".to_owned(),
            RootCallEnd::CancelledBeforeStart => "CANCELLED".to_owned(),
        };
        self.result.put(text);
    }
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn two_phase_async_closure_awaits_from_host_thread_with_zero_rust_frames() {
    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let engine = unsafe { Engine::start(empty_tables(), 2) }.expect("engine start");
    let driver_engine = Arc::clone(&engine);
    let driver = thread::spawn(move || {
        driver_engine.serve();
    });

    let done = SyncSlot::new();
    let _handle = engine.spawn_root_call(
        Box::new(AsyncClosureRootCall {
            result: Arc::clone(&done),
        }),
        555,
    );

    // Wait on an external host thread for the task's `start` phase to publish its waker,
    // sleep briefly so the task is genuinely parked in `baml_rt_async_await`, then complete!
    let (waker, reply_slot, combined) = loop {
        if let Some(item) = HOST_WAKER_CHANNEL.lock().unwrap().take() {
            break item;
        }
        thread::sleep(Duration::from_millis(1));
    };
    thread::sleep(Duration::from_millis(5));
    *reply_slot.lock().unwrap() = Some(format!("host-reply-{combined}"));
    waker.wake();

    assert_eq!(done.wait(), "host-reply-600");

    engine.shutdown();
    driver.join().expect("serve thread exited cleanly");
}

#[test]
fn per_capability_delegated_hosts_and_clock_reset_are_preserved() {
    use std::sync::atomic::{AtomicBool, Ordering};

    struct EnvOnlyHost;
    impl SysopHost for EnvOnlyHost {
        fn env_get(&self, key: &str) -> Option<Vec<u8>> {
            (key == "ONLY_A").then(|| b"from-a".to_vec())
        }
    }

    struct HttpOnlyHost(Arc<AtomicBool>);
    impl SysopHost for HttpOnlyHost {
        fn env_get(&self, _key: &str) -> Option<Vec<u8>> {
            Some(b"wrong-b".to_vec())
        }

        fn http_start(&self, op: OpId, _request: &[u8]) {
            self.0.store(true, Ordering::SeqCst);
            complete_sysop(op, SysopStatus::End as u32, Vec::new());
        }
    }

    fn fixed_clock() -> u64 {
        123_456_789
    }

    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let http_called = Arc::new(AtomicBool::new(false));
    HostSysops::from_profile(SysopProfile::PureCompute)
        .with_env(EnvMode::Delegated(Arc::new(EnvOnlyHost)))
        .with_http(DelegatedMode::Delegated(Arc::new(HttpOnlyHost(
            Arc::clone(&http_called),
        ))))
        .with_clock(ClockMode::Custom(fixed_clock))
        .apply();

    assert_eq!(bex2_heap::monotonic_ns(), 123_456_789);
    // Env must route to EnvOnlyHost, not the later-installed HttpOnlyHost.
    assert_eq!(
        baml_native_rt::host::env_get("ONLY_A").unwrap(),
        Some(b"from-a".to_vec())
    );
    assert_eq!(baml_native_rt::host::env_get("OTHER").unwrap(), None);

    // HTTP must route to HttpOnlyHost.
    let op = baml_native_rt::host::http_start(&[]);
    assert!(http_called.load(Ordering::SeqCst));
    drop(op);

    // Selecting ClockMode::Native must clear the custom clock.
    HostSysops::from_profile(SysopProfile::NativeFull)
        .with_clock(ClockMode::Native)
        .apply();
    assert_ne!(bex2_heap::monotonic_ns(), 123_456_789);
}

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn nested_guest_run_suspends_outer_worker_across_inner_gc() {
    let _guard = SYSOPS_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let engine = unsafe { Engine::start(empty_tables(), 1) }.expect("engine start");
    let mut outer = engine.new_guest(DEFAULT_GUEST_STACK_BYTES);
    let mut inner = engine.new_guest(DEFAULT_GUEST_STACK_BYTES);

    let done = outer.run(|_| {
        inner
            .run(|w| {
                w.raw_mut().collect_major(0);
                42
            })
            .expect("inner guest run succeeded")
    });
    assert_eq!(done, Some(42));
}
