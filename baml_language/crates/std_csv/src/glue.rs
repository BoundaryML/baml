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
impl ::baml_native_rt::RustClassBacking for crate::csv::Record {
    type Marker = crate::bindings::csv::Record::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::csv::_ReaderState {
    type Marker = crate::bindings::csv::_ReaderState::Instance;
}
impl ::baml_native_rt::RustClassBacking for crate::csv::_WriterState {
    type Marker = crate::bindings::csv::_WriterState::Instance;
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_8__ureader(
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
            let val_2 = __glue::take_owned(ctx, __glue::arg(argv, 2usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_reader(
                &mut gc, val_0, val_1, val_2,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_8__uwriter(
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
            let val_2 = __glue::take_owned(ctx, __glue::arg(argv, 2usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_writer(
                &mut gc, val_0, val_1, val_2,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_8__ubuffer(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root_opt(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_buffer(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_19__uvalidate_ucolumns(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 1usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_validate_columns(
                &mut gc, ty_val_0, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_13__utry_udecode(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 2usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_try_decode(
                &mut gc, ty_val_0, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_16__udecode_urecord(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 1usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_decode_record(
                &mut gc, ty_val_0, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_16__ucell_uby_uname(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 2usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_cell_by_name(
                &mut gc, ty_val_0, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_17__ucell_uby_uindex(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 2usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_cell_by_index(
                &mut gc, ty_val_0, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_13__uencode_urow(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 2usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_encode_row(
                &mut gc, ty_val_0, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_14__uencode_urows(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 2usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::root(&mut gc, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_encode_rows(
                &mut gc, ty_val_0, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_F_4_baml_1_3_csv_14__uto_umarkdown(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let ty_val_0 = __glue::root_type(&gc, __glue::arg(argv, 2usize));
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let val_1 = __glue::take_owned(ctx, __glue::arg(argv, 1usize));
            let res = <crate::Natives as crate::bindings::csv::Rust>::_to_markdown(
                &mut gc, ty_val_0, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_7_skipped(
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
                <crate::Natives as crate::bindings::csv::Reader::Rust>::skipped(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_14_skipped_ucount(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Reader::Rust>::skipped_count(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_8_position(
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
                <crate::Natives as crate::bindings::csv::Reader::Rust>::position(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_6__upoll(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Reader::Rust>::_poll(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_15__upoll_uheaders(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Reader::Rust>::_poll_headers(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_6__ufeed(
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
            let res = <crate::Natives as crate::bindings::csv::Reader::Rust>::_feed(
                &mut gc, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_11__ufeed_ueof(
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
                <crate::Natives as crate::bindings::csv::Reader::Rust>::_feed_eof(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_14__umark_uclosed(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Reader::Rust>::_mark_closed(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Reader_17__umark_uexhausted(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Reader::Rust>::_mark_exhausted(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Record_6_fields(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::csv::Record> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::csv::Record as crate::bindings::csv::Record::Rust>::fields(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Record_6_length(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::csv::Record> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::csv::Record as crate::bindings::csv::Record::Rust>::length(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Record_8_position(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::csv::Record> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::csv::Record as crate::bindings::csv::Record::Rust>::position(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Record_7_to_umap(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let this_arc: ::std::sync::Arc<crate::csv::Record> =
                __glue::share_rust_class(__glue::arg(argv, 0usize));
            let res = <crate::csv::Record as crate::bindings::csv::Record::Rust>::to_map(
                &*this_arc, &mut gc,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Writer_16_records_uwritten(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Writer::Rust>::records_written(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Writer_4_text(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Writer::Rust>::text(&mut gc, val_0);
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Writer_16__uencode_urecord(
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
            let res = <crate::Natives as crate::bindings::csv::Writer::Rust>::_encode_record(
                &mut gc, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Writer_16__uencode_uheader(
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
            let res = <crate::Natives as crate::bindings::csv::Writer::Rust>::_encode_header(
                &mut gc, val_0, val_1,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Writer_16__ubytes_uwritten(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Writer::Rust>::_bytes_written(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
#[unsafe(no_mangle)]
pub extern "C" fn __baml_rust_M_4_baml_1_3_csv_6_Writer_14__umark_uclosed(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
    out: *mut RawVal,
) {
    __glue::verify_abi_link();
    unsafe {
        __glue::catch_sync(ctx, out, || {
            let mut gc = __glue::enter_gc(ctx);
            let val_0 = __glue::root(&mut gc, __glue::arg(argv, 0usize));
            let res = <crate::Natives as crate::bindings::csv::Writer::Rust>::_mark_closed(
                &mut gc, val_0,
            );
            __glue::finish_gc_sync(ctx, out, res);
            drop(gc);
        });
    }
}
