// Deep multi-dependency, cross-namespace, diamond, host-mount, and `$init`
// lifecycle tests for `reflect.Package.compile` shared across Native Cranelift
// and WebAssembly AOT backends.

const HOST_SEED: int = 41

enum HostMode {
    Fast,
    Safe,
}

class HostRecord {
    label: string,
    mode: HostMode,
    score: int,
}

function host_describe(r: HostRecord) -> string throws never {
    let m = match (r.mode) {
        HostMode.Fast => "fast",
        HostMode.Safe => "safe",
    };
    `${r.label}:${m}:${r.score + HOST_SEED}`
}

// ----------------------------------------------------------------------------
// 1. Multi-level transitive chain across nested namespaces (leaf -> mid -> top -> app)
// ----------------------------------------------------------------------------

test "multi-level transitive chain across nested namespaces preserves exact identity" {
    let leaf = reflect.Package.compile({
        "core/models/token.baml": `
            const PREFIX: string = "tok"
            enum Status { Ok, Err }
            class Token {
                id: string,
                status: Status,
            }
            function make_token(n: int) -> Token throws never {
                Token { id: PREFIX + "-" + n.to_string(), status: Status.Ok }
            }
        `,
    });

    let mid = reflect.Package.compile(
        {
            "service/builder.baml": `
                const MID_TAG: string = leaf.core.models.PREFIX + "/mid"
                function build(n: int) -> leaf.core.models.Token throws never {
                    leaf.core.models.make_token(n)
                }
                function is_ok(t: leaf.core.models.Token) -> bool throws never {
                    t.status == leaf.core.models.Status.Ok
                }
            `,
        },
        packages = { "leaf": leaf },
    );

    let top = reflect.Package.compile(
        {
            "api/entry.baml": `
                function issue(n: int) -> string throws never {
                    let t = mid.service.build(n);
                    let ok = mid.service.is_ok(t);
                    mid.service.MID_TAG + ":" + t.id + ":" + ok.to_string()
                }
                function token_type() -> reflect.Type throws never {
                    reflect.Type.of_value(mid.service.build(1))
                }
                function raw_token(n: int) -> unknown throws never {
                    mid.service.build(n)
                }
            `,
        },
        packages = { "mid": mid },
    );

    // Consumer mounts `top` (transitively reaching `leaf`) AND `leaf` directly under `direct_leaf`.
    let consumer = reflect.Package.compile(
        {
            "main.baml": `
                function verify() -> string throws never {
                    let summary = top.api.issue(7);
                    let raw = top.api.raw_token(9);
                    let is_same_cls = raw is direct_leaf.core.models.Token;
                    let ty_eq = top.api.token_type() == reflect.Type.of<direct_leaf.core.models.Token>();
                    let id = match (raw) {
                        let t: direct_leaf.core.models.Token => t.id,
                        _ => "wrong",
                    };
                    summary + "|" + is_same_cls.to_string() + "|" + ty_eq.to_string() + "|" + id
                }
            `,
        },
        packages = { "top": top, "direct_leaf": leaf },
    );

    let verify = consumer.get_function<() -> string>("root.verify");
    assert.equal(verify(), "tok/mid:tok-7:true|true|true|tok-9")
}

// ----------------------------------------------------------------------------
// 2. Diamond dependency (base <- left, right <- app) with shared class & interface
// ----------------------------------------------------------------------------

test "diamond dependency shares base class and interface identity across branches" {
    let base = reflect.Package.compile({
        "domain/types.baml": `
            interface Renderable {
                function render(self) -> string throws never
            }
            class Payload {
                key: string,
                count: int,
            }
        `,
    });

    let left = reflect.Package.compile(
        {
            "left.baml": `
                class LeftCard {
                    payload: shared.domain.Payload,
                    implements shared.domain.Renderable {
                        function render(self) -> string throws never {
                            "L(" + self.payload.key + "=" + self.payload.count.to_string() + ")"
                        }
                    }
                }
                function produce(k: string, c: int) -> shared.domain.Payload throws never {
                    shared.domain.Payload { key: k, count: c }
                }
                function as_renderable(p: shared.domain.Payload) -> shared.domain.Renderable throws never {
                    LeftCard { payload: p }
                }
            `,
        },
        packages = { "shared": base },
    );

    let right = reflect.Package.compile(
        {
            "right.baml": `
                function bump(p: common.domain.Payload, delta: int) -> common.domain.Payload throws never {
                    common.domain.Payload { key: p.key, count: p.count + delta }
                }
                function format_all(items: common.domain.Renderable[]) -> string throws never {
                    let out: string[] = [];
                    for (let item in items) {
                        out.push(item.render());
                    }
                    out.join(",")
                }
            `,
        },
        packages = { "common": base },
    );

    let app = reflect.Package.compile(
        {
            "app.baml": `
                function run() -> string throws never {
                    let p1 = left.produce("alpha", 10);
                    let p2 = right.bump(p1, 5);
                    let r1 = left.as_renderable(p1);
                    let r2 = left.as_renderable(p2);
                    right.format_all([r1, r2])
                }
            `,
        },
        packages = { "left": left, "right": right },
    );

    let run = app.get_function<() -> string>("root.run");
    assert.equal(run(), "L(alpha=10),L(alpha=15)")
}

// ----------------------------------------------------------------------------
// 3. Same-name collision across distinct packages compiled from identical names
// ----------------------------------------------------------------------------

test "same-named classes, enums, and globals from distinct packages keep separate identity" {
    let pkg_a = reflect.Package.compile({
        "models/item.baml": `
            const MAGIC: int = 100
            enum Kind { Primary, Secondary }
            class Item {
                label: string,
                kind: Kind,
            }
            function make(s: string) -> Item throws never {
                Item { label: s, kind: Kind.Primary }
            }
        `,
    });

    let pkg_b = reflect.Package.compile({
        "models/item.baml": `
            const MAGIC: int = 200
            enum Kind { Primary, Secondary }
            class Item {
                label: string,
                kind: Kind,
            }
            function make(s: string) -> Item throws never {
                Item { label: s, kind: Kind.Secondary }
            }
        `,
    });

    let consumer = reflect.Package.compile(
        {
            "check.baml": `
                function run() -> string throws never {
                    let a: unknown = pkg_a.models.make("first");
                    let b: unknown = pkg_b.models.make("second");
                    let a_is_a = a is pkg_a.models.Item;
                    let a_is_b = a is pkg_b.models.Item;
                    let b_is_b = b is pkg_b.models.Item;
                    let b_is_a = b is pkg_a.models.Item;
                    let types_differ = reflect.Type.of<pkg_a.models.Item>() != reflect.Type.of<pkg_b.models.Item>();
                    let enums_differ = reflect.Type.of<pkg_a.models.Kind>() != reflect.Type.of<pkg_b.models.Kind>();
                    let sum = pkg_a.models.MAGIC + pkg_b.models.MAGIC;
                    a_is_a.to_string()
                        + ":" + a_is_b.to_string()
                        + ":" + b_is_b.to_string()
                        + ":" + b_is_a.to_string()
                        + ":" + types_differ.to_string()
                        + ":" + enums_differ.to_string()
                        + ":" + sum.to_string()
                }
            `,
        },
        packages = { "pkg_a": pkg_a, "pkg_b": pkg_b },
    );

    let run = consumer.get_function<() -> string>("root.run");
    assert.equal(run(), "true:false:true:false:true:true:300")
}

// ----------------------------------------------------------------------------
// 4. Mounting the static host package (`reflect.Package.root()`) alongside dynamic deps
// ----------------------------------------------------------------------------

test "dynamic package mounts static host root package and round-trips host classes" {
    let helper = reflect.Package.compile({
        "helper.baml": `
            function prefix(s: string) -> string throws never {
                "dyn:" + s
            }
        `,
    });

    let plugin = reflect.Package.compile(
        {
            "plugin.baml": `
                function make_record(name: string) -> host.dynamic_package_deps.HostRecord throws never {
                    host.dynamic_package_deps.HostRecord {
                        label: helper.prefix(name),
                        mode: host.dynamic_package_deps.HostMode.Fast,
                        score: host.dynamic_package_deps.HOST_SEED + 1,
                    }
                }
                function describe_through_host(name: string) -> string throws never {
                    let r = make_record(name);
                    host.dynamic_package_deps.host_describe(r)
                }
            `,
        },
        packages = {
            "host": reflect.Package.root(),
            "helper": helper,
        },
    );

    let make_record = plugin.get_function<(string) -> HostRecord>("root.make_record");
    let describe_through_host = plugin.get_function<(string) -> string>("root.describe_through_host");

    let rec = make_record("spark");
    assert.is_true(rec is HostRecord);
    assert.equal(rec.label, "dyn:spark");
    assert.equal(rec.mode, HostMode.Fast);
    assert.equal(rec.score, 42);
    assert.equal(describe_through_host("spark"), "dyn:spark:fast:83")
}

// ----------------------------------------------------------------------------
// 5. Cross-package foreign interface impls in BOTH directions + virtual dispatch
// ----------------------------------------------------------------------------

test "cross-package foreign interface impls dispatch in both directions" {
    let iface_pkg = reflect.Package.compile({
        "fmt.baml": `
            interface Formatter {
                function fmt(self) -> string throws never
            }
            function render_fmt(f: Formatter) -> string throws never {
                "[" + f.fmt() + "]"
            }
        `,
    });

    // Direction A: foreign interface implemented for local class.
    let data_pkg = reflect.Package.compile(
        {
            "metric.baml": `
                class Metric {
                    name: string,
                    val: int,
                    implements iface_pkg.Formatter {
                        function fmt(self) -> string throws never {
                            self.name + "=" + self.val.to_string()
                        }
                    }
                }
            `,
        },
        packages = { "iface_pkg": iface_pkg },
    );

    // Direction B: local interface implemented for foreign class.
    let ext_pkg = reflect.Package.compile(
        {
            "ext.baml": `
                interface Summarizable {
                    function summary(self) -> string throws never
                }
                implement Summarizable for data_pkg.Metric {
                    function summary(self) -> string throws never {
                        "sum:" + self.name + ":" + (self.val * 2).to_string()
                    }
                }
                function summarize_all(items: Summarizable[]) -> string throws never {
                    let out: string[] = [];
                    for (let item in items) {
                        out.push(item.summary());
                    }
                    out.join(",")
                }
            `,
        },
        packages = { "data_pkg": data_pkg },
    );

    let runner = reflect.Package.compile(
        {
            "runner.baml": `
                function run() -> string throws never {
                    let m = data_pkg.Metric { name: "latency_ms", val: 12 };
                    iface_pkg.render_fmt(m) + "|" + ext_pkg.summarize_all([m])
                }
            `,
        },
        packages = {
            "iface_pkg": iface_pkg,
            "data_pkg": data_pkg,
            "ext_pkg": ext_pkg,
        },
    );

    let run = runner.get_function<() -> string>("root.run");
    assert.equal(run(), "[latency_ms=12]|sum:latency_ms:24")
}

// ----------------------------------------------------------------------------
// 6. Dynamic package globals `$init` + concurrent `spawn`/`sleep` + failing `$init` rollback
// ----------------------------------------------------------------------------

test "dynamic package globals init and concurrent spawn with sleep work cleanly" {
    let pkg = reflect.Package.compile({
        "init_and_async.baml": `
            function seed_global() -> int throws never {
                let acc = 0;
                for (let i = 1; i <= 6; i += 1) {
                    acc += i;
                }
                acc
            }

            const COMPUTED: int = seed_global()

            function run_async() -> int throws never {
                let f = spawn {
                    baml.sys.sleep(baml.time.Duration.from_milliseconds(5n));
                    COMPUTED
                };
                (await f) * 2
            }
        `,
    });

    let run_async = pkg.get_function<() -> int>("root.run_async");
    assert.equal(run_async(), 42)
}

test "failing dynamic package init throws and rolls back cleanly" {
    let caught = "";
    let _ = reflect.Package.compile({
        "bad_init.baml": `
            class InitBoom {
                reason: string,
            }
            function explode() -> int throws InitBoom {
                throw InitBoom { reason: "init-failed" }
            }
            const NEVER_READY: int = explode()
            function unreachable_fn() -> int throws never {
                NEVER_READY
            }
        `,
    }) catch (e) {
        _ => {
            caught = e.to_string()
        },
    };
    assert.contains(caught, "init-failed");

    // Subsequent compiles after a rolled-back `$init` continue cleanly.
    let ok_pkg = reflect.Package.compile({
        "ok.baml": `
            const AFTER_ROLLBACK: int = 99
            function value() -> int throws never { AFTER_ROLLBACK }
        `,
    });
    assert.equal(ok_pkg.get_function<() -> int>("root.value")(), 99)
}

// ----------------------------------------------------------------------------
// Virtual calls from the host to classes with many type parameters
// ----------------------------------------------------------------------------

interface Labeled {
    function label(self, prefix: string) -> string throws never
    function label_with<X>(self, prefix: string) -> string throws never
}

class HostLabeled {
    implements Labeled {
        function label(self, prefix: string) -> string { prefix + "host" }
        function label_with<X>(self, prefix: string) -> string {
            prefix + "host+" + reflect.Type.of<X>().to_string()
        }
    }
}

function labels(x: unknown) -> string throws never {
    match (x) {
        let l: Labeled => l.label("a:") + " " + l.label_with<bool[]>("b:"),
        _ => "not Labeled",
    }
}

// A compiled call sets aside room for 16 type arguments of an implementation it
// cannot see yet. 17 do not fit.
test "virtual calls pass every type argument of a runtime-compiled class" {
    let pkg = reflect.Package.compile(
        {
            "wide.baml": `
class Wide16<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16> {
    implements host.dynamic_package_deps.Labeled {
        function label(self, prefix: string) -> string {
            prefix + reflect.Type.of<T1>().to_string() + "," + reflect.Type.of<T16>().to_string()
        }
        function label_with<X>(self, prefix: string) -> string {
            prefix + reflect.Type.of<T16>().to_string() + "+" + reflect.Type.of<X>().to_string()
        }
    }
}

function make16() -> unknown throws never {
    Wide16<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float> {}
}

class Wide17<T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16, T17> {
    implements host.dynamic_package_deps.Labeled {
        function label(self, prefix: string) -> string {
            prefix + reflect.Type.of<T1>().to_string() + "," + reflect.Type.of<T17>().to_string()
        }
        function label_with<X>(self, prefix: string) -> string {
            prefix + reflect.Type.of<T17>().to_string() + "+" + reflect.Type.of<X>().to_string()
        }
    }
}

function make17() -> unknown throws never {
    Wide17<int, string, bool, float, int, string, bool, float, int, string, bool, float, int, string, bool, float, int> {}
}

`,
        },
        packages = { "host": reflect.Package.current() },
    );
    let make16 = pkg.get_function<() -> unknown>("root.make16");
    let make17 = pkg.get_function<() -> unknown>("root.make17");

    assert.equal(labels(HostLabeled {}), "a:host b:host+bool[]");
    assert.equal(labels(make16()), "a:int,float b:float+bool[]");
    assert.equal(labels(make17()), "a:int,int b:int+bool[]");
    // Again, now that the first calls have been resolved.
    assert.equal(labels(make16()), "a:int,float b:float+bool[]");
    assert.equal(labels(make17()), "a:int,int b:int+bool[]")
}
