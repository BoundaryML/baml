"""A hand-written Python host for a BAML library built with
`baml pack --native --shared`. Standard library only (ctypes + asyncio).

The library must export these BAML functions (any extra ones are ignored):

    class Address { street: string, zip: int }
    class Person { name: string, age: int, tags: string[], address: Address, nick: string? }
    function echo_int(x: int) -> int throws never { x }
    function birthday(p: Person) -> Person throws never { ... }
    function nap(ms: int) -> int { baml.sys.sleep(...); ms }
    function apply(f: (int) -> int, x: int) -> int { f(x) }
    function make_adder(n: int) -> (int) -> int throws never { (x: int) -> int { x + n } }

Usage:
    python3 python_ctypes.py LIB              # demo: sync + async calls
    python3 python_ctypes.py LIB bench WHAT S # WHAT = int | person | async; S seconds
"""

import asyncio
import ctypes
import json
import struct
import sys
import time
from dataclasses import dataclass, field
from typing import List, Optional

RETURNED, THREW, PANICKED, EXITED, CANCELLED, TIMED_OUT, REFUSED = range(7)
OK, TOO_SMALL, EMPTY, HOST_CALL = 0, 1, 2, 6
EVENT_FINISHED, EVENT_HOST_CALL, EVENT_HOST_FN_DROPPED, EVENT_UNHANDLED = 1, 2, 3, 4
TARGET_EXPORT, TARGET_CALLABLE = 0, 1


class Result(ctypes.Structure):
    _fields_ = [("call", ctypes.c_uint64), ("status", ctypes.c_uint32),
                ("kind", ctypes.c_uint32), ("len", ctypes.c_uint64),
                ("reply", ctypes.c_uint64), ("host_fn", ctypes.c_uint64)]


class Event(ctypes.Structure):
    _fields_ = [("call", ctypes.c_uint64), ("kind", ctypes.c_uint32),
                ("status", ctypes.c_uint32), ("len", ctypes.c_uint64),
                ("reply", ctypes.c_uint64), ("host_fn", ctypes.c_uint64)]


@dataclass
class Address:
    street: str
    zip: int


@dataclass
class Person:
    name: str
    age: int
    tags: List[str] = field(default_factory=list)
    address: Address = field(default_factory=lambda: Address("", 0))
    nick: Optional[str] = None


# ---- bytes (the format is in the crate README) ------------------------------

def put_str(out: bytearray, s: str) -> None:
    b = s.encode()
    out += struct.pack("<I", len(b)) + b


def put_person(out: bytearray, p: Person) -> None:
    put_str(out, p.name)
    out += struct.pack("<qI", p.age, len(p.tags))
    for t in p.tags:
        put_str(out, t)
    put_str(out, p.address.street)
    out += struct.pack("<q", p.address.zip)
    if p.nick is None:
        out += b"\x00"
    else:
        out += b"\x01"
        put_str(out, p.nick)


class Reader:
    def __init__(self, data: bytes):
        self.data, self.pos = data, 0

    def take(self, n: int) -> bytes:
        b = self.data[self.pos:self.pos + n]
        self.pos += n
        return b

    def i64(self) -> int:
        return struct.unpack("<q", self.take(8))[0]

    def u32(self) -> int:
        return struct.unpack("<I", self.take(4))[0]

    def str(self) -> str:
        return self.take(self.u32()).decode()

    def u64(self) -> int:
        return struct.unpack("<Q", self.take(8))[0]

    def dyn_int(self) -> int:  # a self-describing int (tag 2)
        assert self.take(1) == b"\x02", "expected an int"
        return self.i64()

    def person(self) -> Person:
        name, age = self.str(), self.i64()
        tags = [self.str() for _ in range(self.u32())]
        address = Address(self.str(), self.i64())
        nick = self.str() if self.take(1) == b"\x01" else None
        return Person(name, age, tags, address, nick)


class BamlError(Exception):
    def __init__(self, status: int, data: bytes):
        super().__init__(f"status {status}: {data[:200]!r}")
        self.status, self.data = status, data


# ---- the library -------------------------------------------------------------

class Library:
    def __init__(self, path: str):
        lib = ctypes.CDLL(path)
        lib.baml_lib_init.argtypes = [ctypes.c_void_p, ctypes.c_char_p, ctypes.c_size_t,
                                      ctypes.POINTER(ctypes.c_size_t)]
        lib.baml_lib_describe.restype = ctypes.c_size_t
        lib.baml_lib_describe.argtypes = [ctypes.c_char_p, ctypes.c_size_t]
        lib.baml_lib_call.restype = ctypes.c_uint64
        lib.baml_lib_call.argtypes = [ctypes.c_uint32, ctypes.c_uint64, ctypes.c_char_p,
                                      ctypes.c_size_t, ctypes.c_uint64]
        lib.baml_lib_call_sync.argtypes = [ctypes.c_uint32, ctypes.c_uint64, ctypes.c_char_p,
                                           ctypes.c_size_t, ctypes.c_uint64, ctypes.c_char_p,
                                           ctypes.c_size_t, ctypes.POINTER(Result)]
        lib.baml_lib_take.argtypes = [ctypes.c_uint64, ctypes.c_char_p, ctypes.c_size_t,
                                      ctypes.POINTER(ctypes.c_size_t)]
        lib.baml_lib_next_event.argtypes = [ctypes.POINTER(Event), ctypes.c_char_p, ctypes.c_size_t]
        lib.baml_lib_host_reply.argtypes = [ctypes.c_uint64, ctypes.c_uint32, ctypes.c_char_p,
                                            ctypes.c_size_t]
        lib.baml_lib_reply_sync.argtypes = [ctypes.c_uint64, ctypes.c_uint32, ctypes.c_char_p,
                                            ctypes.c_size_t, ctypes.c_char_p, ctypes.c_size_t,
                                            ctypes.POINTER(Result)]
        lib.baml_lib_release.argtypes = [ctypes.c_uint64]
        err, n = ctypes.create_string_buffer(1024), ctypes.c_size_t()
        if lib.baml_lib_init(None, err, 1024, ctypes.byref(n)) not in (0, 3):
            raise RuntimeError(err.raw[:n.value].decode())
        size = lib.baml_lib_describe(None, 0)
        doc = ctypes.create_string_buffer(size)
        lib.baml_lib_describe(doc, size)
        described = json.loads(doc.raw)
        # This host is written for format 5 (baml_lib.h): refuse any other.
        if described.get("format") != 5:
            raise RuntimeError(f"library format {described.get('format')}, this host reads 5")
        self.ids = {f["name"]: f["id"] for f in described["functions"]}
        self.lib, self.buf = lib, ctypes.create_string_buffer(4096)
        self.pending = {}  # call id -> asyncio.Future
        self.host_fns = {}  # host function id -> Python callable (int -> int here)

    def call_sync(self, name: str, args: bytes, target_kind: int = TARGET_EXPORT,
                  target: Optional[int] = None) -> bytes:
        # Per call: a host function may call into the library again (a nested
        # call_sync) before this call reads its reply id.
        res, buf = Result(), ctypes.create_string_buffer(4096)
        target = self.ids[name] if target is None else target
        rc = self.lib.baml_lib_call_sync(target_kind, target, args, len(args), 0,
                                         buf, len(buf), ctypes.byref(res))
        while True:
            if rc == TOO_SMALL:  # a result, or host call arguments, kept for take
                big = ctypes.create_string_buffer(res.len)
                key = res.reply if res.kind == EVENT_HOST_CALL else res.call
                self.lib.baml_lib_take(key, big, res.len, None)
                data = big.raw
            else:
                data = buf.raw[:res.len]
            if res.kind != EVENT_HOST_CALL:
                break
            # BAML called a host function this thread passed: answer, keep waiting.
            status, answer = self.run_host_fn(res.host_fn, data)
            rc = self.lib.baml_lib_reply_sync(res.reply, status, answer, len(answer),
                                              buf, len(buf), ctypes.byref(res))
        if res.status != RETURNED:
            raise BamlError(res.status, data)
        return data

    def run_host_fn(self, host_fn: int, args: bytes):
        """Runs host function `host_fn` on its arguments (u32 count, then
        self-describing values); returns (reply status, one self-describing value)."""
        r = Reader(args)
        xs = [r.dyn_int() for _ in range(r.u32())]
        try:
            return 0, b"\x02" + struct.pack("<q", self.host_fns[host_fn](*xs))
        except Exception as e:  # thrown in BAML as a string
            msg = str(e).encode()
            return 1, b"\x04" + struct.pack("<I", len(msg)) + msg

    async def call(self, name: str, args: bytes) -> bytes:
        fut = asyncio.get_running_loop().create_future()
        call = self.lib.baml_lib_call(0, self.ids[name], args, len(args), 0)
        if call == 0:
            # Not initialized (or shut down), or invalid arguments: no event will come.
            raise RuntimeError("baml_lib_call refused the call")
        # The event may already be queued; it is read on this same event-loop
        # thread, so it cannot be handled before the future is registered.
        self.pending[call] = fut
        status, data = await fut
        if status != RETURNED:
            raise BamlError(status, data)
        return data

    def on_readable(self) -> None:  # the wake fd is readable: drain the events
        ev = Event()
        while True:
            rc = self.lib.baml_lib_next_event(ctypes.byref(ev), self.buf, len(self.buf))
            if rc == TOO_SMALL:
                self.buf = ctypes.create_string_buffer(ev.len)
                continue
            if rc != OK:
                return
            data = self.buf.raw[:ev.len]
            if ev.kind == EVENT_HOST_CALL:  # an async call needs a host function
                status, answer = self.run_host_fn(ev.host_fn, data)
                self.lib.baml_lib_host_reply(ev.reply, status, answer, len(answer))
                continue
            if ev.kind != EVENT_FINISHED:  # HOST_FN_DROPPED, UNHANDLED: not used here
                continue
            fut = self.pending.pop(ev.call, None)
            if fut is not None and not fut.done():
                fut.set_result((ev.status, data))

    def attach(self, loop: asyncio.AbstractEventLoop) -> None:
        loop.add_reader(self.lib.baml_lib_wake_fd(), self.on_readable)

    # typed wrappers (what generated code would look like)
    def echo_int(self, x: int) -> int:
        return Reader(self.call_sync("echo_int", b"\x01" + struct.pack("<q", x))).i64()

    def birthday(self, p: Person) -> Person:
        out = bytearray(b"\x01")
        put_person(out, p)
        return Reader(self.call_sync("birthday", bytes(out))).person()

    async def nap(self, ms: int) -> int:
        return Reader(await self.call("nap", b"\x01" + struct.pack("<q", ms))).i64()

    def apply(self, f, x: int) -> int:
        """`apply(f, x)` with a Python function as `f` (a host function)."""
        fid = len(self.host_fns) + 1
        self.host_fns[fid] = f
        args = b"\x01\x01" + struct.pack("<Q", fid) + b"\x01" + struct.pack("<q", x)
        return Reader(self.call_sync("apply", args)).i64()

    def make_adder(self, n: int) -> int:
        """Returns a handle to the BAML function value `make_adder(n)`."""
        return Reader(self.call_sync("make_adder", b"\x01" + struct.pack("<q", n))).u64()

    def call_value(self, handle: int, x: int) -> int:
        """Calls a function value by handle: u32 count, then self-describing arguments."""
        args = struct.pack("<I", 1) + b"\x02" + struct.pack("<q", x)
        return Reader(self.call_sync("", args, TARGET_CALLABLE, handle)).dyn_int()


ADA = Person("Ada", 36, ["math", "engines"], Address("12 Main St", 12345), "Countess")


async def demo(lib: Library) -> None:
    lib.attach(asyncio.get_running_loop())
    print("echo_int(41) =", lib.echo_int(41))
    print("birthday(Ada) =", lib.birthday(ADA))
    print("apply(lambda x: x * 3, 14) =", lib.apply(lambda x: x * 3, 14))
    add10 = lib.make_adder(10)
    print("make_adder(10)(5) =", lib.call_value(add10, 5))
    lib.lib.baml_lib_release(add10)
    t = time.perf_counter()
    results = await asyncio.gather(*(lib.nap(50) for _ in range(100)))
    print(f"100 x nap(50) concurrently: {sum(results) // 50} done in {time.perf_counter() - t:.3f}s")


async def bench(lib: Library, what: str, seconds: float) -> None:
    lib.attach(asyncio.get_running_loop())
    args = bytearray(b"\x01")
    put_person(args, ADA)
    one = {"int": lambda: lib.call_sync("echo_int", b"\x01" + struct.pack("<q", 7)),
           "person": lambda: Reader(lib.call_sync("birthday", bytes(args))).person()}.get(what)
    n, t0 = 0, time.perf_counter()
    while time.perf_counter() - t0 < seconds:
        for _ in range(1000):
            if one is not None:
                one()
            else:
                await lib.nap(0)
        n += 1000
    dt = time.perf_counter() - t0
    print(json.dumps({"host": "python", "what": what, "calls": n, "ns_per_call": dt / n * 1e9}))


if __name__ == "__main__":
    library = Library(sys.argv[1])
    if len(sys.argv) > 2 and sys.argv[2] == "bench":
        asyncio.run(bench(library, sys.argv[3], float(sys.argv[4])))
    else:
        asyncio.run(demo(library))
