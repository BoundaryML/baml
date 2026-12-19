use std::{
    alloc::{Layout, handle_alloc_error},
    io,
    ptr::NonNull,
};

use crate::space::os_page_size;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Protection {
    Read,
    ReadExecute,
}

pub(super) fn map(len: usize) -> NonNull<u8> {
    debug_assert!(len != 0 && len.is_multiple_of(os_page_size()));
    imp::map(len).unwrap_or_else(|| {
        let layout = Layout::from_size_align(len.min(isize::MAX as usize), os_page_size())
            .unwrap_or_else(|_| unreachable!("a page size is a valid alignment"));
        handle_alloc_error(layout)
    })
}

pub(super) unsafe fn unmap(base: NonNull<u8>, len: usize) {
    unsafe { imp::unmap(base, len) }
}

pub(super) unsafe fn protect(
    addr: NonNull<u8>,
    len: usize,
    protection: Protection,
) -> io::Result<()> {
    unsafe { imp::protect(addr, len, protection) }
}

pub(super) unsafe fn flush_instruction_cache(addr: NonNull<u8>, len: usize) -> io::Result<()> {
    unsafe { imp::flush_instruction_cache(addr, len) }
}

#[cfg(unix)]
mod imp {
    use std::{
        ffi::{c_int, c_void},
        io,
        ptr::NonNull,
    };

    use super::Protection;

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
        fn mprotect(addr: *mut c_void, len: usize, prot: c_int) -> c_int;
    }

    const PROT_READ: c_int = 0x1;
    const PROT_WRITE: c_int = 0x2;
    const PROT_EXEC: c_int = 0x4;
    const MAP_PRIVATE: c_int = 0x0002;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd",
        target_os = "dragonfly"
    ))]
    const MAP_ANON: c_int = 0x1000;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    const MAP_ANON: c_int = 0x0020;

    pub(super) fn map(len: usize) -> Option<NonNull<u8>> {
        let base = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANON,
                -1,
                0,
            )
        };
        if base.addr() == usize::MAX {
            return None;
        }
        NonNull::new(base.cast::<u8>())
    }

    pub(super) unsafe fn unmap(base: NonNull<u8>, len: usize) {
        let result = unsafe { munmap(base.as_ptr().cast::<c_void>(), len) };
        debug_assert_eq!(result, 0, "munmap of a package arena failed");
    }

    pub(super) unsafe fn protect(
        addr: NonNull<u8>,
        len: usize,
        protection: Protection,
    ) -> io::Result<()> {
        let prot = match protection {
            Protection::Read => PROT_READ,
            Protection::ReadExecute => PROT_READ | PROT_EXEC,
        };
        if unsafe { mprotect(addr.as_ptr().cast::<c_void>(), len, prot) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every architecture's flush shares one signature, and some can fail"
    )]
    pub(super) unsafe fn flush_instruction_cache(
        _addr: NonNull<u8>,
        _len: usize,
    ) -> io::Result<()> {
        Ok(())
    }

    #[cfg(all(target_arch = "aarch64", target_vendor = "apple"))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every architecture's flush shares one signature, and some can fail"
    )]
    pub(super) unsafe fn flush_instruction_cache(addr: NonNull<u8>, len: usize) -> io::Result<()> {
        unsafe extern "C" {
            fn sys_icache_invalidate(start: *mut c_void, len: usize);
        }
        unsafe { sys_icache_invalidate(addr.as_ptr().cast::<c_void>(), len) };
        Ok(())
    }

    #[cfg(all(target_arch = "aarch64", not(target_vendor = "apple")))]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every architecture's flush shares one signature, and some can fail"
    )]
    pub(super) unsafe fn flush_instruction_cache(addr: NonNull<u8>, len: usize) -> io::Result<()> {
        unsafe extern "C" {
            fn __clear_cache(start: *mut c_void, end: *mut c_void);
        }
        let start = addr.as_ptr().cast::<c_void>();
        unsafe { __clear_cache(start, start.byte_add(len)) };
        Ok(())
    }

    #[cfg(not(any(target_arch = "x86_64", target_arch = "x86", target_arch = "aarch64")))]
    pub(super) unsafe fn flush_instruction_cache(
        _addr: NonNull<u8>,
        _len: usize,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "grafting machine code is not implemented for this processor architecture",
        ))
    }
}

#[cfg(windows)]
mod imp {
    use std::{ffi::c_void, io, ptr::NonNull};

    use super::Protection;

    unsafe extern "system" {
        fn VirtualAlloc(
            lp_address: *mut c_void,
            dw_size: usize,
            fl_allocation_type: u32,
            fl_protect: u32,
        ) -> *mut c_void;
        fn VirtualFree(lp_address: *mut c_void, dw_size: usize, dw_free_type: u32) -> i32;
        fn VirtualProtect(
            lp_address: *mut c_void,
            dw_size: usize,
            fl_new_protect: u32,
            lpfl_old_protect: *mut u32,
        ) -> i32;
        fn GetCurrentProcess() -> *mut c_void;
        fn FlushInstructionCache(
            h_process: *mut c_void,
            lp_base_address: *const c_void,
            dw_size: usize,
        ) -> i32;
    }

    const MEM_COMMIT: u32 = 0x0000_1000;
    const MEM_RESERVE: u32 = 0x0000_2000;
    const MEM_RELEASE: u32 = 0x0000_8000;
    const PAGE_READONLY: u32 = 0x02;
    const PAGE_READWRITE: u32 = 0x04;
    const PAGE_EXECUTE_READ: u32 = 0x20;

    pub(super) fn map(len: usize) -> Option<NonNull<u8>> {
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null_mut(),
                len,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_READWRITE,
            )
        };
        NonNull::new(base.cast::<u8>())
    }

    pub(super) unsafe fn unmap(base: NonNull<u8>, _len: usize) {
        let result = unsafe { VirtualFree(base.as_ptr().cast::<c_void>(), 0, MEM_RELEASE) };
        debug_assert_ne!(result, 0, "VirtualFree of a package arena failed");
    }

    pub(super) unsafe fn protect(
        addr: NonNull<u8>,
        len: usize,
        protection: Protection,
    ) -> io::Result<()> {
        let new_protect = match protection {
            Protection::Read => PAGE_READONLY,
            Protection::ReadExecute => PAGE_EXECUTE_READ,
        };
        let mut old_protect = 0u32;
        let result = unsafe {
            VirtualProtect(
                addr.as_ptr().cast::<c_void>(),
                len,
                new_protect,
                &raw mut old_protect,
            )
        };
        if result != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) unsafe fn flush_instruction_cache(addr: NonNull<u8>, len: usize) -> io::Result<()> {
        let result = unsafe {
            FlushInstructionCache(GetCurrentProcess(), addr.as_ptr().cast::<c_void>(), len)
        };
        if result != 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    use std::{alloc::Layout, io, ptr::NonNull};

    use super::Protection;
    use crate::space::os_page_size;

    fn layout(len: usize) -> Option<Layout> {
        Layout::from_size_align(len, os_page_size()).ok()
    }

    pub(super) fn map(len: usize) -> Option<NonNull<u8>> {
        NonNull::new(unsafe { std::alloc::alloc_zeroed(layout(len)?) })
    }

    pub(super) unsafe fn unmap(base: NonNull<u8>, len: usize) {
        let layout = layout(len).unwrap_or_else(|| unreachable!("the layout `map` allocated"));
        unsafe { std::alloc::dealloc(base.as_ptr(), layout) };
    }

    fn unsupported() -> io::Error {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "grafting machine code is not implemented for this target",
        )
    }

    pub(super) unsafe fn protect(
        _addr: NonNull<u8>,
        _len: usize,
        protection: Protection,
    ) -> io::Result<()> {
        match protection {
            Protection::Read => Ok(()),
            Protection::ReadExecute => Err(unsupported()),
        }
    }

    pub(super) unsafe fn flush_instruction_cache(
        _addr: NonNull<u8>,
        _len: usize,
    ) -> io::Result<()> {
        Err(unsupported())
    }
}
