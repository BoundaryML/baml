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
impl ::baml_native_rt::RustClassBacking for crate::glob::Glob {
    type Marker = crate::bindings::glob::Glob::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_glob_3_new(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result_with(
                ctx,
                async move { <crate::Natives as crate::bindings::glob::Rust>::new(val_0).await },
                |__ctx, __val| {
                    unsafe extern "C" {
                        static __baml_class_4_baml_1_4_glob_4_Glob: *const u8;
                    }
                    let __rc_val: crate::glob::Glob = __val;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            __ctx,
                            __baml_class_4_baml_1_4_glob_4_Glob,
                            __rc_val,
                        )
                    }
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_glob_4_Glob_4_scan(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let this_arc: ::std::sync::Arc<crate::glob::Glob> =
                    __glue::share_rust_class(__glue::arg(argv, 0usize));
                let val_0 = __glue::root_async(&cx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::glob::Glob as crate::bindings::glob::Glob::Rust>::scan(
                        &*this_arc, &mut cx, val_0,
                    )
                    .await
                }
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_4_glob_4_Glob_7_matches(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::glob::Glob> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async(ctx, async move {
                <crate::glob::Glob as crate::bindings::glob::Glob::Rust>::matches(&*this_arc, val_0)
                    .await
            })
        })
    }
}
