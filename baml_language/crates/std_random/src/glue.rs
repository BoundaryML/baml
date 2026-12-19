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
impl ::baml_native_rt::RustClassBacking for crate::random::Xoshiro256PlusPlus {
    type Marker = crate::bindings::random::Xoshiro256PlusPlus::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::random::ChaCha20 {
    type Marker = crate::bindings::random::ChaCha20::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_8_ChaCha20_5__unew(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::random::ChaCha20 as crate::bindings::random::ChaCha20::Rust>::_new(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_8_ChaCha20_8__urandom(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::random::ChaCha20> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
            let res = <crate::random::ChaCha20 as crate::bindings::random::ChaCha20::Rust>::_random(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_8_ChaCha20_13__urandom_uint(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::random::ChaCha20> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res =
                <crate::random::ChaCha20 as crate::bindings::random::ChaCha20::Rust>::_random_int(
                    &*this_arc, &mut gc,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_12_SystemRandom_8__urandom(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async(ctx, async move {
                <crate::Natives as crate::bindings::random::SystemRandom::Rust>::_random(
                    val_0, val_1,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_12_SystemRandom_13__urandom_uint(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async(ctx, async move {
                <crate::Natives as crate::bindings::random::SystemRandom::Rust>::_random_int(val_0)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_18_Xoshiro256PlusPlus_5__unew(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::random::Xoshiro256PlusPlus as crate::bindings::random::Xoshiro256PlusPlus::Rust>::_new(
                    &mut gc,
                    val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_18_Xoshiro256PlusPlus_8__urandom(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::random::Xoshiro256PlusPlus> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
            let res = <crate::random::Xoshiro256PlusPlus as crate::bindings::random::Xoshiro256PlusPlus::Rust>::_random(
                    &*this_arc,
                    &mut gc,
                    val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_random_18_Xoshiro256PlusPlus_13__urandom_uint(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::random::Xoshiro256PlusPlus> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::random::Xoshiro256PlusPlus as crate::bindings::random::Xoshiro256PlusPlus::Rust>::_random_int(
                    &*this_arc,
                    &mut gc,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
