// Comprehensive BEP-105 runtime E2E suite (runs on BOTH Native Cranelift & WASM).

// --- 1. Contextual keyword `inline` still usable everywhere else ---
class InlineCarrier {
    inline: int,

    inline function get_inline(self) -> int throws never {
        self.inline
    }

    inline function make(inline: int) -> InlineCarrier throws never {
        InlineCarrier { inline }
    }
}

// --- 2. Ordinary `inline` functions (`uses_call_site == false`) ---
inline function clamp(x: int, lo: int, hi: int) -> int throws never {
    if (x < lo) { lo } else if (x > hi) { hi } else { x }
}

inline function double_inline(x: int) -> int throws never {
    x * 2
}

inline function inline_calling_regular_rec(n: int) -> int throws never {
    regular_fact(n)
}

function regular_fact(n: int) -> int throws never {
    if (n <= 1) { 1 } else { n * regular_fact(n - 1) }
}

// --- 3. Call-site-sensitive `inline` functions (`uses_call_site == true`) ---
inline function site_file() -> string throws never { __FILE__ }
inline function site_line() -> int throws never { __LINE__ }
inline function site_col() -> int throws never { __COLUMN__ }
inline function site_func() -> string throws never { __FUNCTION__ }
inline function site_pkg_name() -> string throws never { __PACKAGE_NAME__ }
inline function site_pkg() -> reflect.Package throws never { reflect.Package.current() }

inline function site_tuple() -> (string, int, int, string) throws never {
    (__FILE__, __LINE__, __COLUMN__, __FUNCTION__)
}

// Nested `inline -> inline` chain (3 levels deep).
inline function chain_leaf() -> (string, int, string) throws never {
    (__FILE__, __LINE__, __FUNCTION__)
}
inline function chain_mid() -> (string, int, string) throws never {
    chain_leaf()
}
inline function chain_top() -> (string, int, string) throws never {
    chain_mid()
}

// Default parameters containing site tokens.
inline function with_default_site(
    line: int = __LINE__,
    file: string = __FILE__,
    fn_name: string = __FUNCTION__,
) -> (string, int, string) throws never {
    (file, line, fn_name)
}

// Inherent class methods (instance & static) with site tokens.
class Logger {
    prefix: string,

    inline function tag(self, msg: string) -> string throws never {
        `${self.prefix}|${__FILE__}:${__LINE__}|${__FUNCTION__}|${msg}`
    }

    inline function static_tag(msg: string) -> string throws never {
        `STATIC|${__FILE__}:${__LINE__}|${__FUNCTION__}|${msg}`
    }
}

// --- 4. Top-level `$init` site tokens (direct + via `inline`) ---
global INIT_FUNC_DIRECT: string = __FUNCTION__;
global INIT_FUNC_INLINE: string = site_func();
global INIT_FILE_INLINE: string = site_file();
global INIT_PKG_NAME_DIRECT: string = __PACKAGE_NAME__;
global INIT_PKG_NAME_INLINE: string = site_pkg_name();
global INIT_PKG_DIRECT: reflect.Package = reflect.Package.current();
global INIT_PKG_INLINE: reflect.Package = site_pkg();

// --- 5. `catch` / `throw`, `defer`, closures/captured locals, `spawn`/`await`, generics ---
class InlineBoom {
    info: string,
}

inline function inline_throws_with_site(label: string) -> int throws InlineBoom {
    throw InlineBoom { info: `${label}@${__FILE__}:${__LINE__}:${__FUNCTION__}` };
}

inline function inline_catches_internally(should_throw: bool) -> string throws never {
    own res = (if (should_throw) {
        throw InlineBoom { info: `caught@${__LINE__}` };
    } else {
        "ok"
    }) catch (e) {
        InlineBoom => e.info
    };
    res
}

inline function inline_with_defer(mut log_arr: string[]) -> string throws never {
    defer {
        log_arr.push(`defer:${__FUNCTION__}`);
    };
    log_arr.push("body");
    "done"
}

inline function make_adder_inline(base: int) -> () -> int throws never {
    own extra = base * 10;
    () -> int |own base, own extra| { base + extra }
}

inline function make_site_closure() -> () -> (int, string) throws never {
    () -> (int, string) { (__LINE__, __FUNCTION__) }
}

inline function inline_spawn_await(x: int) -> (int, string) throws never {
    own v = scope {
        own f = spawn { x + 1 };
        await f
    };
    (v, __FUNCTION__)
}

inline function identity_inline<T>(own x: T) -> (T, string) throws never {
    (x, __FUNCTION__)
}

inline function check_type_inline<T>(v: unknown) -> bool throws never {
    match (v) {
        T => true,
        _ => false,
    }
}

class GenericBox<T> {
    value: T,

    inline function unwrap_with_site(own self) -> (T, string) throws never {
        own GenericBox<T> { value } = self;
        (value, __FUNCTION__)
    }
}

// Regular helper (NOT inline) to verify its own site stays pinned.
function regular_site_fn() -> (int, string) throws never {
    (__LINE__, __FUNCTION__)
}

// --- Tests ---

test "contextual_inline_identifier_and_methods" {
    own inline = 7;
    own c = InlineCarrier.make(inline);
    assert.equal(c.inline, 7);
    assert.equal(c.get_inline(), 7);
}

test "ordinary_inline_value_capture_and_regular_recursion" {
    own nums = [1, 2, 3, 4];
    own doubled = nums.map((x) -> { double_inline(x) });
    assert.equal(doubled, [2, 4, 6, 8]);

    own f = clamp;
    assert.equal(f(-5, 0, 10), 0);
    assert.equal(f(5, 0, 10), 5);
    assert.equal(f(25, 0, 10), 10);

    assert.equal(inline_calling_regular_rec(5), 120);
}

test "all_five_site_tokens_direct_inline_and_chain" {
    own direct_file = __FILE__;
    own direct_line = __LINE__;
    own direct_fn = __FUNCTION__;
    own direct_pkg_name = __PACKAGE_NAME__;
    own direct_pkg = reflect.Package.current();

    assert.is_true(direct_file.ends_with("inline_functions.baml"));
    assert.equal(site_file(), direct_file);
    assert.equal(site_line(), direct_line + 7);
    assert.equal(site_func(), direct_fn);
    assert.equal(site_pkg_name(), direct_pkg_name);
    assert.is_true(direct_pkg_name.length() > 0);
    assert.equal(site_pkg(), direct_pkg);
    assert.equal(reflect.Package.current(), direct_pkg);

    // 3-level nested `inline -> inline -> inline` chain resolves to THIS call site!
    own expected_chain_line = __LINE__ + 1;
    own chain = chain_top();
    assert.equal(chain.0, direct_file);
    assert.equal(chain.1, expected_chain_line);
    assert.equal(chain.2, direct_fn);

    // Regular (non-inline) helper stays pinned to `regular_site_fn`, NOT this test.
    own reg = regular_site_fn();
    assert.equal(reg.1, "regular_site_fn");
    assert.is_true(reg.0 < direct_line);
}

test "column_utf8_char_count_and_multibyte" {
    // ASCII: `    own c1 = __COLUMN__;` -> column 14 (1-based).
    own c1 = __COLUMN__;
    assert.equal(c1, 14);
    // Multibyte UTF-8 before __COLUMN__: 4 spaces + `own _ = "é🚀"; own c2 = ` (27 chars -> col 28)
    own _ = "é🚀"; own c2 = __COLUMN__;
    assert.equal(c2, 28);
    // Via `inline`: points to the call site column!
    own c3 = site_col();
    assert.equal(c3, 14);
}

test "default_params_with_site_tokens_omitted_vs_passed" {
    own expected_line = __LINE__ + 1;
    own omitted = with_default_site();
    assert.is_true(omitted.0.ends_with("inline_functions.baml"));
    assert.equal(omitted.1, expected_line);
    assert.equal(omitted.2, __FUNCTION__);

    own passed = with_default_site(line = 999, file = "custom.baml", fn_name = "custom_fn");
    assert.equal(passed.0, "custom.baml");
    assert.equal(passed.1, 999);
    assert.equal(passed.2, "custom_fn");
}

test "inherent_class_inline_methods_instance_and_static" {
    own logger = Logger { prefix: "APP" };
    own fn_name = __FUNCTION__;
    own line_inst = __LINE__ + 1;
    own t1 = logger.tag("hello");
    assert.is_true(t1.includes(`APP|`));
    assert.is_true(t1.includes(`:${line_inst}|${fn_name}|hello`));

    own line_stat = __LINE__ + 1;
    own t2 = Logger.static_tag("world");
    assert.is_true(t2.includes(`STATIC|`));
    assert.is_true(t2.includes(`:${line_stat}|${fn_name}|world`));
}

test "top_level_init_and_lambda_function_names" {
    assert.equal(INIT_FUNC_DIRECT, "$init");
    assert.equal(INIT_FUNC_INLINE, "$init");
    assert.is_true(INIT_FILE_INLINE.ends_with("inline_functions.baml"));
    assert.equal(INIT_PKG_NAME_DIRECT, __PACKAGE_NAME__);
    assert.equal(INIT_PKG_NAME_INLINE, __PACKAGE_NAME__);
    assert.equal(INIT_PKG_DIRECT, reflect.Package.current());
    assert.equal(INIT_PKG_INLINE, reflect.Package.current());

    own outer_fn = __FUNCTION__;
    own lam = () -> (string, string) {
        (__FUNCTION__, site_func())
    };
    own res = lam();
    assert.is_true(res.0.starts_with(outer_fn));
    assert.is_true(res.0.includes("#lambda_"));
    assert.equal(res.0, res.1);
}

test "inline_catch_throw_and_defer" {
    own line_throw = __LINE__ + 1;
    own caught = inline_throws_with_site("boom") catch (e) {
        InlineBoom => {
            assert.is_true(e.info.includes(`:${line_throw}:${__FUNCTION__}`));
            -1
        }
    };
    assert.equal(caught, -1);

    own line_internal = __LINE__ + 1;
    own internal = inline_catches_internally(true);
    assert.equal(internal, `caught@${line_internal}`);
    assert.equal(inline_catches_internally(false), "ok");

    own trace: string[] = [];
    own defer_res = inline_with_defer(mut trace);
    assert.equal(defer_res, "done");
    assert.equal(trace, ["body", `defer:${__FUNCTION__}`]);
}

test "inline_closures_captured_params_and_locals_in_loop" {
    own fns: (() -> int throws never)[] = [];
    for (own i in [1, 2, 3]) {
        fns.push(make_adder_inline(i));
    }
    assert.equal(fns[0](), 11);
    assert.equal(fns[1](), 22);
    assert.equal(fns[2](), 33);

    own line_mk = __LINE__ + 1;
    own site_fn = make_site_closure();
    own got = site_fn();
    assert.equal(got.0, line_mk);
    assert.equal(got.1, __FUNCTION__);
}

test "inline_spawn_await_and_generics" {
    own sa = inline_spawn_await(41);
    assert.equal(sa.0, 42);
    assert.equal(sa.1, __FUNCTION__);

    own id_int = identity_inline<int>(99);
    assert.equal(id_int.0, 99);
    assert.equal(id_int.1, __FUNCTION__);

    own id_str = identity_inline("abc");
    assert.equal(id_str.0, "abc");
    assert.equal(id_str.1, __FUNCTION__);

    assert.is_true(check_type_inline<int>(42));
    assert.is_true(!check_type_inline<int>("nope"));

    own b = GenericBox<string> { value: "boxed" };
    own u = b.unwrap_with_site();
    assert.equal(u.0, "boxed");
    assert.equal(u.1, __FUNCTION__);
}

test "stdlib_assert_and_log_call_site_attribution" {
    log.info("bep-105-info");
    log.debug("bep-105-debug");
    log.warn("bep-105-warn");
    log.error("bep-105-error");

    own line_assert = __LINE__ + 1;
    own msg = ({ assert.equal(1, 2); "" }) catch (e) {
        baml.panics.AssertionFailed => e.message
    };
    assert.is_true(msg.includes(`inline_functions.baml:${line_assert}`));
    assert.is_true(msg.includes("left = 1, right = 2"));

    own line_type = __LINE__ + 1;
    own msg2 = ({ own _ = assert.is_type<int>("not-an-int"); "" }) catch (e) {
        baml.panics.AssertionFailed => e.message
    };
    assert.is_true(msg2.includes(`inline_functions.baml:${line_type}`));
}

function outer_stack_caller() -> string throws never {
    ({ own _ = inline_throws_with_site("st"); "" }) catch (e, ctx) {
        InlineBoom => ctx.stack_trace.to_string()
    }
}

test "stack_trace_preserves_inline_frame" {
    own stack_str = outer_stack_caller();
    assert.is_true(stack_str.includes("inline_throws_with_site"));
    assert.is_true(stack_str.includes("outer_stack_caller"));
}

function _host_private_join(a: string, b: string) -> string throws never {
    `${a}+${b}`
}

inline function call_host_private(a: string, b: string) -> string throws never {
    _host_private_join(a, b)
}

inline function bind_type_inline(t: reflect.Type) -> reflect.Type throws never {
    let type T = t;
    reflect.Type.of<T>()
}

function generic_calls_bind_type<U>(t: reflect.Type) -> (reflect.Type, reflect.Type) throws never {
    own a = bind_type_inline(t);
    own b = bind_type_inline(reflect.Type.of<U>());
    (a, b)
}

test "inline_closures_called_twice_in_same_caller" {
    own a = make_adder_inline(10);
    own b = make_adder_inline(20);
    assert.equal(a(), 110);
    assert.equal(b(), 220);

    own line1 = __LINE__ + 1;
    own c1 = make_site_closure();
    own line2 = __LINE__ + 1;
    own c2 = make_site_closure();
    assert.equal(c1().0, line1);
    assert.equal(c2().0, line2);
    assert.equal(c1().1, __FUNCTION__);
    assert.equal(c2().1, __FUNCTION__);
}

test "inline_bind_type_and_polymorphic_load_type" {
    own t1 = bind_type_inline(reflect.Type.of<int>());
    own t2 = bind_type_inline(reflect.Type.of<string>());
    assert.equal(t1, reflect.Type.of<int>());
    assert.equal(t2, reflect.Type.of<string>());

    own pair = generic_calls_bind_type<bool>(reflect.Type.of<float>());
    assert.equal(pair.0, reflect.Type.of<float>());
    assert.equal(pair.1, reflect.Type.of<bool>());
}

inline function make_nested_generic_closure<T>() -> () -> () -> reflect.Type throws never throws never {
    () -> () -> reflect.Type throws never {
        () -> reflect.Type throws never {
            reflect.Type.of<T>()
        }
    }
}

inline function make_bind_type_closure(t: reflect.Type) -> () -> reflect.Type throws never throws never {
    let type Y = t;
    () -> reflect.Type throws never {
        reflect.Type.of<Y>()
    }
}

test "inline_nested_generic_closures_and_caller_bind_type" {
    own outer = make_nested_generic_closure<int>();
    own inner = outer();
    assert.equal(inner(), reflect.Type.of<int>());

    let type X = reflect.Type.of<string>();
    own c = make_bind_type_closure(reflect.Type.of<bool>());
    assert.equal(reflect.Type.of<X>(), reflect.Type.of<string>());
    assert.equal(c(), reflect.Type.of<bool>());
}

test "dynamic_reflect_package_compile_expands_mounted_inline_functions" {
    own dyn_pkg = reflect.Package.compile(
        {
            "dyn_inline.baml": `
function run_dyn() -> string throws never {
    log.info("dyn-inline-log");
    own expected_line = __LINE__ + 1;
    own chain = host.inline_functions.chain_top();
    assert.equal(chain.0, "dyn_inline.baml");
    assert.equal(chain.1, expected_line);
    assert.equal(chain.2, "run_dyn");

    own cur_pkg = reflect.Package.current();
    assert.equal(host.inline_functions.site_pkg(), cur_pkg);
    assert.equal(host.inline_functions.site_pkg_name(), __PACKAGE_NAME__);

    own assert_line = __LINE__ + 1;
    own msg = ({ assert.equal(10, 20); "" }) catch (e) {
        baml.panics.AssertionFailed => e.message
    };
    assert.is_true(msg.includes("dyn_inline.baml:"));
    assert.is_true(msg.includes(string.from(assert_line)));

    // Ordinary inline function from mounted package works too.
    assert.equal(host.inline_functions.clamp(99, 0, 50), 50);

    // Inline function calling a private BAML helper with arity > 0 in mounted host package.
    assert.equal(host.inline_functions.call_host_private("dyn", "priv"), "dyn+priv");
    "dyn-ok"
}
`,
        },
        packages = { "host": reflect.Package.current() },
    );

    own run_dyn = dyn_pkg.get_function<() -> string>("root.run_dyn");
    assert.equal(run_dyn(), "dyn-ok");
}

