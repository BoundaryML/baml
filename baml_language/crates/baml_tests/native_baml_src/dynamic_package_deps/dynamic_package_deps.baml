// Deep multi-dependency, cross-namespace, diamond, host-mount, and `$init`
// lifecycle tests for `reflect.Package.compile` shared across Native Cranelift
// and WebAssembly AOT backends.

global HOST_SEED: int = 41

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
    own m = match (r.mode) {
        HostMode.Fast => "fast",
        HostMode.Safe => "safe",
    };
    `${r.label}:${m}:${r.score + HOST_SEED}`
}

interface HostTagged {
    function tag(self) -> string throws never
}

class HostCrate<T> {
    item: T,
}

implements HostTagged for HostCrate<string | int[] | HostRecord | map<string, int> | HostMode> {
    function tag(self) -> string throws never {
        match (self.item) {
            borrow s: string => "string " + s,
            borrow xs: int[] => "ints " + xs.length().to_string(),
            borrow r: HostRecord => "record " + r.label,
            borrow m: map<string, int> => "map " + m.length().to_string(),
            borrow _: HostMode => "mode",
        }
    }
}

// ----------------------------------------------------------------------------
// 1. Multi-level transitive chain across nested namespaces (leaf -> mid -> top -> app)
// ----------------------------------------------------------------------------

test "multi-level transitive chain across nested namespaces preserves exact identity" {
    own leaf = reflect.Package.compile({
        "core/models/token.baml": `
            global PREFIX: string = "tok"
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

    own leaf_pkgs: map<string, reflect.Package> = { "leaf": own leaf };
    own mid = reflect.Package.compile(
        {
            "service/builder.baml": `
                global MID_TAG: string = leaf.core.models.PREFIX + "/mid"
                function build(n: int) -> leaf.core.models.Token throws never {
                    leaf.core.models.make_token(n)
                }
                function is_ok(t: leaf.core.models.Token) -> bool throws never {
                    t.status == leaf.core.models.Status.Ok
                }
            `,
        },
        packages = leaf_pkgs,
    );

    own top = reflect.Package.compile(
        {
            "api/entry.baml": `
                function issue(n: int) -> string throws never {
                    own t = mid.service.build(n);
                    own ok = mid.service.is_ok(t);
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
        packages = { "mid": own mid },
    );

    // Consumer mounts `top` (transitively reaching `leaf`) AND `leaf` directly under `direct_leaf`.
    own leaf_back = leaf_pkgs.delete("leaf") ?? baml.sys.panic("missing leaf");
    own consumer = reflect.Package.compile(
        {
            "main.baml": `
                function verify() -> string throws never {
                    own summary = top.api.issue(7);
                    own raw = top.api.raw_token(9);
                    own is_same_cls = raw is direct_leaf.core.models.Token;
                    own ty_eq = top.api.token_type() == reflect.Type.of<direct_leaf.core.models.Token>();
                    own id = match (raw) {
                        borrow t: direct_leaf.core.models.Token => t.id,
                        _ => "wrong",
                    };
                    summary + "|" + is_same_cls.to_string() + "|" + ty_eq.to_string() + "|" + id
                }
            `,
        },
        packages = { "top": own top, "direct_leaf": own leaf_back },
    );

    own verify = consumer.get_function<() -> string>("root.verify");
    assert.equal(verify(), "tok/mid:tok-7:true|true|true|tok-9")
}

// ----------------------------------------------------------------------------
// 2. Diamond dependency (base <- left, right <- app) with shared class & interface
// ----------------------------------------------------------------------------

test "diamond dependency shares base class and interface identity across branches" {
    own base = reflect.Package.compile({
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

    own shared_pkgs: map<string, reflect.Package> = { "shared": own base };
    own left = reflect.Package.compile(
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
                function as_renderable(own p: shared.domain.Payload) -> shared.domain.Renderable throws never {
                    LeftCard { payload: p }
                }
            `,
        },
        packages = shared_pkgs,
    );

    own base_back = shared_pkgs.delete("shared") ?? baml.sys.panic("missing base");
    own right = reflect.Package.compile(
        {
            "right.baml": `
                function bump(p: common.domain.Payload, delta: int) -> common.domain.Payload throws never {
                    common.domain.Payload { key: p.key, count: p.count + delta }
                }
                function format_all(items: common.domain.Renderable[]) -> string throws never {
                    own out: string[] = [];
                    for (borrow item in items) {
                        out.push(item.render());
                    }
                    out.join(",")
                }
            `,
        },
        packages = { "common": own base_back },
    );

    own app = reflect.Package.compile(
        {
            "app.baml": `
                function run() -> string throws never {
                    own p1 = left.produce("alpha", 10);
                    own p2 = right.bump(p1, 5);
                    own r1 = left.as_renderable(own p1);
                    own r2 = left.as_renderable(own p2);
                    right.format_all([r1, r2])
                }
            `,
        },
        packages = { "left": left, "right": right },
    );

    own run = app.get_function<() -> string>("root.run");
    assert.equal(run(), "L(alpha=10),L(alpha=15)")
}

// ----------------------------------------------------------------------------
// 3. Same-name collision across distinct packages compiled from identical names
// ----------------------------------------------------------------------------

test "same-named classes, enums, and globals from distinct packages keep separate identity" {
    own pkg_a = reflect.Package.compile({
        "models/item.baml": `
            global MAGIC: int = 100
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

    own pkg_b = reflect.Package.compile({
        "models/item.baml": `
            global MAGIC: int = 200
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

    own consumer = reflect.Package.compile(
        {
            "check.baml": `
                function run() -> string throws never {
                    own a: unknown = pkg_a.models.make("first");
                    own b: unknown = pkg_b.models.make("second");
                    own a_is_a = a is pkg_a.models.Item;
                    own a_is_b = a is pkg_b.models.Item;
                    own b_is_b = b is pkg_b.models.Item;
                    own b_is_a = b is pkg_a.models.Item;
                    own types_differ = reflect.Type.of<pkg_a.models.Item>() != reflect.Type.of<pkg_b.models.Item>();
                    own enums_differ = reflect.Type.of<pkg_a.models.Kind>() != reflect.Type.of<pkg_b.models.Kind>();
                    own sum = pkg_a.models.MAGIC + pkg_b.models.MAGIC;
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

    own run = consumer.get_function<() -> string>("root.run");
    assert.equal(run(), "true:false:true:false:true:true:300")
}

// ----------------------------------------------------------------------------
// 4. Mounting the static host package (`reflect.Package.root()`) alongside dynamic deps
// ----------------------------------------------------------------------------

test "dynamic package mounts static host root package and round-trips host classes" {
    own helper = reflect.Package.compile({
        "helper.baml": `
            function prefix(s: string) -> string throws never {
                "dyn:" + s
            }
        `,
    });

    own plugin = reflect.Package.compile(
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
                    own r = make_record(name);
                    host.dynamic_package_deps.host_describe(r)
                }
            `,
        },
        packages = {
            "host": reflect.Package.root(),
            "helper": helper,
        },
    );

    own make_record = plugin.get_function<(string) -> HostRecord>("root.make_record");
    own describe_through_host = plugin.get_function<(string) -> string>("root.describe_through_host");

    own rec = make_record("spark");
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
    own iface_pkg = reflect.Package.compile({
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
    own iface_pkgs: map<string, reflect.Package> = { "iface_pkg": own iface_pkg };
    own data_pkg = reflect.Package.compile(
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
        packages = iface_pkgs,
    );

    // Direction B: local interface implemented for foreign class.
    own data_pkgs: map<string, reflect.Package> = { "data_pkg": own data_pkg };
    own ext_pkg = reflect.Package.compile(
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
                    own out: string[] = [];
                    for (borrow item in items) {
                        out.push(item.summary());
                    }
                    out.join(",")
                }
            `,
        },
        packages = data_pkgs,
    );

    own iface_back = iface_pkgs.delete("iface_pkg") ?? baml.sys.panic("missing iface_pkg");
    own data_back = data_pkgs.delete("data_pkg") ?? baml.sys.panic("missing data_pkg");
    own runner = reflect.Package.compile(
        {
            "runner.baml": `
                function run() -> string throws never {
                    own m = data_pkg.Metric { name: "latency_ms", val: 12 };
                    iface_pkg.render_fmt(m) + "|" + ext_pkg.summarize_all([m])
                }
            `,
        },
        packages = {
            "iface_pkg": own iface_back,
            "data_pkg": own data_back,
            "ext_pkg": own ext_pkg,
        },
    );

    own run = runner.get_function<() -> string>("root.run");
    assert.equal(run(), "[latency_ms=12]|sum:latency_ms:24")
}

// ----------------------------------------------------------------------------
// 6. Dynamic package globals `$init` + concurrent `spawn`/`sleep` + failing `$init` rollback
// ----------------------------------------------------------------------------

test "dynamic package globals init and concurrent spawn with sleep work cleanly" {
    own pkg = reflect.Package.compile({
        "init_and_async.baml": `
            function seed_global() -> int throws never {
                own acc = 0;
                for (own i = 1; i <= 6; i += 1) {
                    acc += i;
                }
                acc
            }

            global COMPUTED: int = seed_global()

            function run_async() -> int throws never {
                scope {
                    own f = spawn {
                        baml.sys.sleep(baml.time.Duration.from_milliseconds(5n));
                        COMPUTED
                    };
                    (await f) * 2
                }
            }
        `,
    });

    own run_async = pkg.get_function<() -> int>("root.run_async");
    assert.equal(run_async(), 42)
}

test "failing dynamic package init throws and rolls back cleanly" {
    own caught = "";
    own _ = reflect.Package.compile({
        "bad_init.baml": `
            class InitBoom {
                reason: string,
            }
            function explode() -> int throws InitBoom {
                throw InitBoom { reason: "init-failed" }
            }
            global NEVER_READY: int = explode()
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
    own ok_pkg = reflect.Package.compile({
        "ok.baml": `
            global AFTER_ROLLBACK: int = 99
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
        borrow l: Labeled => l.label("a:") + " " + l.label_with<bool[]>("b:"),
        _ => "not Labeled",
    }
}

// A compiled call sets aside room for 16 type arguments of an implementation it
// cannot see yet. 17 do not fit.
test "virtual calls pass every type argument of a runtime-compiled class" {
    own pkg = reflect.Package.compile(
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
    own make16 = pkg.get_function<() -> unknown>("root.make16");
    own make17 = pkg.get_function<() -> unknown>("root.make17");

    assert.equal(labels(HostLabeled {}), "a:host b:host+bool[]");
    assert.equal(labels(make16()), "a:int,float b:float+bool[]");
    assert.equal(labels(make17()), "a:int,int b:int+bool[]");
    // Again, now that the first calls have been resolved.
    assert.equal(labels(make16()), "a:int,float b:float+bool[]");
    assert.equal(labels(make17()), "a:int,int b:int+bool[]")
}

// ----------------------------------------------------------------------------
// 7. Impls on a type that holds a union, found by the pattern both sides wrote
// ----------------------------------------------------------------------------

test "impls whose target holds a union are called from another package" {
    own shapes = reflect.Package.compile({
        "shapes.baml": `
            class Dot { x: int }
            enum Hue { Red, Blue }
            interface Named {
                function name(self) -> string throws never
            }
            class Slot<T> { item: T }
            implements Named for Slot<Hue | bool | Dot[] | map<string, Dot> | string> {
                function name(self) -> string throws never {
                    match (self.item) {
                        borrow _: Hue => "hue",
                        borrow b: bool => "bool " + b.to_string(),
                        borrow ds: Dot[] => "dots " + ds.length().to_string(),
                        borrow _: map<string, Dot> => "map",
                        borrow s: string => "string " + s,
                    }
                }
            }
        `,
    });
    own user = reflect.Package.compile(
        {
            "user.baml": `
                function of_dynamic() -> string throws never {
                    own slot = shapes.Slot<string | map<string, shapes.Dot> | shapes.Dot[] | bool | shapes.Hue> {
                        item: [shapes.Dot { x: 1 }, shapes.Dot { x: 2 }],
                    };
                    slot.name()
                }
                function of_host() -> string throws never {
                    own held = host.dynamic_package_deps.HostCrate<
                        host.dynamic_package_deps.HostMode
                        | map<string, int>
                        | host.dynamic_package_deps.HostRecord
                        | int[]
                        | string
                    > { item: [4, 5, 6] };
                    held.tag()
                }
            `,
        },
        packages = { "shapes": shapes, "host": reflect.Package.root() },
    );
    assert.equal(user.get_function<() -> string>("root.of_dynamic")(), "dots 2");
    assert.equal(user.get_function<() -> string>("root.of_host")(), "ints 3")
}

// ----------------------------------------------------------------------------
// 8. Structural hashing, which reaches `DefaultHasher` without importing it
// ----------------------------------------------------------------------------

test "dynamic package hashes class map keys and values like the host" {
    own pkg = reflect.Package.compile({
        "hashing.baml": `
            class Key { id: int, tags: string[] }
            function lookup() -> string throws never {
                own m: map<Key, string> = {};
                m[Key { id: 1, tags: ["a"] }] = "one";
                m[Key { id: 2, tags: ["b"] }] = "two";
                m[Key { id: 1, tags: ["a"] }] = "uno";
                m.length().to_string()
                    + (m.get(Key { id: 1, tags: ["a"] }) ?? "none")
                    + (m.get(Key { id: 3, tags: [] }) ?? "none")
            }
        `,
    });
    assert.equal(pkg.get_function<() -> string>("root.lookup")(), "2unonone");

    own digests = reflect.Package.compile({
        "digest.baml": `
            function digest(xs: int[]) -> int throws never {
                own state = baml.hash.DefaultHasher.new();
                xs.hash(state);
                state.finish()
            }
        `,
    });
    own state = baml.hash.DefaultHasher.new();
    [1, 2, 3].hash(state);
    assert.equal(digests.get_function<(int[]) -> int>("root.digest")([1, 2, 3]), state.finish())
}
