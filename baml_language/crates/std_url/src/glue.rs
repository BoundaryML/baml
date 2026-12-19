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
impl ::baml_native_rt::RustClassBacking for crate::url::Origin {
    type Marker = crate::bindings::url::Origin::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::url::Url {
    type Marker = crate::bindings::url::Url::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_7__uparse(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::root_opt(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::url::Rust>::_parse(&mut gc, val_0, val_1);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_11_parse_uhost(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::url::Rust>::parse_host(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_16_from_ufile_upath(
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
                <crate::Natives as crate::bindings::url::Rust>::from_file_path(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_15_percent_uencode(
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
                <crate::Natives as crate::bindings::url::Rust>::percent_encode(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_15_percent_udecode(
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
                <crate::Natives as crate::bindings::url::Rust>::percent_decode(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_22_percent_udecode_ubytes(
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
                <crate::Natives as crate::bindings::url::Rust>::percent_decode_bytes(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_15_form_uurlencode(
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
                <crate::Natives as crate::bindings::url::Rust>::form_urlencode(val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_15_form_uurldecode(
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
                <crate::Natives as crate::bindings::url::Rust>::form_urldecode(&*val_0)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_url_14__uformat_uipv6(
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
            let val_2 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            let val_3 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 3usize))
            };
            let val_4 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 4usize))
            };
            let val_5 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 5usize))
            };
            let val_6 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 6usize))
            };
            let val_7 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 7usize))
            };
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::Natives as crate::bindings::url::Rust>::_format_ipv6(
                    val_0, val_1, val_2, val_3, val_4, val_5, val_6, val_7,
                )
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_9_is_utuple(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Origin as crate::bindings::url::Origin::Rust>::is_tuple(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_6_scheme(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Origin as crate::bindings::url::Origin::Rust>::scheme(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_4_host(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::url::Origin as crate::bindings::url::Origin::Rust>::host(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_4_port(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Origin as crate::bindings::url::Origin::Rust>::port(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_12__uto_ustring(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Origin as crate::bindings::url::Origin::Rust>::_to_string(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_4__ueq(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Origin as crate::bindings::url::Origin::Rust>::_eq(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_6_Origin_11__uhash_ukey(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Origin> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Origin as crate::bindings::url::Origin::Rust>::_hash_key(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_14_to_ufile_upath(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::to_file_path(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_6_scheme(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::scheme(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_8_username(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::username(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_8_password(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::password(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_4_host(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res =
                <crate::url::Url as crate::bindings::url::Url::Rust>::host(&*this_arc, &mut gc);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_4_port(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::port(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_24_port_uor_uknown_udefault(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::port_or_known_default(
                    &*this_arc,
                )
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_6_origin(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res =
                <crate::url::Url as crate::bindings::url::Url::Rust>::origin(&*this_arc, &mut gc);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_4_path(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::path(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_14_path_usegments(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::path_segments(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_5_query(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::query(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_8_fragment(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::fragment(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_19_cannot_ube_ua_ubase(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::cannot_be_a_base(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_7_as_ustr(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = {
                let _native = __glue::NativeGuard::enter(ctx);
                <crate::url::Url as crate::bindings::url::Url::Rust>::as_str(&*this_arc)
            };
            __glue::write_owned(ctx, out, res);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_12_with_uscheme(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_scheme(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_14_with_uusername(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_username(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_14_with_upassword(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root_opt(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_password(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_10_with_uhost(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root_opt(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_host(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_10_with_uport(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_port(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_10_with_upath(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_path(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_11_with_uquery(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root_opt(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_query(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_url_3_Url_14_with_ufragment(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::url::Url> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = __glue::root_opt(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::url::Url as crate::bindings::url::Url::Rust>::with_fragment(
                &*this_arc, &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
