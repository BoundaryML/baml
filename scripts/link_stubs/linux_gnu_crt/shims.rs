//! Functions that glibc 2.17 / 2.28 and gcc supply as static code rather than as
//! shared library exports, so no stub can name a library for them.
//!
//! Before glibc 2.33 the `stat` family is not exported: a program links static
//! wrappers around the versioned `__xstat` family, which every later glibc still
//! exports. On AArch64, gcc's `__clear_cache` comes from libgcc.
//!
//! The musl sysroot for AArch64 also takes `__clear_cache` from here.
//!
//! Written for BAML from the public prototypes and the Arm Architecture
//! Reference Manual's cache maintenance sequence; not derived from glibc or gcc.
//! Every symbol is hidden so an output never exports or interposes one.
#![no_std]

/// `stat(path, buf)` calls `__xstat(_STAT_VER, path, buf)`; `_STAT_VER` is 1 on
/// x86-64 and 0 on AArch64.
macro_rules! stat_shim {
    ($name:literal, $target:literal) => {
        #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
        core::arch::global_asm!(
            concat!(".section .text.", $name, ",\"ax\",@progbits"),
            concat!(".globl ", $name),
            concat!(".hidden ", $name),
            concat!(".type ", $name, ",@function"),
            concat!($name, ":"),
            ".cfi_startproc",
            "mov rdx, rsi",
            "mov rsi, rdi",
            "mov edi, 1",
            concat!("jmp [rip + ", $target, "@GOTPCREL]"),
            ".cfi_endproc",
            concat!(".size ", $name, ", . - ", $name),
            ".text",
        );
        #[cfg(all(target_env = "gnu", target_arch = "aarch64"))]
        core::arch::global_asm!(
            concat!(".section .text.", $name, ",\"ax\",@progbits"),
            concat!(".globl ", $name),
            concat!(".hidden ", $name),
            concat!(".type ", $name, ",%function"),
            ".p2align 2",
            concat!($name, ":"),
            ".cfi_startproc",
            "mov x2, x1",
            "mov x1, x0",
            "mov w0, #0",
            concat!("b ", $target),
            ".cfi_endproc",
            concat!(".size ", $name, ", . - ", $name),
            ".text",
        );
    };
}

/// `fstatat(fd, path, buf, flags)` calls
/// `__fxstatat(_STAT_VER, fd, path, buf, flags)`.
macro_rules! fstatat_shim {
    ($name:literal, $target:literal) => {
        #[cfg(all(target_env = "gnu", target_arch = "x86_64"))]
        core::arch::global_asm!(
            concat!(".section .text.", $name, ",\"ax\",@progbits"),
            concat!(".globl ", $name),
            concat!(".hidden ", $name),
            concat!(".type ", $name, ",@function"),
            concat!($name, ":"),
            ".cfi_startproc",
            "mov r8d, ecx",
            "mov rcx, rdx",
            "mov rdx, rsi",
            "mov esi, edi",
            "mov edi, 1",
            concat!("jmp [rip + ", $target, "@GOTPCREL]"),
            ".cfi_endproc",
            concat!(".size ", $name, ", . - ", $name),
            ".text",
        );
        #[cfg(all(target_env = "gnu", target_arch = "aarch64"))]
        core::arch::global_asm!(
            concat!(".section .text.", $name, ",\"ax\",@progbits"),
            concat!(".globl ", $name),
            concat!(".hidden ", $name),
            concat!(".type ", $name, ",%function"),
            ".p2align 2",
            concat!($name, ":"),
            ".cfi_startproc",
            "mov w4, w3",
            "mov x3, x2",
            "mov x2, x1",
            "mov w1, w0",
            "mov w0, #0",
            concat!("b ", $target),
            ".cfi_endproc",
            concat!(".size ", $name, ", . - ", $name),
            ".text",
        );
    };
}

stat_shim!("stat", "__xstat");
stat_shim!("stat64", "__xstat64");
stat_shim!("fstat", "__fxstat");
stat_shim!("fstat64", "__fxstat64");
stat_shim!("lstat", "__lxstat");
stat_shim!("lstat64", "__lxstat64");
fstatat_shim!("fstatat", "__fxstatat");
fstatat_shim!("fstatat64", "__fxstatat64");

// `__clear_cache(begin, end)`: clean the data cache to the point of unification,
// then invalidate the instruction cache, one line at a time. CTR_EL0 holds the
// line sizes as log2 of 4-byte words, and its IDC (bit 28) and DIC (bit 29) flags
// say when either half is unnecessary.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    ".section .text.__clear_cache,\"ax\",@progbits",
    ".globl __clear_cache",
    ".hidden __clear_cache",
    ".type __clear_cache,%function",
    ".p2align 2",
    "__clear_cache:",
    ".cfi_startproc",
    "mrs x2, ctr_el0",
    "mov w3, #4",
    "tbnz w2, #28, 3f",
    "ubfx w4, w2, #16, #4",
    "lsl w4, w3, w4",
    "sub x5, x4, #1",
    "bic x5, x0, x5",
    "2:",
    "cmp x5, x1",
    "b.hs 3f",
    "dc cvau, x5",
    "add x5, x5, x4",
    "b 2b",
    "3:",
    "dsb ish",
    "tbnz w2, #29, 5f",
    "and w4, w2, #15",
    "lsl w4, w3, w4",
    "sub x5, x4, #1",
    "bic x5, x0, x5",
    "4:",
    "cmp x5, x1",
    "b.hs 6f",
    "ic ivau, x5",
    "add x5, x5, x4",
    "b 4b",
    "6:",
    "dsb ish",
    "5:",
    "isb",
    "ret",
    ".cfi_endproc",
    ".size __clear_cache, . - __clear_cache",
    ".text",
);
