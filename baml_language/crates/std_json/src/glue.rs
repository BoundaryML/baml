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
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_json_5_parse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::json::Rust>::parse(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_4_json_8__uschema(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            __glue::spawn_gc_async(ctx, |cx| {
                let val_0 = __glue::root_type_async(&cx, __glue::arg(argv, 0usize));
                let val_1 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
                async move {
                    let mut cx = cx;
                    <crate::Natives as crate::bindings::json::Rust>::_schema(&mut cx, val_0, val_1)
                        .await
                }
            })
        })
    }
}
