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
impl ::baml_native_rt::RustClassBacking for crate::fs::File {
    type Marker = crate::bindings::fs::File::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::fs::Lock {
    type Marker = crate::bindings::fs::Lock::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_4_open(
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
            __glue::spawn_owned_async_result_with(
                ctx,
                async move { <crate::Natives as crate::bindings::fs::Rust>::open(val_0, val_1).await },
                |__ctx, __val| {
                    unsafe extern "C" {
                        static __baml_class_4_baml_1_2_fs_4_File: *const u8;
                    }
                    let __rc_val: crate::fs::File = __val;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            __ctx,
                            __baml_class_4_baml_1_2_fs_4_File,
                            __rc_val,
                        )
                    }
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_6_exists(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::exists(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_6_remove(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::remove(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_4_size(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::size(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_4_read(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::read(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_12_write_ubytes(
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
                <crate::Natives as crate::bindings::fs::Rust>::write_bytes(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_9_read_udir(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::read_dir(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_5_mkdir(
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
                <crate::Natives as crate::bindings::fs::Rust>::mkdir(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_11_remove_udir(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::remove_dir(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_16_remove_udir_uall(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::remove_dir_all(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_5_chmod(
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
                <crate::Natives as crate::bindings::fs::Rust>::chmod(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_7_symlink(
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
                <crate::Natives as crate::bindings::fs::Rust>::symlink(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_8_metadata(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::metadata(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_6_rename(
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
                <crate::Natives as crate::bindings::fs::Rust>::rename(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_12_canonicalize(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::canonicalize(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_13_write_uatomic(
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
                <crate::Natives as crate::bindings::fs::Rust>::write_atomic(val_0, val_1).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_15_make_utemp_udir(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 0usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::Natives as crate::bindings::fs::Rust>::make_temp_dir(val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_2_fs_4_lock(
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
            __glue::spawn_owned_async_result_with(
                ctx,
                async move { <crate::Natives as crate::bindings::fs::Rust>::lock(val_0, val_1).await },
                |__ctx, __val| {
                    unsafe extern "C" {
                        static __baml_class_4_baml_1_2_fs_4_Lock: *const u8;
                    }
                    let __rc_val: crate::fs::Lock = __val;
                    unsafe {
                        ::baml_native_rt::__glue::box_rust_class_by_class(
                            __ctx,
                            __baml_class_4_baml_1_2_fs_4_Lock,
                            __rc_val,
                        )
                    }
                },
            )
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_File_6__uread(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::File> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::fs::File as crate::bindings::fs::File::Rust>::_read(&*this_arc, val_0).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_File_7__ubytes(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::File> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::fs::File as crate::bindings::fs::File::Rust>::_bytes(&*this_arc).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_File_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::File> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::fs::File as crate::bindings::fs::File::Rust>::close(&*this_arc).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_File_10_seek_ufrom(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::File> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            let val_1 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 2usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::fs::File as crate::bindings::fs::File::Rust>::seek_from(
                    &*this_arc, val_0, val_1,
                )
                .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_File_13__uwrite_usome(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::File> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let val_0 = unsafe {
                ::baml_native_rt::__glue::__FromRawVal::from_raw(ctx, __glue::arg(argv, 1usize))
            };
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::fs::File as crate::bindings::fs::File::Rust>::_write_some(&*this_arc, val_0)
                    .await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_File_7__uflush(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::File> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async_result(ctx, async move {
                <crate::fs::File as crate::bindings::fs::File::Rust>::_flush(&*this_arc).await
            })
        })
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_2_fs_4_Lock_5_close(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut ::core::ffi::c_void {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_async_start(ctx, || {
            let this_arc: ::std::sync::Arc<crate::fs::Lock> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            __glue::spawn_owned_async(ctx, async move {
                <crate::fs::Lock as crate::bindings::fs::Lock::Rust>::close(&*this_arc).await
            })
        })
    }
}
