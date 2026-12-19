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
impl ::baml_native_rt::RustClassBacking for crate::crypto::Aes256GcmSiv {
    type Marker = crate::bindings::crypto::Aes256GcmSiv::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::crypto::Aes128GcmSiv {
    type Marker = crate::bindings::crypto::Aes128GcmSiv::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::crypto::ChaCha20Poly1305 {
    type Marker = crate::bindings::crypto::ChaCha20Poly1305::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::crypto::XChaCha20Poly1305 {
    type Marker = crate::bindings::crypto::XChaCha20Poly1305::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::crypto::Sha256 {
    type Marker = crate::bindings::crypto::Sha256::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_12_Aes128GcmSiv_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res =
                <crate::crypto::Aes128GcmSiv as crate::bindings::crypto::Aes128GcmSiv::Rust>::new(
                    &mut gc, val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_12_Aes128GcmSiv_9__uencrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::Aes128GcmSiv> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::Aes128GcmSiv as crate::bindings::crypto::Aes128GcmSiv::Rust>::_encrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_12_Aes128GcmSiv_9__udecrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::Aes128GcmSiv> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::Aes128GcmSiv as crate::bindings::crypto::Aes128GcmSiv::Rust>::_decrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_12_Aes256GcmSiv_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res =
                <crate::crypto::Aes256GcmSiv as crate::bindings::crypto::Aes256GcmSiv::Rust>::new(
                    &mut gc, val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_12_Aes256GcmSiv_9__uencrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::Aes256GcmSiv> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::Aes256GcmSiv as crate::bindings::crypto::Aes256GcmSiv::Rust>::_encrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_12_Aes256GcmSiv_9__udecrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::Aes256GcmSiv> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::Aes256GcmSiv as crate::bindings::crypto::Aes256GcmSiv::Rust>::_decrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_16_ChaCha20Poly1305_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::crypto::ChaCha20Poly1305 as crate::bindings::crypto::ChaCha20Poly1305::Rust>::new(
                    &mut gc,
                    val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_16_ChaCha20Poly1305_9__uencrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::ChaCha20Poly1305> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::ChaCha20Poly1305 as crate::bindings::crypto::ChaCha20Poly1305::Rust>::_encrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_16_ChaCha20Poly1305_9__udecrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::ChaCha20Poly1305> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::ChaCha20Poly1305 as crate::bindings::crypto::ChaCha20Poly1305::Rust>::_decrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_6_Sha256_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let res =
                <crate::crypto::Sha256 as crate::bindings::crypto::Sha256::Rust>::new(&mut gc);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_6_Sha256_8__uupdate(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::Sha256> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::crypto::Sha256 as crate::bindings::crypto::Sha256::Rust>::_update(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_6_Sha256_8__ufinish(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::Sha256> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::crypto::Sha256 as crate::bindings::crypto::Sha256::Rust>::_finish(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_17_XChaCha20Poly1305_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::crypto::XChaCha20Poly1305 as crate::bindings::crypto::XChaCha20Poly1305::Rust>::new(
                    &mut gc,
                    val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_17_XChaCha20Poly1305_9__uencrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::XChaCha20Poly1305> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::XChaCha20Poly1305 as crate::bindings::crypto::XChaCha20Poly1305::Rust>::_encrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_6_crypto_17_XChaCha20Poly1305_9__udecrypt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::crypto::XChaCha20Poly1305> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let val_2 = __glue::root(&mut gc, __glue::arg(argv, 3usize));
            let res = <crate::crypto::XChaCha20Poly1305 as crate::bindings::crypto::XChaCha20Poly1305::Rust>::_decrypt(
                    &*this_arc,
                    &mut gc,
                    val_0,
                    val_1,
                    val_2,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
