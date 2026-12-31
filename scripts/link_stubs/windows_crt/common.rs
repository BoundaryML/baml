//! The parts of the Windows C runtime that every BAML binary needs as real code
//! or data in the image, so that no import library can provide them.
//!
//! Written for BAML from Microsoft's public documentation of the x64 and ARM64
//! ABIs and of the PE format. Nothing here is copied from the Visual C++
//! runtime sources or libraries.

#![no_std]
#![allow(non_upper_case_globals)]

use core::{ffi::c_void, ptr::null_mut};

#[repr(transparent)]
pub struct Shared<T>(T);
// SAFETY: these are only read, by the loader or by startup, before threads exist.
unsafe impl<T> Sync for Shared<T> {}

type Pointer = Shared<*const c_void>;
const NULL: Pointer = Shared(core::ptr::null());

// The linker sorts `.CRT$X..` by suffix, so each `A`/`Z` pair brackets the
// initializers (`XI`, `XC`) and thread callbacks (`XL`) from all other objects.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".CRT$XIA")]
static __baml_xi_a: Pointer = NULL;
#[unsafe(no_mangle)]
#[unsafe(link_section = ".CRT$XIZ")]
static __baml_xi_z: Pointer = NULL;
#[unsafe(no_mangle)]
#[unsafe(link_section = ".CRT$XCA")]
static __baml_xc_a: Pointer = NULL;
#[unsafe(no_mangle)]
#[unsafe(link_section = ".CRT$XCZ")]
static __baml_xc_z: Pointer = NULL;
#[used]
#[unsafe(link_section = ".CRT$XLA")]
static XL_A: Pointer = NULL;
#[used]
#[unsafe(link_section = ".CRT$XLZ")]
static XL_Z: Pointer = NULL;

#[used]
#[unsafe(link_section = ".tls")]
static mut TLS_START: u64 = 0;
#[used]
#[unsafe(link_section = ".tls$ZZZ")]
static mut TLS_END: u64 = 0;

#[unsafe(no_mangle)]
static mut _tls_index: u32 = 0;

/// `IMAGE_TLS_DIRECTORY64`. The linker finds it by name.
#[repr(C)]
pub struct TlsDirectory {
    raw_data_start: *const u64,
    raw_data_end: *const u64,
    index: *const u32,
    callbacks: *const Pointer,
    zero_fill: u32,
    characteristics: u32,
}

#[unsafe(no_mangle)]
static _tls_used: Shared<TlsDirectory> = Shared(TlsDirectory {
    raw_data_start: &raw const TLS_START,
    raw_data_end: &raw const TLS_END,
    index: &raw const _tls_index,
    callbacks: (&raw const XL_A).wrapping_add(1),
    zero_fill: 0,
    characteristics: 0,
});

/// Referenced by every object that uses floating point.
#[unsafe(no_mangle)]
static _fltused: i32 = 0x9875;

/// The vtable of C++ `type_info`. Rust's panic type descriptors point at it, and
/// the unwinder compares descriptors by name, so only its address is used.
#[unsafe(export_name = "??_7type_info@@6B@")]
static TYPE_INFO_VTABLE: Pointer = NULL;

/// Which vector instructions MSVC-compiled C may use beyond the baseline.
/// 1 is SSE2, which every x64 processor has.
#[cfg(target_arch = "x86_64")]
#[unsafe(no_mangle)]
static __isa_available: i32 = 1;

#[unsafe(no_mangle)]
static mut __security_cookie: u64 = 0x2B99_2DDF_A232;

/// Exit handlers of a DLL, which run when it unloads. An executable's go to the
/// process-wide list in ucrtbase.
#[repr(C)]
struct OnExitTable([*mut c_void; 3]);
static mut DLL_EXIT_TABLE: OnExitTable = OnExitTable([null_mut(); 3]);
static mut IS_DLL: bool = false;

unsafe extern "C" {
    fn ProcessPrng(data: *mut u8, len: usize) -> i32;
    fn _crt_atexit(callback: *const c_void) -> i32;
    fn _initialize_onexit_table(table: *mut OnExitTable) -> i32;
    fn _register_onexit_function(table: *mut OnExitTable, callback: *const c_void) -> i32;
    fn _execute_onexit_table(table: *mut OnExitTable) -> i32;
}

/// Must stay free of stack-cookie checks of its own; rustc emits none.
#[unsafe(no_mangle)]
unsafe extern "C" fn __baml_init_cookie() {
    let mut cookie = 0u64;
    unsafe {
        ProcessPrng((&raw mut cookie).cast(), 8);
        // Like Microsoft's: the top 16 bits are zero, which stops string overruns.
        __security_cookie = (cookie & 0xFFFF_FFFF_FFFF) | 1;
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __baml_init_dll_exit_table() -> i32 {
    unsafe {
        IS_DLL = true;
        _initialize_onexit_table(&raw mut DLL_EXIT_TABLE)
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __baml_run_dll_exit_table() {
    unsafe { _execute_onexit_table(&raw mut DLL_EXIT_TABLE) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn atexit(callback: *const c_void) -> i32 {
    unsafe {
        if IS_DLL {
            _register_onexit_function(&raw mut DLL_EXIT_TABLE, callback)
        } else {
            _crt_atexit(callback)
        }
    }
}

/// Exception handler of C functions with a stack cookie and no `__try`. It has
/// nothing to clean up, so the search goes on (`ExceptionContinueSearch`).
/// Microsoft's version also checks the cookie here; ours is checked only when
/// the function returns.
#[cfg(target_arch = "x86_64")]
#[unsafe(no_mangle)]
extern "C" fn __GSHandlerCheck() -> i32 {
    1
}

// `__security_check_cookie` takes the cookie in rcx and must leave every other
// register alone. `__chkstk` takes the frame size in rax, touches each page from
// the current one down to the new stack top, and preserves all registers.
// `int 0x29` is `__fastfail`; 2 is FAST_FAIL_STACK_COOKIE_CHECK_FAILURE and 8 is
// FAST_FAIL_RANGE_CHECK_FAILURE.
#[cfg(target_arch = "x86_64")]
core::arch::global_asm!(
    ".globl __security_check_cookie",
    "__security_check_cookie:",
    "cmp rcx, qword ptr [rip + __security_cookie]",
    "jne 1f",
    "ret",
    "1: mov ecx, 2",
    "int 0x29",
    ".globl __report_rangecheckfailure",
    "__report_rangecheckfailure:",
    "mov ecx, 8",
    "int 0x29",
    ".globl __chkstk",
    ".seh_proc __chkstk",
    "__chkstk:",
    "push r10",
    ".seh_pushreg r10",
    "push r11",
    ".seh_pushreg r11",
    ".seh_endprologue",
    "lea r10, [rsp + 24]",
    "xor r11d, r11d",
    "sub r10, rax",
    "cmovb r10, r11",
    "lea r11, [rsp + 24]",
    "and r10, -4096",
    "and r11, -4096",
    "2: cmp r11, r10",
    "jbe 3f",
    "sub r11, 4096",
    "test byte ptr [r11], 0",
    "jmp 2b",
    "3: pop r11",
    "pop r10",
    "ret",
    ".seh_endproc",
);

// On ARM64 the cookie is in x0. `__chkstk` takes the frame size divided by 16 in
// x15 and may change only x16 and x17. `brk #0xf003` is `__fastfail`.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".globl __security_check_cookie",
    ".p2align 2",
    "__security_check_cookie:",
    "adrp x16, __security_cookie",
    "ldr x16, [x16, :lo12:__security_cookie]",
    "cmp x0, x16",
    "b.ne 1f",
    "ret",
    "1: mov w0, #2",
    "brk #0xf003",
    ".globl __chkstk",
    ".p2align 2",
    "__chkstk:",
    "subs x16, sp, x15, uxtx #4",
    "csel x16, xzr, x16, lo",
    "and x16, x16, #-4096",
    "mov x17, sp",
    "and x17, x17, #-4096",
    "2: cmp x17, x16",
    "b.ls 3f",
    "sub x17, x17, #4096",
    "ldr xzr, [x17]",
    "b 2b",
    "3: ret",
);
