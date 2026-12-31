//! The OS queue that native event loops on Thread 0 already pump. It carries only "drain the
//! mailbox" requests for `MAIN_THREAD`, so they need no payload.
//!
//! `prepare` runs on Thread 0 before a loop starts, and `post` runs on any thread. Both
//! return whether a drain request can reach the loop.

pub(super) use imp::{post, prepare};

#[cfg(target_os = "macos")]
mod imp {
    use std::{ffi::c_void, ptr};

    unsafe extern "C" {
        static _dispatch_main_q: c_void;
        fn dispatch_async_f(
            queue: *const c_void,
            context: *mut c_void,
            work: unsafe extern "C" fn(*mut c_void),
        );
    }

    unsafe extern "C" fn drain(_context: *mut c_void) {
        crate::os_thread::mailbox::drain_main_thread();
    }

    pub(in crate::os_thread) fn prepare() -> bool {
        true
    }

    pub(in crate::os_thread) fn post() -> bool {
        // SAFETY: `_dispatch_main_q` is libdispatch's main queue, and `drain` ignores its context.
        unsafe { dispatch_async_f(&raw const _dispatch_main_q, ptr::null_mut(), drain) };
        true
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use std::{
        ffi::{CStr, c_char, c_void},
        mem, ptr,
        sync::{
            OnceLock,
            atomic::{AtomicIsize, Ordering},
        },
    };

    const WM_APP: u32 = 0x8000;
    const WM_BAML_OS_THREAD_DRAIN: u32 = WM_APP + 0x42;
    const HWND_MESSAGE: isize = -3;
    const CLASS_NAME: &CStr = c"BamlOsThreadPump";

    type WndProc = unsafe extern "system" fn(isize, u32, usize, isize) -> isize;

    #[repr(C)]
    #[derive(Default)]
    struct WndClassA {
        style: u32,
        lpfn_wnd_proc: Option<WndProc>,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const c_char,
        lpsz_class_name: *const c_char,
    }

    // Only import from `kernel32` (always linked by every Windows executable & `lld-link`);
    // load `user32.dll` lazily only when `enter_loop_async` is actually entered so headless
    // Windows CLI binaries never pull in `user32.lib` or load `user32.dll`.
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleA(lp_module_name: *const c_char) -> isize;
        fn LoadLibraryA(lp_lib_file_name: *const c_char) -> isize;
        fn GetProcAddress(h_module: isize, lp_proc_name: *const c_char) -> *const c_void;
    }

    macro_rules! user32_api {
    ($($field:ident = $symbol:literal: fn($($arg:ty),*) -> $ret:ty;)*) => {
        struct User32Api {
            $($field: unsafe extern "system" fn($($arg),*) -> $ret,)*
        }

        impl User32Api {
            fn load() -> Option<Self> {
                let dll = unsafe { LoadLibraryA(c"user32.dll".as_ptr()) };
                if dll == 0 {
                    return None;
                }
                Some(Self {
                    $($field: {
                        let symbol = unsafe { GetProcAddress(dll, $symbol.as_ptr()) };
                        if symbol.is_null() {
                            return None;
                        }
                        // SAFETY: `symbol` is the user32 function of this name and type.
                        unsafe {
                            mem::transmute::<
                                *const c_void,
                                unsafe extern "system" fn($($arg),*) -> $ret,
                            >(symbol)
                        }
                    },)*
                })
            }
        }
    };
}

    user32_api! {
        register_class = c"RegisterClassA": fn(*const WndClassA) -> u16;
        create_window_ex = c"CreateWindowExA": fn(
            u32, *const c_char, *const c_char, u32, i32, i32, i32, i32,
            isize, isize, isize, *const c_void
        ) -> isize;
        def_window_proc = c"DefWindowProcA": fn(isize, u32, usize, isize) -> isize;
        post_message = c"PostMessageA": fn(isize, u32, usize, isize) -> i32;
    }

    fn user32() -> Option<&'static User32Api> {
        static USER32: OnceLock<Option<User32Api>> = OnceLock::new();
        USER32.get_or_init(User32Api::load).as_ref()
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == WM_BAML_OS_THREAD_DRAIN {
            crate::os_thread::mailbox::drain_main_thread();
            return 0;
        }
        let Some(api) = user32() else {
            return 0;
        };
        unsafe { (api.def_window_proc)(hwnd, msg, wparam, lparam) }
    }

    /// Hidden `HWND_MESSAGE` window owned by Thread 0, or 0 before the first loop.
    static WINDOW: AtomicIsize = AtomicIsize::new(0);

    pub(in crate::os_thread) fn prepare() -> bool {
        if WINDOW.load(Ordering::Acquire) != 0 {
            return true;
        }
        let Some(api) = user32() else {
            return false;
        };
        let h_instance = unsafe { GetModuleHandleA(ptr::null()) };
        let class = WndClassA {
            lpfn_wnd_proc: Some(wnd_proc),
            h_instance,
            lpsz_class_name: CLASS_NAME.as_ptr(),
            ..WndClassA::default()
        };
        // SAFETY: `class` and its name outlive both calls.
        let hwnd = unsafe {
            // Fails harmlessly if an earlier attempt already registered the class.
            (api.register_class)(&raw const class);
            (api.create_window_ex)(
                0,
                CLASS_NAME.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                0,
                h_instance,
                ptr::null(),
            )
        };
        WINDOW.store(hwnd, Ordering::Release);
        hwnd != 0
    }

    pub(in crate::os_thread) fn post() -> bool {
        let hwnd = WINDOW.load(Ordering::Acquire);
        hwnd != 0
            && user32().is_some_and(|api| unsafe {
                (api.post_message)(hwnd, WM_BAML_OS_THREAD_DRAIN, 0, 0) != 0
            })
    }
}

/// Other targets have no such queue, so loops there rely on their custom wake.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod imp {
    pub(in crate::os_thread) fn prepare() -> bool {
        true
    }

    /// Reports success so that the request stays marked as queued and is not repeated.
    pub(in crate::os_thread) fn post() -> bool {
        true
    }
}
