# pyright: reportAttributeAccessIssue=false, reportUnknownMemberType=false, reportUnknownVariableType=false
"""Methods of interface implementations, called from the host (native back
end). BAML's rule for `obj.method()` decides the host class: a name one
interface gives is a plain method; a name the class's own body also has, or
that two interfaces give, is reached through `obj.upcast(Interface)`, BAML's
`obj.upcast<Interface>()`. The default back end's bridge does not call them.
"""

import socket
import threading

import pytest
from typing_extensions import assert_type

import baml_sdk  # pyright: ignore[reportUnusedImport] — initializes the BAML runtime
from baml_sdk import interface_methods as ns

if not hasattr(ns.Cat, "upcast"):
    pytest.skip("the default back end's bridge does not call interface methods", allow_module_level=True)

Animal = ns.Animal
Cat = ns.Cat
Cyborg = ns.Cyborg
Dog = ns.Dog
Into = ns.Into
Num = ns.Num
Robot = ns.Robot
tcp_open = ns.tcp_open


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_plain_method():
    cat = Cat(name="tom")
    got = await cat.speak()
    assert got == "meow tom"


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_plain_method_async():
    assert await Cat(name="tom").speak() == "meow tom"


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_default_method():
    # `greet` is `Animal`'s default; `Cat` does not write it.
    assert await Cat(name="tom").greet("ann") == "hello ann, meow tom"
    # `Cyborg` writes its own `greet`.
    assert await Cyborg(id=7).greet("ann") == "cyborg greets ann"


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_own_method_keeps_the_plain_name():
    dog = Dog(name="rex")
    assert await dog.speak() == "own rex"
    view = dog.upcast(Animal)
    assert await view.speak() == "woof rex"
    assert await view.greet("ann") == "hello ann, woof rex"


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_two_interfaces_clash():
    cyborg = Cyborg(id=7)
    # BAML rejects `cyborg.speak()`: no plain method.
    assert not hasattr(cyborg, "speak")
    assert not hasattr(cyborg, "speak_sync")
    assert await cyborg.upcast(Animal).speak() == "animal 7"
    assert await cyborg.upcast(Robot).speak() == "beep 7"


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_view_async():
    assert await Cyborg(id=1).upcast(Robot).speak() == "beep 1"


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_generic_interface_at_two_arguments():
    num = Num(n=4)
    assert not hasattr(num, "into")
    assert await num.upcast(Into["string"]).into() == "n=4"
    assert await num.upcast(Into["int"]).into() == 40
    # A Python type names the argument too.
    assert await num.upcast(Into[int]).into() == 40


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
def test_interface_methods_upcast_refuses_another_interface():
    with pytest.raises(TypeError, match="does not implement"):
        Cat(name="tom").upcast(Robot)
    with pytest.raises(TypeError, match="BAML interface"):
        Cat(name="tom").upcast(str)


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_view_static_type():
    view = Dog(name="rex").upcast(Animal)
    assert_type(await view.speak(), str)


# SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
async def test_interface_methods_tcp_stream_read_write():
    # `read` comes from `TcpStream`'s `baml.io.Read` block, `write` is the
    # default of `baml.io.Write`.
    server = socket.socket()
    server.bind(("127.0.0.1", 0))
    server.listen(1)
    server.settimeout(10)
    port = server.getsockname()[1]
    received: list[bytes] = []

    def serve() -> None:
        conn, _ = server.accept()
        with conn:
            received.append(conn.recv(64))
            conn.sendall(b"pong")

    thread = threading.Thread(target=serve, daemon=True)
    thread.start()
    try:
        stream = await tcp_open(f"127.0.0.1:{port}")
        assert await stream.write("ping") == 4
        assert await stream.read(16) == b"pong"
    finally:
        thread.join(timeout=10)
        server.close()
    assert received == [b"ping"]
