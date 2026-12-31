#!/usr/bin/env python3
"""Generate a link-time sysroot for *-unknown-linux-gnu from our own archives.

An ELF linker needs to know only which shared library provides a symbol, and at
which version. "stage" reads the symbols our prebuilt archives import and writes:

* one stub shared library per glibc library: a soname, symbol names and symbol
  versions, with no code. The real library loads at run time.
* "Scrt1.o" and "libbaml_crt.a", assembled from "linux_gnu_crt/": the program
  entry point and the few functions glibc and gcc supply only as static code.
* "libunwind.a", LLVM's unwinder, copied from Rust's musl target. It replaces
  libgcc_s, so linked programs do not need libgcc_s.so.1 installed.
* linker scripts "libc.so" and "libgcc_s.so", so "-lc" and "-lgcc_s" pull in the
  pieces above.

Nothing is copied from glibc or gcc. See "NOTICE" for the provenance shipped with
the output.
"""

import argparse
import os
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path
from typing import Dict, Iterable, List, NamedTuple, Optional, Set, Tuple

CRT_DIR = Path(__file__).resolve().parent / "linux_gnu_crt"
WORKSPACE = Path(__file__).resolve().parents[2] / "baml_language"
RUNTIME_ARCHIVE = "libbex2_runtime.a"

# Raises the floor of a local build, whose archives need the glibc of the machine
# that compiled them. Releases never set it.
FLOOR_ENV = "BAML_LINK_STUBS_GLIBC"

Version = Tuple[int, ...]


class Arch(NamedTuple):
    machine: int
    baseline: Version  # oldest version the architecture's glibc defines
    floor: Version  # oldest glibc we support
    loader: str
    musl_target: str


ARCHES = {
    "x86_64-unknown-linux-gnu": Arch(
        62, (2, 2, 5), (2, 17), "ld-linux-x86-64.so.2", "x86_64-unknown-linux-musl"
    ),
    "aarch64-unknown-linux-gnu": Arch(
        183, (2, 17), (2, 28), "ld-linux-aarch64.so.1", "aarch64-unknown-linux-musl"
    ),
}

LOADER = "loader"

# Library and version of every glibc symbol our archives have been seen to import.
# The names come from our archives; the library and version are where glibc 2.17
# for x86-64 exports the default version of that name, or, for a later addition,
# the version that introduced it. An architecture whose glibc started later (2.17
# on AArch64) exports the older symbols at its first version.
#
# To add one, look it up with "readelf -W --dyn-syms" on the floor's glibc.
SYMBOLS: Dict[str, Dict[str, str]] = {
    LOADER: {
        "2.3": "__tls_get_addr",
    },
    "libc.so.6": {
        "2.2.5": """
            __assert_fail __errno_location __fxstat __fxstat64 __libc_start_main
            __lxstat __lxstat64 __res_init __sysv_signal __xstat __xstat64 _exit
            abort accept alarm bcmp bind bsearch calloc chdir chmod chown chroot
            clearerr close closedir connect dirfd dl_iterate_phdr dup dup2 environ
            execvp exit fchmod fchown fclose fcntl fdatasync feof ferror fflush
            fgets fileno flock fopen fopen64 fork fprintf fputc fputs fread free
            freeaddrinfo fseek fsync ftell ftruncate64 fwrite gai_strerror
            getaddrinfo getcwd getenv gethostname getpeername getpid getppid
            getpwuid_r getsockname getsockopt getuid gnu_get_libc_version ioctl
            isatty kill killpg lchown listen lseek lseek64 madvise malloc memchr
            memcmp memmove memset mkdir mkfifo mmap mmap64 mprotect munmap nanosleep
            open open64 opendir pause perror pipe poll posix_memalign
            posix_spawn_file_actions_adddup2 posix_spawn_file_actions_destroy
            posix_spawn_file_actions_init posix_spawnattr_destroy
            posix_spawnattr_init posix_spawnattr_setflags posix_spawnattr_setpgroup
            posix_spawnattr_setsigdefault pread64 pthread_self pwrite64 qsort read
            readdir64 readlink readv realloc recv recvfrom recvmsg rename rmdir
            sched_yield send sendfile sendmsg sendto setenv setgid setgroups setpgid
            setsid setsockopt setuid shutdown sigaction sigaddset sigaltstack
            sigemptyset signal snprintf socket socketpair sscanf stderr stdin strchr
            strcmp strerror strlen strncmp strnlen strtol strtoul symlink syscall
            sysconf tcgetattr tcsetattr time unlink unsetenv vsnprintf waitid
            waitpid write writev
        """,
        "2.3": "lutimes realpath sendfile64",
        "2.3.2": "epoll_ctl epoll_wait",
        "2.3.4": """
            __fprintf_chk __memcpy_chk __memset_chk __snprintf_chk __vsnprintf_chk
            __xpg_strerror_r sched_getaffinity
        """,
        "2.4": """
            __fxstatat __fxstatat64 __stack_chk_fail fchmodat fdopendir linkat
            mkdirat openat64 renameat unlinkat
        """,
        "2.5": "splice",
        "2.6": "futimens utimensat",
        "2.7": "eventfd",
        "2.9": "epoll_create1 pipe2",
        "2.10": "accept4 preadv pwritev",
        "2.14": "memcpy",
        "2.15": "posix_spawnp",
        "2.16": "getauxval",
        "2.17": "clock_gettime clock_nanosleep",
        "2.18": "__cxa_thread_atexit_impl",
        "2.25": "getrandom",
        "2.27": "copy_file_range",
        "2.28": "statx",
        "2.29": "posix_spawn_file_actions_addchdir_np",
        "2.30": "gettid",
        "2.38": "__isoc23_sscanf __isoc23_strtol __isoc23_strtoul",
        "2.39": "pidfd_getpid pidfd_spawnp",
    },
    "libdl.so.2": {
        "2.2.5": "dladdr dlsym",
    },
    "libm.so.6": {
        "2.2.5": """
            acos acosh asin asinh atan atan2 ceil ceilf cos cosh exp floor floorf
            fma fmaf hypot log log10 log1p log2 nearbyint nearbyintf pow sin sinh
            tan tanh trunc truncf
        """,
    },
    "libpthread.so.0": {
        "2.2.5": """
            pthread_attr_destroy pthread_attr_getguardsize pthread_attr_getstack
            pthread_attr_init pthread_attr_setstacksize pthread_create
            pthread_detach pthread_getattr_np pthread_getspecific pthread_join
            pthread_key_create pthread_key_delete pthread_mutex_lock
            pthread_mutex_unlock pthread_once pthread_rwlock_destroy
            pthread_rwlock_init pthread_rwlock_rdlock pthread_rwlock_tryrdlock
            pthread_rwlock_unlock pthread_rwlock_wrlock pthread_setspecific
            pthread_sigmask
        """,
        "2.12": "pthread_setname_np",
    },
}

DATA_SIZES = {"environ": 8, "stderr": 8, "stdin": 8, "stdout": 8}
# Names for one object. A copy relocation has to move all of them together.
DATA_ALIASES = {"environ": ("__environ", "_environ")}

# Weak imports that glibc never provides; the archives test for them at run time.
OPTIONAL_HOOKS = {
    "OPENSSL_memory_alloc",
    "OPENSSL_memory_free",
    "OPENSSL_memory_get_size",
    "OPENSSL_memory_realloc",
    "posix_spawn_file_actions_addchdir",
    "sdallocx",
}

LINKER_DEFINED = {
    "_GLOBAL_OFFSET_TABLE_",
    "__dso_handle",
    "__init_array_end",
    "__init_array_start",
}

# What the compiler emits into a program's object file: its entry point, the
# tables a "--shared" library's boundary archive reads, and descriptors.
PROGRAM_DEFINED = {
    "baml_boundary_manifest",
    "baml_boundary_manifest_len",
    "baml_export_table",
    "baml_global_count",
    "baml_program_init",
    "baml_stack_maps",
    "baml_unwind_table",
    "main",
}
PROGRAM_DEFINED_PREFIXES = ("__baml_class_", "__baml_enum_")

# C routines Cranelift calls from a program's object file, which is not in any
# archive ("cranelift_module::default_libcall_names").
GENERATED_CODE_IMPORTS = {
    "ceil",
    "ceilf",
    "floor",
    "floorf",
    "fma",
    "fmaf",
    "memcmp",
    "memcpy",
    "memmove",
    "memset",
    "nearbyint",
    "nearbyintf",
    "trunc",
    "truncf",
}


def parse_version(text: str) -> Version:
    return tuple(int(part) for part in text.split("."))


def version_name(version: Version) -> str:
    return "GLIBC_" + ".".join(str(part) for part in version)


def symbol_index(arch: Arch) -> Dict[str, Tuple[str, Version]]:
    index: Dict[str, Tuple[str, Version]] = {}
    for library, versions in SYMBOLS.items():
        soname = arch.loader if library == LOADER else library
        for version, names in versions.items():
            for name in names.split():
                if name in index:
                    raise SystemExit(f"SYMBOLS lists {name} twice")
                index[name] = (soname, max(parse_version(version), arch.baseline))
    return index


# --- Reading our archives ---------------------------------------------------


class Imports(NamedTuple):
    defined: Set[str]
    strong: Set[str]
    weak: Set[str]


def archive_members(data: bytes, source: str) -> Iterable[Tuple[str, bytes]]:
    if data[:8] != b"!<arch>\n":
        raise SystemExit(f"{source} is not a static archive")
    offset, long_names = 8, b""
    while offset < len(data):
        header = data[offset : offset + 60]
        name, size = header[:16].decode().rstrip(), int(header[48:58])
        body = data[offset + 60 : offset + 60 + size]
        offset += 60 + size + (size & 1)
        if name == "//":
            long_names = body
        elif name not in ("/", "/SYM64/"):
            if name.startswith("/"):
                start = int(name[1:])
                name = long_names[start : long_names.index(b"/\n", start)].decode()
            yield name.rstrip("/"), body


def object_symbols(data: bytes, machine: int, source: str) -> Iterable[Tuple[str, bool, bool]]:
    """Yield (name, is_defined, is_weak) for each non-local symbol of an object."""
    if data[:6] != b"\x7fELF\x02\x01" or struct.unpack_from("<H", data, 18)[0] != machine:
        raise SystemExit(f"{source} is not an ELF object for the target")
    table = struct.unpack_from("<Q", data, 40)[0]
    count = struct.unpack_from("<H", data, 60)[0]
    if count == 0:  # more than 0xff00 sections: the count is in section 0
        count = struct.unpack_from("<Q", data, table + 32)[0]
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, table + 64 * i) for i in range(count)]
    for section in sections:
        if section[1] != 2:  # SHT_SYMTAB
            continue
        strings = sections[section[6]][4]
        for offset in range(section[4], section[4] + section[5], 24):
            name, info, _, index = struct.unpack_from("<IBBH", data, offset)
            if info >> 4:
                start = strings + name
                yield data[start : data.index(0, start)].decode(), index != 0, info >> 4 == 2


def read_imports(path: Path, machine: int) -> Imports:
    data = path.read_bytes()
    objects = archive_members(data, str(path)) if data[:4] != b"\x7fELF" else [(path.name, data)]
    imports = Imports(set(), set(), set())
    for member, body in objects:
        # rustc adds a metadata member to some archives; it is not code.
        if member.endswith(".rmeta"):
            continue
        for name, defined, weak in object_symbols(body, machine, f"{path}({member})"):
            (imports.defined if defined else imports.weak if weak else imports.strong).add(name)
    imports.strong.difference_update(imports.defined)
    imports.weak.difference_update(imports.defined, imports.strong)
    return imports


# --- Placing imports --------------------------------------------------------


def place_imports(
    archives: Dict[str, Imports], support: Dict[str, Imports], target: str
) -> Dict[str, Dict[str, Version]]:
    """Map each soname to the symbols it must provide.

    "archives" are ours, each linked with the runtime; "support" is the startup
    code and unwinder that every link can use.
    """
    arch = ARCHES[target]
    if os.environ.get(FLOOR_ENV):
        arch = arch._replace(floor=max(arch.floor, parse_version(os.environ[FLOOR_ENV])))
    index = symbol_index(arch)
    shared = set(archives[RUNTIME_ARCHIVE].defined)
    for imports in support.values():
        shared |= imports.defined

    strong: Dict[str, str] = {}
    weak: Dict[str, str] = {}
    for source, imports in sorted({**archives, **support}.items()):
        for wanted, names in ((strong, imports.strong), (weak, imports.weak)):
            for name in names - shared - LINKER_DEFINED - PROGRAM_DEFINED:
                if not name.startswith(PROGRAM_DEFINED_PREFIXES):
                    wanted.setdefault(name, source)
    for name in GENERATED_CODE_IMPORTS - shared:
        strong.setdefault(name, "compiled BAML code")

    placed: Dict[str, Dict[str, Version]] = {}
    problems = []
    for name, source in sorted({**weak, **strong}.items()):
        if name not in index:
            if name in strong or name not in OPTIONAL_HOOKS:
                problems.append(f"{name} (from {source}): not in SYMBOLS")
            continue
        soname, version = index[name]
        if version > arch.floor:
            # A weak import is null on the floor's glibc, so leave it null
            # everywhere rather than require a newer one.
            if name in strong:
                problems.append(
                    f"{name} (from {source}): needs {version_name(version)}, "
                    f"newer than the supported {version_name(arch.floor)}"
                )
            continue
        for alias in (name, *DATA_ALIASES.get(name, ())):
            placed.setdefault(soname, {})[alias] = version
    if problems:
        raise SystemExit(
            f"cannot place {len(problems)} symbol(s) imported for {target}:\n  "
            + "\n  ".join(problems)
            + "\nAdd each to SYMBOLS in scripts/link_stubs/linux_gnu.py if glibc "
            f"{version_name(arch.floor)[6:]} exports it; otherwise it needs code in "
            "linux_gnu_crt/ or a different import. For a local build that only has to run "
            f"on a newer glibc, set {FLOOR_ENV} to its version, such as 2.39."
        )
    return placed


# --- Writing stub libraries -------------------------------------------------


def elf_hash(name: str) -> int:
    value = 0
    for byte in name.encode():
        value = (value << 4) + byte
        high = value & 0xF0000000
        value = (value ^ (high >> 24)) & ~high
    return value


def align(value: int, to: int) -> int:
    return (value + to - 1) & -to


def write_stub(soname: str, symbols: Dict[str, Version], machine: int) -> bytes:
    """Build an ELF64 shared library that defines "symbols" and contains no code."""
    strings = bytearray(b"\0")
    offsets: Dict[str, int] = {}

    def string(text: str) -> int:
        if text not in offsets:
            offsets[text] = len(strings)
            strings.extend(text.encode() + b"\0")
        return offsets[text]

    versions = sorted(set(symbols.values()))
    names = sorted(symbols)
    functions = [name for name in names if data_owner(name) is None]
    objects = sorted({owner for owner in map(data_owner, names) if owner})

    # Functions and data get distinct addresses in sections with no file content.
    page = 0x10000
    text_address = page
    slots = {name: text_address + 16 * i for i, name in enumerate(functions)}
    text_size = 16 * len(functions)
    bss_address = align(text_address + text_size, page)
    for i, owner in enumerate(objects):
        slots[owner] = bss_address + 16 * i
    bss_size = 16 * len(objects)

    TEXT, BSS = 1, 2
    dynsym = bytearray(24)
    versym = bytearray(2)
    for name in names:
        owner = data_owner(name)
        kind, section = (1, BSS) if owner else (2, TEXT)
        size = DATA_SIZES[owner] if owner else 0
        address = slots[owner or name]
        dynsym += struct.pack("<IBBHQQ", string(name), 1 << 4 | kind, 0, section, address, size)
        versym += struct.pack("<H", versions.index(symbols[name]) + 2)

    # Version 1 is the library itself; the rest are the ones symbols refer to.
    verdef = bytearray()
    nodes = [soname, *map(version_name, versions)]
    for i, node in enumerate(nodes):
        last = i == len(nodes) - 1
        flags = 1 if i == 0 else 0
        verdef += struct.pack("<HHHHIII", 1, flags, i + 1, 1, elf_hash(node), 20, 0 if last else 28)
        verdef += struct.pack("<II", string(node), 0)

    soname_offset = string(soname)
    headers_size = 64 + 3 * 56
    dynsym_offset = align(headers_size, 8)
    versym_offset = dynsym_offset + len(dynsym)
    verdef_offset = align(versym_offset + len(versym), 8)
    dynstr_offset = verdef_offset + len(verdef)
    dynamic_offset = align(dynstr_offset + len(strings), 8)
    dynamic = b"".join(
        struct.pack("<QQ", tag, value)
        for tag, value in (
            (14, soname_offset),  # DT_SONAME
            (5, dynstr_offset),  # DT_STRTAB
            (10, len(strings)),  # DT_STRSZ
            (6, dynsym_offset),  # DT_SYMTAB
            (11, 24),  # DT_SYMENT
            (0x6FFFFFF0, versym_offset),  # DT_VERSYM
            (0x6FFFFFFC, verdef_offset),  # DT_VERDEF
            (0x6FFFFFFD, len(nodes)),  # DT_VERDEFNUM
            (0, 0),
        )
    )
    loaded_size = dynamic_offset + len(dynamic)

    section_names = bytearray(b"\0")
    sections = [bytes(64)]

    def section(name, kind, flags, address, offset, size, link=0, info=0, alignment=1, entry=0):
        sections.append(
            struct.pack(
                "<IIQQQQIIQQ",
                len(section_names), kind, flags, address, offset, size, link, info, alignment, entry,
            )
        )
        section_names.extend(name.encode() + b"\0")

    WRITE, ALLOC, EXEC = 1, 2, 4
    NOBITS, DYNSTR = 8, 6
    section(".text", NOBITS, ALLOC | EXEC, text_address, loaded_size, text_size, alignment=16)
    section(".bss", NOBITS, ALLOC | WRITE, bss_address, loaded_size, bss_size, alignment=16)
    section(".dynsym", 11, ALLOC, dynsym_offset, dynsym_offset, len(dynsym), DYNSTR, 1, 8, 24)
    section(".gnu.version", 0x6FFFFFFF, ALLOC, versym_offset, versym_offset, len(versym), 3, 0, 2, 2)
    section(
        ".gnu.version_d", 0x6FFFFFFD, ALLOC, verdef_offset, verdef_offset, len(verdef),
        DYNSTR, len(nodes), 8,
    )
    section(".dynstr", 3, ALLOC, dynstr_offset, dynstr_offset, len(strings))
    section(".dynamic", 6, ALLOC, dynamic_offset, dynamic_offset, len(dynamic), DYNSTR, 0, 8, 16)
    shstrtab_name = len(section_names)
    section_names.extend(b".shstrtab\0")
    sections.append(
        struct.pack("<IIQQQQIIQQ", shstrtab_name, 3, 0, 0, loaded_size, len(section_names), 0, 0, 1, 0)
    )
    section_offset = align(loaded_size + len(section_names), 8)

    READ_ONLY, READ_WRITE = 4, 6
    header = b"\x7fELF\x02\x01\x01" + bytes(9) + struct.pack(
        "<HHIQQQIHHHHHH",
        3, machine, 1, 0, 64, section_offset, 0, 64, 56, 3, 64, len(sections), len(sections) - 1,
    )
    header += struct.pack("<IIQQQQQQ", 1, READ_ONLY, 0, 0, 0, loaded_size, loaded_size, page)
    header += struct.pack(
        "<IIQQQQQQ", 1, READ_WRITE, 0, bss_address, bss_address, 0, bss_size, page
    )
    header += struct.pack(
        "<IIQQQQQQ",
        2, READ_ONLY, dynamic_offset, dynamic_offset, dynamic_offset, len(dynamic), len(dynamic), 8,
    )

    image = bytearray(section_offset)
    for offset, content in (
        (0, header),
        (dynsym_offset, dynsym),
        (versym_offset, versym),
        (verdef_offset, verdef),
        (dynstr_offset, strings),
        (dynamic_offset, dynamic),
        (loaded_size, section_names),
    ):
        image[offset : offset + len(content)] = content
    return bytes(image) + b"".join(sections)


def data_owner(name: str) -> Optional[str]:
    if name in DATA_SIZES:
        return name
    return next((owner for owner, names in DATA_ALIASES.items() if name in names), None)


# --- Startup code and unwinder ----------------------------------------------


def write_archive(members: Dict[str, bytes], machine: int) -> bytes:
    """Build a static archive with a symbol index and no timestamps or owners."""

    def entry(name: str, body: bytes) -> bytes:
        header = f"{name:<16}{0:<12}{0:<6}{0:<6}{'644':<8}{len(body):<10}`\n".encode()
        return header + body + b"\n" * (len(body) & 1)

    symbols = [
        (name, member)
        for member, body in members.items()
        for name, defined, _ in object_symbols(body, machine, member)
        if defined
    ]
    index_names = b"".join(name.encode() + b"\0" for name, _ in symbols)
    index_size = 4 + 4 * len(symbols) + len(index_names)
    offset = 8 + 60 + index_size + (index_size & 1)
    offsets = {}
    for member, body in members.items():
        offsets[member] = offset
        offset += len(entry(member + "/", body))
    index = struct.pack(">I", len(symbols))
    index += b"".join(struct.pack(">I", offsets[member]) for _, member in symbols) + index_names
    return b"!<arch>\n" + entry("/", index) + b"".join(
        entry(member + "/", body) for member, body in members.items()
    )


def rustc_sysroot() -> Path:
    output = subprocess.run(
        ["rustc", "--print", "sysroot"], cwd=WORKSPACE, check=True, stdout=subprocess.PIPE
    ).stdout
    return Path(output.decode().strip())


def assemble(source: str, target: str) -> bytes:
    with tempfile.TemporaryDirectory() as temporary:
        output = Path(temporary) / "out.o"
        subprocess.run(
            [
                "rustc", "--edition=2021", "--crate-type=lib", "--crate-name=baml_crt",
                "--emit=obj", f"--target={target}", "-Copt-level=2", "-Ccodegen-units=1",
                "-Cpanic=abort", "-Cdebuginfo=0", "-o", str(output), str(CRT_DIR / source),
            ],
            cwd=WORKSPACE,
            check=True,
        )
        return output.read_bytes()


def find_libunwind(target: str) -> Path:
    """LLVM's libunwind as built by Rust for the musl target of the same machine.

    It uses only functions and structures whose ABI glibc shares.
    """
    musl_target = ARCHES[target].musl_target
    path = rustc_sysroot() / "lib/rustlib" / musl_target / "lib/self-contained/libunwind.a"
    if not path.is_file() and shutil.which("rustup"):
        subprocess.run(["rustup", "target", "add", musl_target], cwd=WORKSPACE, check=True)
    if not path.is_file():
        raise SystemExit(f"{path} is missing; run `rustup target add {musl_target}`")
    return path


NOTICE = """\
Link-time files for {target}, generated by scripts/link_stubs/linux_gnu.py in
https://github.com/BoundaryML/baml. No file here is copied from glibc or gcc.

{stubs}
    Stub shared libraries with no code. The symbol names are the ones BAML's own
    archives import; the library and version of each are recorded in the
    generator. The system's real libraries load at run time.
libc.so, libgcc_s.so
    Linker scripts written by the generator.
Scrt1.o, libbaml_crt.a
    Assembled from scripts/link_stubs/linux_gnu_crt/, written for BAML and under
    BAML's license.
libunwind.a
    LLVM libunwind, unmodified, from the {musl_target} target of
    {rustc}.
    License: Apache-2.0 WITH LLVM-exception, included below.

"""


def render_notice(target: str, stubs: Iterable[str]) -> str:
    rustc = subprocess.run(
        ["rustc", "--version"], cwd=WORKSPACE, check=True, stdout=subprocess.PIPE
    ).stdout.decode().strip()
    licenses = rustc_sysroot() / "share/doc/rust/licenses"
    text = NOTICE.format(
        target=target,
        stubs=", ".join(sorted(stubs)),
        musl_target=ARCHES[target].musl_target,
        rustc=rustc,
    )
    for name in ("LLVM-exception.txt", "Apache-2.0.txt"):
        text += f"---- {name}\n\n{(licenses / name).read_text(encoding='utf-8')}\n"
    return text


# --- Entry point ------------------------------------------------------------


def stub_filename(soname: str) -> str:
    """The name "-l" looks for; "libc.so" is the linker script, so libc keeps its soname."""
    if soname == "libc.so.6" or soname.startswith("ld-linux"):
        return soname
    return soname[: soname.index(".so") + 3]


def linker_scripts(stubs: Iterable[str]) -> Dict[str, str]:
    stubs = set(stubs)
    # "-l:" makes the linker look only in its library directories, not in the
    # directory it runs from.
    # libpthread goes first, as a compiler driver orders it: glibc before 2.34
    # exports some functions from both libraries.
    before = ["AS_NEEDED ( -l:libpthread.so )"] if "libpthread.so" in stubs else []
    loader = [f"AS_NEEDED ( -l:{name} )" for name in sorted(stubs) if name.startswith("ld-linux")]
    libc = " ".join([*before, "-l:libc.so.6", "-l:libbaml_crt.a", *loader])
    return {"libc.so": f"GROUP ( {libc} )\n", "libgcc_s.so": "GROUP ( -l:libunwind.a )\n"}


def stage(target: str, lib_dir: Path, out_dir: Path) -> None:
    """Write everything a linker needs besides our archives in lib_dir to out_dir."""
    if target not in ARCHES:
        raise SystemExit(f"no glibc link stubs for {target}")
    arch = ARCHES[target]
    archives = {path.name: read_imports(path, arch.machine) for path in sorted(lib_dir.glob("*.a"))}
    if RUNTIME_ARCHIVE not in archives:
        raise SystemExit(f"{lib_dir} has no {RUNTIME_ARCHIVE}")

    if out_dir.exists():
        shutil.rmtree(out_dir)
    out_dir.mkdir(parents=True)
    (out_dir / "Scrt1.o").write_bytes(assemble("start.rs", target))
    (out_dir / "libbaml_crt.a").write_bytes(
        write_archive({"shims.o": assemble("shims.rs", target)}, arch.machine)
    )
    shutil.copyfile(find_libunwind(target), out_dir / "libunwind.a")
    support = {
        name: read_imports(out_dir / name, arch.machine)
        for name in ("Scrt1.o", "libbaml_crt.a", "libunwind.a")
    }

    stubs = {}
    for soname, symbols in place_imports(archives, support, target).items():
        stubs[stub_filename(soname)] = write_stub(soname, symbols, arch.machine)
    for name, content in stubs.items():
        (out_dir / name).write_bytes(content)
    for name, text in {**linker_scripts(stubs), "NOTICE": render_notice(target, stubs)}.items():
        (out_dir / name).write_bytes(text.encode())
    print(f"staged glibc link stubs for {target} at {out_dir}")


def main() -> None:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--target", required=True, choices=sorted(ARCHES))
    parser.add_argument("--lib-dir", required=True, type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    args = parser.parse_args()
    stage(args.target, args.lib_dir, args.out_dir)


if __name__ == "__main__":
    main()
