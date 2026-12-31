//! Entry point of a console executable: sets up ucrtbase, runs the image's
//! initializers, then calls `main`. Written for BAML; see `common.rs`.

#![no_std]

use core::ffi::{c_char, c_int, c_void};

const CONSOLE_APP: c_int = 1;
const ARGV_UNEXPANDED: c_int = 1;
const EXIT_INIT_FAILED: c_int = 255;

unsafe extern "C" {
    static __baml_xi_a: *const c_void;
    static __baml_xi_z: *const c_void;
    static __baml_xc_a: *const c_void;
    static __baml_xc_z: *const c_void;
    fn __baml_init_cookie();

    fn _set_app_type(kind: c_int);
    fn _configure_narrow_argv(mode: c_int) -> c_int;
    fn _initialize_narrow_environment() -> c_int;
    fn _get_initial_narrow_environment() -> *mut *mut c_char;
    fn __p___argc() -> *mut c_int;
    fn __p___argv() -> *mut *mut *mut c_char;
    fn _initterm_e(first: *const *const c_void, last: *const *const c_void) -> c_int;
    fn _initterm(first: *const *const c_void, last: *const *const c_void);
    fn exit(code: c_int) -> !;
    fn _exit(code: c_int) -> !;

    fn main(argc: c_int, argv: *mut *mut c_char, envp: *mut *mut c_char) -> c_int;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn mainCRTStartup() -> ! {
    unsafe {
        __baml_init_cookie();
        _set_app_type(CONSOLE_APP);
        if _configure_narrow_argv(ARGV_UNEXPANDED) != 0
            || _initialize_narrow_environment() != 0
            || _initterm_e(&raw const __baml_xi_a, &raw const __baml_xi_z) != 0
        {
            _exit(EXIT_INIT_FAILED);
        }
        _initterm(&raw const __baml_xc_a, &raw const __baml_xc_z);
        exit(main(
            *__p___argc(),
            *__p___argv(),
            _get_initial_narrow_environment(),
        ))
    }
}
