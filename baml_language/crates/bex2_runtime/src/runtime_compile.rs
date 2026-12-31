//! `reflect.Package._compile` and `reflect.Package._finish`: compiling a
//! package at run time and grafting its [`bex2_abi::Scion`] into the running
//! program.
//!
//! Both WebAssembly and Native (Cranelift) share this single pipeline:
//! - `_compile` walks the live `PackageObject` graph (stdlib language packages
//!   and mounted/transitive packages) by pointer identity, collects each
//!   package's precompiled `PackageInterface` bytes from `PackageObject::surface`,
//!   and calls [`CompilerHooks::compile`] with a [`DynamicCompileRequest`] to
//!   produce a relocatable [`Scion`] in a single pass.
//! - `_finish` verifies mount pointer identity, calls
//!   [`crate::graft::prepare_scion`] (allocating a [`bex2_heap_types::PackageArena`]
//!   and patching every fixup), runs async WASM instantiation against
//!   `(__baml_ro_base, __baml_data_base, __baml_table_base, __baml_site_base)`
//!   for `ScionCode::Wasm`, commits via [`crate::graft::commit_prepared_scion`],
//!   and runs `$init`, publishing the package only if it succeeds.

use std::{
    any::TypeId,
    collections::{HashSet, VecDeque},
    ffi::c_void,
    ptr::{self, NonNull},
    sync::{Arc, Mutex, PoisonError},
};

#[cfg(target_family = "wasm")]
use bex2_abi::ScionCode;
use bex2_abi::{
    CompilerRequest, DynamicCompileRequest, MacroRuns, MountedPackageNode, OSWorker, ProgramInitFn,
    Scion, ScionCompileResponse, UnitDiagnostic, rust_instance_to_value, value_as_raw_ptr,
    value_layout, write_out,
};
use bex2_heap_types::{
    Object, ObjectLayout, PackageKind, PackageObject, RustInstanceData, RustInstanceObject,
    RustPayloadVTable, ThinPtr, Value,
};

use crate::{
    graft::{PreparedScion, commit_prepared_scion, prepare_scion},
    native_abi::{
        NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, baml_native_rt_async_start,
        baml_native_rt_set_async_fast_result, baml_native_rt_waker_clone,
        baml_native_rt_waker_drop, baml_native_rt_waker_wake,
    },
    ops::{array_get, array_len, array_push, map_keys, map_values, read_str},
    reflect::{
        arg_at,
        package::{alloc_package_val, read_package_ptr},
        program_of, throw_compilation_errors, throw_invalid_argument, throw_user_panic,
    },
    static_materialize::MaterializedProgram,
};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

// The compiler

/// The dynamic scion compiler, installed by the embedding (sidecar `.wasm` on
/// WebAssembly, prebuilt `libbaml_native_compiler.a` on Native).
#[derive(Clone, Copy)]
pub struct CompilerHooks {
    /// Receives a Borsh-encoded [`CompilerRequest`] at `(req_ptr, req_len)` and
    /// writes the pointer and length of an owned Borsh-encoded
    /// [`ScionCompileResponse`] to `(*out_ptr, *out_len)`. Returns `0` on success,
    /// [`NO_COMPILER`] if the host has none, or another code.
    pub compile: unsafe extern "C" fn(
        req_ptr: *const u8,
        req_len: usize,
        out_ptr: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32,
    /// Frees a buffer returned by `compile`.
    pub free: unsafe extern "C" fn(ptr: *mut u8, len: usize),
}

/// What [`CompilerHooks::compile`] returns when the host was given no compiler.
pub const NO_COMPILER: i32 = -1;

static COMPILER: Mutex<Option<CompilerHooks>> = Mutex::new(None);

pub fn set_compiler_hooks(hooks: CompilerHooks) {
    *lock(&COMPILER) = Some(hooks);
}

/// Registers the prebuilt `libbaml_native_compiler.a` callbacks with the
/// live `bex2_runtime` instance. Called once from `baml_native_compiler_init`
/// during `baml_program_init` for native binaries that reach
/// `reflect.Package.compile`.
#[cfg(not(target_family = "wasm"))]
#[unsafe(no_mangle)]
pub extern "C" fn baml_rt_register_native_compiler(
    compile: unsafe extern "C" fn(*const u8, usize, *mut *mut u8, *mut usize) -> i32,
    free: unsafe extern "C" fn(*mut u8, usize),
) {
    set_compiler_hooks(CompilerHooks { compile, free });
}

struct Artifact {
    scion: Scion,
    /// The macros to run before the package can be compiled: the name of the
    /// program, which is `scion`, and its argument.
    macro_step: Option<[String; 2]>,
    mounts: Vec<(String, ThinPtr<PackageObject>)>,
}

struct ArtifactVTable;

impl ArtifactVTable {
    unsafe extern "C" fn drop_box(ptr: *mut c_void) {
        if !ptr.is_null() {
            // SAFETY: created by `Box::into_raw` in `alloc_artifact`.
            unsafe { drop(Box::from_raw(ptr.cast::<Option<Artifact>>())) };
        }
    }

    const VTABLE: RustPayloadVTable = RustPayloadVTable {
        type_id: TypeId::of::<Option<Artifact>>,
        drop_fn: Self::drop_box,
        clone_fn: None,
        eq_fn: None,
        hash_fn: None,
        share_fn: None,
        traced: None,
        drops_user_code: false,
    };
}

fn alloc_artifact(w: &mut OSWorker, artifact: Artifact) -> Value {
    let cls = program_of(w)
        .and_then(|p| p.find_reflect_class("", "CompileArtifact"))
        .unwrap_or_else(|| w.runtime().anonymous_rust_class());
    let raw = Box::into_raw(Box::new(Some(artifact))).cast::<c_void>();
    let payload = unsafe { RustInstanceData::new(raw, Some(&ArtifactVTable::VTABLE)) };
    let ri = unsafe { w.alloc_rust_instance(cls, payload, &[]) };
    unsafe { rust_instance_to_value(ri) }
}

fn artifact_of(val: Value) -> Option<NonNull<Option<Artifact>>> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::RustInstance) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    let ri = unsafe { ThinPtr::<RustInstanceObject>::from_addr(NonNull::new(raw.cast())?) };
    let payload = unsafe { ri.as_ref().payload() };
    let vtable = payload.vtable()?;
    if (vtable.type_id)() != TypeId::of::<Option<Artifact>>() || payload.data().is_null() {
        return None;
    }
    NonNull::new(payload.data().cast())
}

fn take_artifact(val: Value) -> Option<Artifact> {
    // SAFETY: `val` is live, and nothing else uses its payload during the call.
    unsafe { artifact_of(val)?.as_mut() }.take()
}

fn read_string_map(w: &mut OSWorker, map: Value) -> Option<Vec<(String, String)>> {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let keys = unsafe { map_keys(w, w.get_root(r_map)) };
    let r_keys = w.push_root(keys);
    let values = unsafe { map_values(w, w.get_root(r_map)) };
    let r_values = w.push_root(values);
    let n = unsafe { array_len(w.get_root(r_keys)) };
    let mut out = Vec::new();
    for i in 0..n {
        let k = unsafe { array_get(w, w.get_root(r_keys), i) };
        let v = unsafe { array_get(w, w.get_root(r_values), i) };
        let (Some(k), Some(v)) = (unsafe { read_str(k) }, unsafe { read_str(v) }) else {
            w.pop_roots_to(mark);
            throw_user_panic(
                w,
                "reflect.Package.compile: files must map strings to strings",
            );
            return None;
        };
        out.push((k.to_owned(), v.to_owned()));
    }
    w.pop_roots_to(mark);
    Some(out)
}

fn read_package_map(w: &mut OSWorker, map: Value) -> Option<Vec<(String, ThinPtr<PackageObject>)>> {
    let mark = w.root_mark();
    let r_map = w.push_root(map);
    let keys = unsafe { map_keys(w, w.get_root(r_map)) };
    let r_keys = w.push_root(keys);
    let values = unsafe { map_values(w, w.get_root(r_map)) };
    let r_values = w.push_root(values);
    let n = unsafe { array_len(w.get_root(r_keys)) };
    let mut out = Vec::new();
    for i in 0..n {
        let k = unsafe { array_get(w, w.get_root(r_keys), i) };
        let Some(alias) = (unsafe { read_str(k) }).map(str::to_owned) else {
            w.pop_roots_to(mark);
            throw_user_panic(
                w,
                "reflect.Package.compile: package aliases must be strings",
            );
            return None;
        };
        let v = unsafe { array_get(w, w.get_root(r_values), i) };
        let Some(pkg) = read_package_ptr(w, v) else {
            w.pop_roots_to(mark);
            return None;
        };
        let Some(program) = program_of(w) else {
            w.pop_roots_to(mark);
            throw_user_panic(w, "reflect.Package.compile: no host program is registered");
            return None;
        };
        let is_live = program.packages().contains(&pkg)
            || program
                .dynamic_packages()
                .loaded_packages()
                .iter()
                .any(|(_, p)| *p == pkg);
        if !is_live {
            w.pop_roots_to(mark);
            throw_user_panic(w, "reflect.Package.compile: unknown package");
            return None;
        }
        out.push((alias, pkg));
    }
    w.pop_roots_to(mark);
    Some(out)
}

/// `reflect.Package._compile(files, packages, answers) -> CompileArtifact
/// throws reflect.errors.CompilationError`. Completes synchronously.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_9__ucompile")]
pub unsafe extern "C" fn reflect_package_compile(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let mark = w.root_mark();
    // Reading one can move the others.
    let [files, packages, answers] = [0, 1, 2].map(|at| w.push_root(unsafe { arg_at(argv, at) }));
    let input = read_string_map(w, w.get_root(files)).and_then(|files| {
        let answers = read_string_map(w, w.get_root(answers))?;
        let mounts = read_package_map(w, w.get_root(packages))?;
        Some((files, MacroRuns { answers }, mounts))
    });
    w.pop_roots_to(mark);
    let Some((files, macros, mounts)) = input else {
        return ptr::null_mut();
    };
    match compile_job(w, files, mounts, macros) {
        Ok(artifact) => {
            let val = alloc_artifact(w, artifact);
            unsafe { baml_native_rt_set_async_fast_result(worker, &raw const val) }
        }
        Err(diags) => {
            throw_compilation_errors(w, &diags);
            ptr::null_mut()
        }
    }
}

fn pkg_ptr_id(pkg: ThinPtr<PackageObject>) -> u64 {
    pkg.addr().as_ptr().addr() as u64
}

struct CompileCall {
    hooks: CompilerHooks,
    request: Vec<u8>,
    status: i32,
    response: *mut u8,
    response_len: usize,
}

unsafe extern "C" fn run_compile_on_thread_stack(data: *mut c_void) {
    let call = unsafe { &mut *data.cast::<CompileCall>() };
    // SAFETY: the hook's contract.
    call.status = unsafe {
        (call.hooks.compile)(
            call.request.as_ptr(),
            call.request.len(),
            &raw mut call.response,
            &raw mut call.response_len,
        )
    };
}

fn compile_job(
    w: &mut OSWorker,
    files: Vec<(String, String)>,
    mounts: Vec<(String, ThinPtr<PackageObject>)>,
    macros: MacroRuns,
) -> Result<Artifact, Vec<UnitDiagnostic>> {
    let unavailable = |what: &str| {
        vec![UnitDiagnostic::error(
            "E_RUNTIME_COMPILER_UNAVAILABLE",
            format!("reflect.Package.compile is not available: {what}"),
        )]
    };
    let hooks = (*lock(&COMPILER)).ok_or_else(|| unavailable("no compiler is installed"))?;
    let program = program_of(w).ok_or_else(|| unavailable("no program is registered"))?;

    let mut visited: HashSet<u64> = HashSet::new();
    let mut queue: VecDeque<ThinPtr<PackageObject>> = VecDeque::new();
    let enqueue = |pkg: ThinPtr<PackageObject>,
                   visited: &mut HashSet<u64>,
                   queue: &mut VecDeque<ThinPtr<PackageObject>>| {
        if visited.insert(pkg_ptr_id(pkg)) {
            queue.push_back(pkg);
        }
    };

    for &pkg in program.packages() {
        if matches!(unsafe { pkg.as_ref() }.kind, PackageKind::Language(_)) {
            enqueue(pkg, &mut visited, &mut queue);
        }
    }
    for (_, pkg) in &mounts {
        enqueue(*pkg, &mut visited, &mut queue);
    }

    let mut nodes: Vec<MountedPackageNode> = Vec::new();
    while let Some(pkg_ptr) = queue.pop_front() {
        let pkg = unsafe { pkg_ptr.as_ref() };
        let id = pkg_ptr_id(pkg_ptr);
        let name = (*pkg.claimed_name).to_owned();
        let lang_name = match pkg.kind {
            PackageKind::Language(lang) => Some(lang.manifest_name().to_owned()),
            PackageKind::Ordinary => None,
        };
        let interface_bytes = pkg
            .surface
            .get()
            .map(|s| s.bytes().to_vec())
            .unwrap_or_default();
        if lang_name.is_none() && interface_bytes.is_empty() {
            return Err(unavailable(&format!(
                "mounted package `{name}` carries no compile surface"
            )));
        }

        let mut edges = Vec::new();
        for edge in unsafe { pkg.dependencies.as_slice_unchecked() } {
            if unsafe { edge.target.as_ref().header().layout } == ObjectLayout::Package {
                let target_pkg = unsafe { edge.target.cast::<PackageObject>() };
                edges.push(((*edge.name).to_owned(), pkg_ptr_id(target_pkg)));
                enqueue(target_pkg, &mut visited, &mut queue);
            }
        }

        nodes.push(MountedPackageNode {
            id,
            name,
            lang_name,
            interface_bytes,
            edges,
        });
    }

    let direct_mounts: Vec<(String, u64)> = mounts
        .iter()
        .map(|(alias, pkg)| (alias.clone(), pkg_ptr_id(*pkg)))
        .collect();

    let request = CompilerRequest::Compile(DynamicCompileRequest {
        package_name: "user".to_owned(),
        files,
        nodes,
        direct_mounts,
        macros,
    });
    let (scion, macro_step) = match ask_compiler(w, hooks, &request) {
        ScionCompileResponse::Ok(scion) => (*scion, None),
        ScionCompileResponse::Macros(step) => (*step.package, Some([step.program, step.requests])),
        ScionCompileResponse::Err(diags) => {
            return Err(diags);
        }
        ScionCompileResponse::Tree(_) => {
            return Err(vec![UnitDiagnostic::error(
                "E_COMPILER_DECODE",
                "the compiler answered another question",
            )]);
        }
    };
    Ok(Artifact {
        scion,
        macro_step,
        mounts,
    })
}

fn ask_compiler(
    w: &mut OSWorker,
    hooks: CompilerHooks,
    request: &CompilerRequest,
) -> ScionCompileResponse {
    let fail = |code: &str, message: String| {
        ScionCompileResponse::Err(vec![UnitDiagnostic::error(code, message)])
    };
    let worker_ptr: *mut OSWorker = ptr::from_mut(w);
    // Compilation touches no GC heap values; enter `IN_NATIVE` so peer workers
    // can run STW GC freely, and switch onto the worker's 8 MiB thread/scheduler
    w.in_native(|| {
        let mut call = CompileCall {
            hooks,
            request: borsh::to_vec(request).expect("a request encodes to memory"),
            status: 0,
            response: ptr::null_mut(),
            response_len: 0,
        };
        // SAFETY: `worker_ptr` is the currently running worker, `call` outlives
        // the call, and a C-ABI function does not unwind.
        unsafe {
            bex2_scheduler::call_on_thread_stack(
                worker_ptr,
                run_compile_on_thread_stack,
                (&raw mut call).cast(),
            );
        }
        if call.status == NO_COMPILER {
            return fail(
                "E_RUNTIME_COMPILER_UNAVAILABLE",
                "reflect.Package.compile is not available: pass `{ compiler }` to BamlRuntime.instantiate()".to_owned(),
            );
        }
        if call.status != 0 || call.response.is_null() {
            return fail(
                "E_RUNTIME_COMPILER_HOST",
                format!("the runtime compiler failed with status {}", call.status),
            );
        }
        // SAFETY: the hook gave a buffer of this length, which is freed once.
        unsafe {
            let bytes = std::slice::from_raw_parts(call.response, call.response_len);
            let response = borsh::from_slice(bytes);
            (hooks.free)(call.response, call.response_len);
            response.unwrap_or_else(|e| {
                fail(
                    "E_COMPILER_DECODE",
                    format!("invalid response from the runtime compiler: {e}"),
                )
            })
        }
    })
}

/// `reflect.Package._macro_step(artifact) -> string[]? throws never`.
#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_13__umacro_ustep")]
pub unsafe extern "C" fn reflect_package_macro_step(
    worker: *mut OSWorker,
    argv: *const Value,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    // SAFETY: the argument is live, and nothing else uses its payload during the call.
    let step = artifact_of(unsafe { arg_at(argv, 0) })
        .and_then(|artifact| unsafe { artifact.as_ref() }.as_ref()?.macro_step.clone());
    let value = step.map_or(Value::NULL, |step| {
        let mark = w.root_mark();
        let array = w.alloc_array_val(step.len(), w.sentinels().string_type);
        let r_array = w.push_root(array);
        for text in step {
            let text = w.alloc_string_val(&text);
            unsafe { array_push(w, w.get_root(r_array), text) };
        }
        let array = w.get_root(r_array);
        w.pop_roots_to(mark);
        array
    });
    unsafe { write_out(out, value) };
}

/// `ast._reply(message) -> string? throws never`. Completes synchronously.
#[unsafe(export_name = "__baml_rust_F_3_ast_0_7__ureply")]
pub unsafe extern "C" fn ast_reply(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let message = unsafe { read_str(arg_at(argv, 0)) }
        .unwrap_or_default()
        .to_owned();
    #[cfg(not(target_family = "wasm"))]
    let mut reply = crate::macro_pipe::reply(&message);
    #[cfg(target_family = "wasm")]
    let mut reply = None;
    // The compiler of this program answers only questions about code.
    let question = message.strip_prefix("parse ").map(str::to_owned);
    let hooks = *lock(&COMPILER);
    if reply.is_none()
        && let Some((question, hooks)) = question.zip(hooks)
    {
        match ask_compiler(w, hooks, &CompilerRequest::Tree(question)) {
            ScionCompileResponse::Tree(answer) => reply = Some(answer),
            // A web page can leave the compiler out.
            ScionCompileResponse::Err(errors)
                if errors
                    .iter()
                    .any(|error| error.code == "E_RUNTIME_COMPILER_UNAVAILABLE") => {}
            _ => {
                throw_user_panic(w, "ast: the compiler failed to read the code");
                return ptr::null_mut();
            }
        }
    }
    let value = reply.map_or(Value::NULL, |reply| w.alloc_string_val(&reply));
    unsafe { baml_native_rt_set_async_fast_result(worker, &raw const value) }
}

use init_driver::InitTask;

/// Something that a poll of `_finish` waits for: its result, and the waker of the
/// task that waits.
struct Event<T>(Mutex<(Option<T>, Option<Waker>)>);

/// An owned waker of the native async ABI.
struct Waker(usize);

impl Drop for Waker {
    fn drop(&mut self) {
        unsafe { baml_native_rt_waker_drop(self.0 as *const c_void) };
    }
}

impl<T> Event<T> {
    fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new((None, None))))
    }

    fn set(&self, result: T) {
        let mut state = lock(&self.0);
        state.0 = Some(result);
        if let Some(waker) = state.1.take() {
            unsafe { baml_native_rt_waker_wake(waker.0 as *const c_void) };
            std::mem::forget(waker);
        }
    }

    /// The result, or `None` after arranging for `waker` to be woken.
    fn poll(&self, waker: *const c_void) -> Option<T> {
        let mut state = lock(&self.0);
        let result = state.0.take();
        state.1 = result
            .is_none()
            .then(|| Waker(unsafe { baml_native_rt_waker_clone(waker) } as usize));
        result
    }

    /// Stops [`Event::set`] from waking the task.
    fn abandon(&self) {
        lock(&self.0).1 = None;
    }
}

/// A package that is registered but not published, because its `$init` runs.
struct Staged {
    program: &'static MaterializedProgram,
    package_id: u32,
    package: ThinPtr<PackageObject>,
}

enum Phase {
    Start(Box<Artifact>),
    /// The host's callback owns the prepared scion until the module is settled, so
    /// that nothing it can still write to is freed when `_finish` is cancelled.
    #[cfg(target_family = "wasm")]
    Instantiating(Arc<Event<Result<PreparedScion, String>>>),
    Initializing(Staged, InitTask, Arc<Event<()>>),
    Done,
}

#[unsafe(export_name = "__baml_rust_M_7_reflect_0_7_Package_8__ufinish")]
pub unsafe extern "C" fn reflect_package_finish(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let w = unsafe { &mut *worker };
    let artifact_val = unsafe { arg_at(argv, 0) };
    let packages_val = unsafe { arg_at(argv, 1) };
    let mark = w.root_mark();
    let r_artifact = w.push_root(artifact_val);
    let pins = read_package_map(w, packages_val);
    let artifact_val = w.get_root(r_artifact);
    w.pop_roots_to(mark);
    let Some(mut pins) = pins else {
        return ptr::null_mut();
    };
    let Some(mut artifact) = take_artifact(artifact_val) else {
        throw_invalid_argument(
            w,
            "reflect.Package._finish: the artifact is not a CompileArtifact or was already used",
        );
        return ptr::null_mut();
    };
    pins.sort_by(|a, b| a.0.cmp(&b.0));
    artifact.mounts.sort_by(|a, b| a.0.cmp(&b.0));
    if artifact.mounts != pins {
        throw_invalid_argument(
            w,
            "reflect.Package._finish: packages differ from the ones the artifact was compiled \
             against",
        );
        return ptr::null_mut();
    }
    let op = Box::new(Phase::Start(Box::new(artifact)));
    unsafe {
        baml_native_rt_async_start(worker, Box::into_raw(op).cast(), finish_poll, finish_drop)
    }
}

unsafe extern "C" fn finish_drop(fut: *mut c_void) {
    if fut.is_null() {
        return;
    }
    match *unsafe { Box::from_raw(fut.cast::<Phase>()) } {
        #[cfg(target_family = "wasm")]
        Phase::Instantiating(event) => event.abandon(),
        Phase::Initializing(_, init, event) => {
            event.abandon();
            init.cancel();
        }
        Phase::Start(_) | Phase::Done => {}
    }
}

fn init_entry_to_fn(init_entry: Option<u64>) -> Option<ProgramInitFn> {
    let raw = usize::try_from(init_entry?).ok().filter(|&raw| raw != 0)?;
    // SAFETY: `init_entry` is either a valid native function address or a
    // valid WASM indirect table index matching the target's init convention.
    Some(unsafe { std::mem::transmute::<usize, ProgramInitFn>(raw) })
}

/// What `_finish` does next, or the message of the panic it throws. An empty message
/// means that an exception is set already.
type Step = Result<Next, String>;

enum Next {
    Wait(Phase),
    Return(ThinPtr<PackageObject>),
}

fn start(w: &mut OSWorker, artifact: &Artifact, waker: *const c_void) -> Step {
    let direct_mounts: Vec<(String, ThinPtr<Object>)> = artifact
        .mounts
        .iter()
        .map(|(alias, pkg)| (alias.clone(), unsafe { pkg.cast::<Object>() }))
        .collect();
    #[cfg(target_family = "wasm")]
    if let ScionCode::Wasm { wasm_bytes, .. } = &artifact.scion.code {
        let prepared = unsafe {
            prepare_scion(
                w,
                &artifact.scion,
                &direct_mounts,
                Some(&mut wasm_host::reserve),
            )
        }
        .map_err(|e| format!("grafting the package: {e}"))?;
        let event = Event::new();
        // It cannot be settled before this turn of the host ends.
        let _ = event.poll(waker);
        wasm_host::instantiate_scion(wasm_bytes, prepared, Arc::clone(&event));
        return Ok(Next::Wait(Phase::Instantiating(event)));
    }
    let prepared = unsafe { prepare_scion(w, &artifact.scion, &direct_mounts, None) }
        .map_err(|e| format!("grafting the package: {e}"))?;
    commit_and_start_init(w, prepared, waker)
}

fn commit_and_start_init(w: &mut OSWorker, prepared: PreparedScion, waker: *const c_void) -> Step {
    let init = init_entry_to_fn(prepared.init_entry);
    if init.is_some() && init_driver::scheduler_of(w).is_none() {
        return Err("running package init needs an active scheduler".to_owned());
    }
    let grafted = unsafe { commit_prepared_scion(w, prepared, init.is_some()) }
        .map_err(|e| format!("committing the package: {e}"))?;
    // `prepare_scion` checked that there is one, and that a program is registered.
    let package = grafted.packages[0];
    let Some(init) = init else {
        return Ok(Next::Return(package));
    };
    let staged = Staged {
        program: program_of(w).expect("a scion was registered with it"),
        package_id: grafted.package_id,
        package,
    };
    let event = Event::new();
    let _ = event.poll(waker);
    let done = Arc::clone(&event);
    match unsafe { InitTask::spawn(w, init, Box::new(move || done.set(()))) } {
        Some(init) => Ok(Next::Wait(Phase::Initializing(staged, init, event))),
        // Out of memory, which is set as the exception.
        None => Err(String::new()),
    }
}

/// Publishes the package whose `$init` has ended, if it succeeded.
fn end_init(w: &mut OSWorker, staged: &Staged, init: InitTask) -> Step {
    let (value, context) = match init.take_outcome(w) {
        InitOutcome::Ok => {
            let registry = staged.program.dynamic_packages();
            registry.publish_package(staged.package_id, staged.package);
            return Ok(Next::Return(staged.package));
        }
        InitOutcome::Threw(value, context) => (value, context),
        #[cfg(not(stackless))]
        InitOutcome::Cancelled => {
            w.build_panic_with_cause(bex2_abi::RtPanic::Cancelled("task cancelled"), Value::NULL)
        }
        InitOutcome::Failed => return Err("package initializer failed to start".to_owned()),
    };
    w.rethrow_exception(value, context);
    Err(String::new())
}

unsafe extern "C" fn finish_poll(
    fut: *mut c_void,
    waker: *const c_void,
    worker: *mut OSWorker,
    out: *mut Value,
) -> u64 {
    let phase = unsafe { &mut *fut.cast::<Phase>() };
    let w = unsafe { &mut *worker };
    loop {
        let step = match std::mem::replace(phase, Phase::Done) {
            Phase::Start(artifact) => start(w, &artifact, waker),
            #[cfg(target_family = "wasm")]
            Phase::Instantiating(event) => match event.poll(waker) {
                Some(settled) => settled
                    .map_err(|e| format!("instantiating the package: {e}"))
                    .and_then(|prepared| commit_and_start_init(w, prepared, waker)),
                None => {
                    *phase = Phase::Instantiating(event);
                    return NATIVE_ASYNC_WAIT;
                }
            },
            Phase::Initializing(staged, init, event) => match event.poll(waker) {
                Some(()) => end_init(w, &staged, init),
                None => {
                    *phase = Phase::Initializing(staged, init, event);
                    return NATIVE_ASYNC_WAIT;
                }
            },
            Phase::Done => Err("polled after it finished".to_owned()),
        };
        match step {
            Ok(Next::Wait(next)) => *phase = next,
            Ok(Next::Return(pkg)) => {
                let val = alloc_package_val(w, pkg);
                unsafe { write_out(out, val) };
                return NATIVE_ASYNC_DONE;
            }
            Err(message) => {
                if !message.is_empty() {
                    throw_user_panic(w, &format!("reflect.Package._finish: {message}"));
                }
                return NATIVE_ASYNC_THREW;
            }
        }
    }
}

enum InitOutcome {
    Ok,
    #[cfg(not(stackless))]
    Cancelled,
    Threw(Value, Value),
    Failed,
}

/// The task that runs the `$init` of a package. It is a root task without a stack to
/// switch to, and a child of the task that loads the package otherwise.
#[cfg(stackless)]
mod init_driver {
    use bex2_abi::{OSWorker, ProgramInitFn};
    use bex2_scheduler::{RootTaskId, RootTaskOutcome, Scheduler};

    use super::InitOutcome;

    pub(super) struct InitTask(*const Scheduler, RootTaskId);

    pub(super) fn scheduler_of(w: &OSWorker) -> Option<&Scheduler> {
        Scheduler::from_worker(w)
    }

    impl InitTask {
        pub(super) unsafe fn spawn(
            w: &mut OSWorker,
            init: ProgramInitFn,
            on_done: Box<dyn FnOnce() + Send>,
        ) -> Option<Self> {
            let scheduler = scheduler_of(w)?;
            #[cfg(target_family = "wasm")]
            let id = unsafe {
                scheduler.spawn_package_init_trampoline(
                    std::mem::transmute::<ProgramInitFn, bex2_abi::TrampolineFn>(init),
                    on_done,
                )
            };
            #[cfg(not(target_family = "wasm"))]
            let id = unsafe { scheduler.spawn_package_init(init, on_done) };
            Some(Self(scheduler, id))
        }

        /// SAFETY of both: the scheduler lives for the runtime's lifetime.
        pub(super) fn cancel(self) {
            unsafe { &*self.0 }.cancel_root_task(self.1);
        }

        pub(super) fn take_outcome(self, _w: &OSWorker) -> InitOutcome {
            match unsafe { &*self.0 }.take_root_outcome(self.1) {
                Some(RootTaskOutcome::Returned(_)) => InitOutcome::Ok,
                Some(RootTaskOutcome::Threw { value, context }) => {
                    InitOutcome::Threw(value, context)
                }
                None | Some(RootTaskOutcome::Pending) => InitOutcome::Failed,
            }
        }
    }
}

#[cfg(not(stackless))]
mod init_driver {
    use bex2_abi::{OSWorker, ProgramInitFn};
    use bex2_scheduler::{BexScheduler, StackfulInitOutcome};

    use super::InitOutcome;

    pub(super) struct InitTask {
        scheduler: *const BexScheduler,
        pin: u64,
        task: u64,
    }

    pub(super) fn scheduler_of(w: &OSWorker) -> Option<&BexScheduler> {
        BexScheduler::from_worker(w)
    }

    impl InitTask {
        pub(super) unsafe fn spawn(
            w: &mut OSWorker,
            init: ProgramInitFn,
            on_done: Box<dyn FnOnce() + Send>,
        ) -> Option<Self> {
            let scheduler: *const BexScheduler = scheduler_of(w)?;
            // SAFETY: it is the live scheduler of `w`.
            let (pin, task) =
                unsafe { (*scheduler).spawn_package_init_stackful(w, init, on_done) }?;
            Some(Self {
                scheduler,
                pin,
                task,
            })
        }

        /// SAFETY of both: the scheduler lives for the runtime's lifetime.
        pub(super) fn cancel(self) {
            let scheduler = unsafe { &*self.scheduler };
            scheduler.cancel_task(self.task);
            scheduler.release_package_init_pin(self.pin);
        }

        pub(super) fn take_outcome(self, w: &OSWorker) -> InitOutcome {
            match unsafe { (*self.scheduler).take_package_init_outcome_stackful(w, self.pin) } {
                StackfulInitOutcome::Ok => InitOutcome::Ok,
                StackfulInitOutcome::Cancelled => InitOutcome::Cancelled,
                StackfulInitOutcome::Threw { value, context } => InitOutcome::Threw(value, context),
                StackfulInitOutcome::Pending | StackfulInitOutcome::Failed => InitOutcome::Failed,
            }
        }
    }
}

#[cfg(target_family = "wasm")]
pub mod wasm_host;
