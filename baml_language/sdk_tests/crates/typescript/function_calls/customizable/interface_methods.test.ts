import "./baml_sdk/index.js";
import * as net from "node:net";
import { describe, expect, it } from "vitest";
import * as typed from "./baml_sdk/interface_methods/index.js";

// Methods of interface implementations, called from the host (native back
// end). BAML's rule for `obj.method()` decides the host class: a name one
// interface gives is a plain method; a name the class's own body also has,
// or that two interfaces give, is reached through `obj.upcast(Interface)`,
// BAML's `obj.upcast<Interface>()`. The default back end's bridge does not
// call them, and its classes have neither, so the module is read untyped
// here (the native SDK's types are checked by tsc on its own).
const ns: any = typed;
const native = typeof ns.Cat?.prototype?.upcast === "function" || "upcast" in new ns.Cat({ name: "x" });

describe.skipIf(!native)("function_calls — interface methods", async () => {
  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_plain_method", async () => {
    const cat = new ns.Cat({ name: "tom" });
    expect(await cat.speak()).toBe("meow tom");
    expect(await cat.speak()).toBe("meow tom");
  });

  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_default_method", async () => {
    // `greet` is `Animal`'s default; `Cat` does not write it.
    expect(await new ns.Cat({ name: "tom" }).greet("ann")).toBe("hello ann, meow tom");
    // `Cyborg` writes its own `greet`.
    expect(await new ns.Cyborg({ id: 7 }).greet("ann")).toBe("cyborg greets ann");
  });

  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_own_method_keeps_the_plain_name", async () => {
    const dog = new ns.Dog({ name: "rex" });
    expect(await dog.speak()).toBe("own rex");
    const view = dog.upcast(ns.Animal);
    expect(await view.speak()).toBe("woof rex");
    expect(await view.greet("ann")).toBe("hello ann, woof rex");
  });

  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_two_interfaces_clash", async () => {
    const cyborg = new ns.Cyborg({ id: 7 });
    // BAML rejects `cyborg.speak()`: no plain method.
    expect(cyborg.speak).toBeUndefined();
    expect(cyborg.speak_sync).toBeUndefined();
    expect(await cyborg.upcast(ns.Animal).speak()).toBe("animal 7");
    expect(await cyborg.upcast(ns.Robot).speak()).toBe("beep 7");
    expect(await cyborg.upcast(ns.Robot).speak()).toBe("beep 7");
  });

  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_generic_interface_at_two_arguments", async () => {
    const num = new ns.Num({ n: 4 });
    expect(num.into).toBeUndefined();
    expect(await num.upcast(ns.Into, "string").into()).toBe("n=4");
    expect(await num.upcast(ns.Into, "int").into()).toBe(40);
  });

  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_upcast_refuses_another_interface", () => {
    expect(() => new ns.Cat({ name: "tom" }).upcast(ns.Robot)).toThrow(/does not implement/);
    expect(() => new ns.Cat({ name: "tom" }).upcast({})).toThrow(/BAML interface/);
  });

  // SDK_PARITY_LINT(skip): interface methods run on the native back end in Rust, Go, Python and TypeScript (review/interface-methods.md)
  it("interface_methods_tcp_stream_read_write", async () => {
    // `read` comes from `TcpStream`'s `baml.io.Read` block, `write` is the
    // default of `baml.io.Write`. Async calls: the server runs on this
    // event loop.
    const received: Buffer[] = [];
    const server = net.createServer((conn) => {
      conn.once("data", (d) => {
        received.push(d);
        conn.end("pong");
      });
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const port = (server.address() as net.AddressInfo).port;
    try {
      const stream = await ns.tcp_open(`127.0.0.1:${port}`);
      expect(await stream.write("ping")).toBe(4);
      expect(Buffer.from(await stream.read(16)).toString()).toBe("pong");
    } finally {
      server.close();
    }
    expect(Buffer.concat(received).toString()).toBe("ping");
  });
});
