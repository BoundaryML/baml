//! Native C-ABI implementations for `baml.path` stdlib functions.

use std::{
    ffi::c_void,
    path::{Path, PathBuf},
};

use baml_heap2_types::Value;
use bex2_heap::OSWorker;

use super::{
    arg, read_str_opt, read_str_owned, read_string_array, start_ready_async, throw_baml_error,
};

#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_path_4_join")]
pub unsafe extern "C" fn path_join(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let parts = unsafe { read_string_array(arg(argv, 0)) };
    unsafe {
        start_ready_async(worker, move |w| {
            let joined: PathBuf = parts.iter().collect();
            let text = joined.to_string_lossy();
            Ok(w.alloc_string(&text))
        })
    }
}

#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_path_6_parent")]
pub unsafe extern "C" fn path_parent(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let path = unsafe { read_str_owned(arg(argv, 0)) };
    unsafe {
        start_ready_async(worker, move |w| {
            Ok(Path::new(&path)
                .parent()
                .map_or(Value::NULL, |p| w.alloc_string(&p.to_string_lossy())))
        })
    }
}

#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_path_12_is_uabsolute")]
pub unsafe extern "C" fn path_is_absolute(
    worker: *mut OSWorker,
    argv: *const Value,
) -> *mut c_void {
    let path = unsafe { read_str_owned(arg(argv, 0)) };
    let is_abs = Path::new(&path).is_absolute();
    unsafe { start_ready_async(worker, move |_w| Ok(Value::bool(is_abs))) }
}

#[unsafe(export_name = "__baml_rust_F_4_baml_1_4_path_10__uabsolute")]
pub unsafe extern "C" fn path_absolute(worker: *mut OSWorker, argv: *const Value) -> *mut c_void {
    let path = unsafe { read_str_owned(arg(argv, 0)) };
    let base = unsafe { read_str_opt(arg(argv, 1)) };
    unsafe {
        start_ready_async(worker, move |w| {
            let base_dir = match base {
                Some(b) => PathBuf::from(b),
                None => match std::env::current_dir() {
                    Ok(dir) => dir,
                    Err(e) => {
                        throw_baml_error(w, "errors.Io", &e.to_string());
                        return Err(());
                    }
                },
            };
            let mut expanded = PathBuf::from(&path);
            if expanded == Path::new("~") || expanded.starts_with("~/") {
                if let Some(home) =
                    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
                {
                    expanded = PathBuf::from(home)
                        .join(expanded.strip_prefix("~").unwrap_or(Path::new("")));
                }
            }
            match std::path::absolute(base_dir.join(expanded)) {
                Ok(abs) => match abs.to_str() {
                    Some(text) => Ok(w.alloc_string(text)),
                    None => {
                        throw_baml_error(w, "errors.Io", "Path is not valid UTF-8");
                        Err(())
                    }
                },
                Err(e) => {
                    throw_baml_error(w, "errors.Io", &e.to_string());
                    Err(())
                }
            }
        })
    }
}
