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
impl ::baml_native_rt::RustClassBacking for crate::regex::Regex {
    type Marker = crate::bindings::regex::Regex::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_5_regex_9__ucompile(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
            let res =
                <crate::Natives as crate::bindings::regex::Rust>::_compile(&mut gc, val_0, val_1);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_5_regex_6_escape(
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
                <crate::Natives as crate::bindings::regex::Rust>::escape(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_5_regex_17__uindex_uof_ufrom(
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
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::regex::Rust>::_index_of_from(
                    &*val_0, &*val_1, val_2,
                )
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_10_has_umatch(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::has_match(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_11_match_uonce(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::match_once(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_10_match_uall(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::match_all(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_11_match_ufull(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::match_full(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_5_split(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::split(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_19__ureplace_utemplate(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let res =
                <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::_replace_template(
                    &*this_arc, &mut gc, val_0, val_1,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_5_regex_5_Regex_24__ureplace_uall_utemplate(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::regex::Regex> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 2usize));
            let res =
                <crate::regex::Regex as crate::bindings::regex::Regex::Rust>::_replace_all_template(
                    &*this_arc, &mut gc, val_0, val_1,
                );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
