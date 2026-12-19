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
impl ::baml_native_rt::RustClassBacking for crate::hash::DefaultHasher {
    type Marker = crate::bindings::hash::DefaultHasher::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_path_4_join(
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
                <crate::Natives as crate::bindings::path::Rust>::join(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_path_6_parent(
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
                <crate::Natives as crate::bindings::path::Rust>::parent(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_path_12_is_uabsolute(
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
                <crate::Natives as crate::bindings::path::Rust>::is_absolute(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_path_10__uabsolute(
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
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::path::Rust>::_absolute(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_5_isqrt(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Bigint::Rust>::isqrt(val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_3_pow(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::Bigint::Rust>::pow(&mut gc, val_0, val_1);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_4_ilog(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Bigint::Rust>::ilog(val_0, val_1)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_7_to_uint(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Bigint::Rust>::to_int(val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_5_parse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Bigint::Rust>::parse(&*val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_21__urandom_ubyte_ucount(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Bigint::Rust>::_random_byte_count(val_0, val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_Bigint_19__urandom_uin_urange(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::BytesLease =
                __glue::borrow_bytes(__glue::arg(argv, 0usize));
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Bigint::Rust>::_random_in_range(
                    &*val_0, val_1, val_2,
                )
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_6_signum(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::signum(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_round(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::round(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_3_pow(arg_0: f64, arg_1: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::pow(arg_0, arg_1)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_3_log(arg_0: f64, arg_1: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::log(arg_0, arg_1)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_log10(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::log10(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_cbrt(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::cbrt(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_hypot(arg_0: f64, arg_1: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::hypot(arg_0, arg_1)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_3_sin(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::sin(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_3_cos(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::cos(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_3_tan(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::tan(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_asin(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::asin(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_acos(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::acos(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_atan(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::atan(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_atan2(arg_0: f64, arg_1: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::atan2(arg_0, arg_1)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_sinh(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::sinh(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_cosh(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::cosh(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_4_tanh(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::tanh(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_asinh(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::asinh(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_acosh(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::acosh(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_atanh(arg_0: f64) -> f64 {
    __glue::verify_abi_link();
    <crate::Natives as crate::bindings::Float::Rust>::atanh(arg_0)
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_5_Float_5_parse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Float::Rust>::parse(&*val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_3_Int_5_parse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Int::Rust>::parse(&*val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_15_to_ulower_ucase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::to_lower_case(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_15_to_uupper_ucase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::to_upper_case(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_4_trim(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::trim(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_11_trim_ustart(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::trim_start(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_9_trim_uend(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::trim_end(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_8_includes(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::includes(&*val_0, &*val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_12_starts_uwith(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::starts_with(&*val_0, &*val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_10_ends_uwith(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::ends_with(&*val_0, &*val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_5_split(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::split(&*val_0, &*val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_5_lines(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::lines(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_9_index_uof(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::index_of(&*val_0, &*val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_15_last_uindex_uof(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::last_index_of(&*val_0, &*val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_15_code_upoint_uat(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::code_point_at(&*val_0, val_1)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_18__ureplace_uliteral(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let val_2: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 2usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::_replace_literal(
                    &*val_0, &*val_1, &*val_2,
                )
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_23__ureplace_uall_uliteral(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let val_1: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 1usize));
            let val_2: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 2usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::_replace_all_literal(
                    &*val_0, &*val_1, &*val_2,
                )
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_11_is_unumeric(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_numeric(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_14_is_ualphabetic(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_alphabetic(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_16_is_ualphanumeric(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_alphanumeric(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_13_is_uuppercase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_uppercase(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_13_is_ulowercase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_lowercase(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_14_is_uwhitespace(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_whitespace(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_11_is_ucontrol(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_control(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_11_is_ugraphic(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_graphic(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_9_is_uascii(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_18_is_uascii_unumeric(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_numeric(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_21_is_uascii_ualphabetic(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_alphabetic(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_23_is_uascii_ualphanumeric(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_alphanumeric(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_20_is_uascii_uuppercase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_uppercase(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_20_is_uascii_ulowercase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_lowercase(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_21_is_uascii_uwhitespace(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_whitespace(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_18_is_uascii_ucontrol(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_control(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_18_is_uascii_ugraphic(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_graphic(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_14_is_uascii_uhex(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::is_ascii_hex(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_16_to_ucode_upoints(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::to_code_points(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_6_String_18_from_ucode_upoints(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::String::Rust>::from_code_points(val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_10_Uint8Array_9_from_uhex(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Uint8Array::Rust>::from_hex(&*val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_10_Uint8Array_7_to_uhex(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::BytesLease =
                __glue::borrow_bytes(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Uint8Array::Rust>::to_hex(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_10_Uint8Array_12_from_ubase64(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::SmallStr =
                __glue::snapshot_small_str(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Uint8Array::Rust>::from_base64(&*val_0)
            };
            __glue::write_owned_result(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_0_10_Uint8Array_10_to_ubase64(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let val_0: ::baml_native_rt::BytesLease =
                __glue::borrow_bytes(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::Uint8Array::Rust>::to_base64(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_hash_13_DefaultHasher_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let res =
                <crate::hash::DefaultHasher as crate::bindings::hash::DefaultHasher::Rust>::new(
                    &mut gc,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_hash_13_DefaultHasher_7__uwrite(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::hash::DefaultHasher> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res =
                <crate::hash::DefaultHasher as crate::bindings::hash::DefaultHasher::Rust>::_write(
                    &*this_arc, &mut gc, val_0,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_hash_13_DefaultHasher_8__ufinish(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::hash::DefaultHasher> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res =
                <crate::hash::DefaultHasher as crate::bindings::hash::DefaultHasher::Rust>::_finish(
                    &*this_arc, &mut gc,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
