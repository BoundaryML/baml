//! Entry point of a DLL (`baml build --shared`): runs the image's initializers
//! on load and its exit handlers on unload. Written for BAML; see `common.rs`.

#![no_std]

use core::ffi::c_void;

const PROCESS_DETACH: u32 = 0;
const PROCESS_ATTACH: u32 = 1;

unsafe extern "C" {
    static __baml_xi_a: *const c_void;
    static __baml_xi_z: *const c_void;
    static __baml_xc_a: *const c_void;
    static __baml_xc_z: *const c_void;
    fn __baml_init_cookie();
    fn __baml_init_dll_exit_table() -> i32;
    fn __baml_run_dll_exit_table();

    fn _initterm_e(first: *const *const c_void, last: *const *const c_void) -> i32;
    fn _initterm(first: *const *const c_void, last: *const *const c_void);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn _DllMainCRTStartup(
    _module: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) -> i32 {
    unsafe {
        match reason {
            PROCESS_ATTACH => {
                __baml_init_cookie();
                if __baml_init_dll_exit_table() != 0
                    || _initterm_e(&raw const __baml_xi_a, &raw const __baml_xi_z) != 0
                {
                    return 0;
                }
                _initterm(&raw const __baml_xc_a, &raw const __baml_xc_z);
            }
            PROCESS_DETACH => __baml_run_dll_exit_table(),
            _ => {}
        }
    }
    1
}
