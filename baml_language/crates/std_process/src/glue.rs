#![allow(
    non_snake_case,
    non_camel_case_types,
    dead_code,
    unused_imports,
    unused_variables,
    unused_unsafe,
    unsafe_code,
    unreachable_pub,
    clippy::all,
    clippy::pedantic,
    clippy::empty_structs_with_brackets,
    clippy::redundant_clone
)]
use ::baml_native_rt::{__glue, __glue::RawVal, BamlCtx};
impl ::baml_native_rt::RustClassBacking for crate::sys::_SubprocessState {
    type Marker = crate::bindings::sys::_SubprocessState::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::sys::ReadPipe {
    type Marker = crate::bindings::sys::ReadPipe::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::sys::WritePipe {
    type Marker = crate::bindings::sys::WritePipe::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_sys_5__urun(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::sys::Rust>::_run(
                        &mut cx, val_0, val_1, val_2,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_sys_7__ushell(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::sys::Rust>::_shell(&mut cx, val_0, val_1)
                        .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_sys_12__usubprocess(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                let val_2 = __glue::root_async(&cx, __glue::arg(argv, 2usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::sys::Rust>::_subprocess(
                        &mut cx, val_0, val_1, val_2,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_8_ReadPipe_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::ReadPipe> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::ReadPipe as crate::bindings::sys::ReadPipe::Rust>::close(&*this_arc)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_8_ReadPipe_6__uread(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::ReadPipe> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::ReadPipe as crate::bindings::sys::ReadPipe::Rust>::_read(
                    &*this_arc, val_0,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_9_WritePipe_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::WritePipe> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::WritePipe as crate::bindings::sys::WritePipe::Rust>::close(&*this_arc)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_9_WritePipe_13__uwrite_usome(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::WritePipe> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::WritePipe as crate::bindings::sys::WritePipe::Rust>::_write_some(
                    &*this_arc, val_0,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_9_WritePipe_7__uflush(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::WritePipe> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::WritePipe as crate::bindings::sys::WritePipe::Rust>::_flush(&*this_arc)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_17__uSubprocessState_4_wait(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::_SubprocessState> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::_SubprocessState as crate::bindings::sys::_SubprocessState::Rust>::wait(
                                &*this_arc,
                                val_0,
                            )
                            .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_17__uSubprocessState_4_kill(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::_SubprocessState> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::sys::_SubprocessState as crate::bindings::sys::_SubprocessState::Rust>::kill(
                                &*this_arc,
                            )
                            .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_sys_17__uSubprocessState_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::sys::_SubprocessState> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async(ctx, async move {
                <crate::sys::_SubprocessState as crate::bindings::sys::_SubprocessState::Rust>::close(
                                &*this_arc,
                            )
                            .await
            })
        })
    }
}
