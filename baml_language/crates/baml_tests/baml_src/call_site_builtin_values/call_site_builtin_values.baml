// First-class values for builtins: call-site-sensitive `inline function`s
// (`log.*`, `reflect.Package.current`) require explicit closures to name the
// captured call site (BEP-105), while non-call-site builtins (`reflect.Type.of`,
// `baml.spawn.__spawn`, `baml.future.__await_any`) can be used directly.

function apply_log(f: (unknown) -> void throws never) -> void {
    f("value");
}

function returned_log() -> (unknown) -> void throws never {
    (data: unknown) -> void { log.info(data) }
}

function default_log(f: (unknown) -> void throws never = (data: unknown) -> void {
        log.warn(data)
    }) -> void
{
    f("from_default");
}

test "log_builtins_as_first_class_values" {
    own info_fn = (data: unknown) -> void { log.info(data) };
    info_fn("bound");
    own info_named_fn = (data: unknown, event_name: string?) -> void {
        log.info(data, event_name = event_name)
    };
    info_named_fn("named", "evt");
    info_named_fn("kw", "kw_evt");

    own debug_fn = (data: unknown) -> void { log.debug(data) };
    debug_fn("dbg");

    own warn_fn = (data: unknown) -> void { log.warn(data) };
    warn_fn("wrn");

    own err_fn = (data: unknown) -> void { log.error(data) };
    err_fn("err");

    apply_log((data: unknown) -> void { log.info(data) });
    own r = returned_log();
    r("returned");
    default_log();

    own g = () -> void {
        own l = (data: unknown) -> void { log.debug(data) };
        l("inside_lambda");
    };
    g();

    own maybe_log: ((unknown) -> void throws never)? = (data: unknown) -> void { log.info(data) };
    maybe_log?.("optional_call");
    assert.is_true(true)
}

test "reflect_package_current_as_first_class_value" {
    own current = () -> reflect.Package { reflect.Package.current() };
    assert.equal(current(), reflect.Package.current())
}

test "reflect_type_of_as_first_class_value" {
    own int_type = reflect.Type.of<int>;
    own str_type = reflect.Type.of<string>;
    assert.equal(int_type(), reflect.Type.of<int>());
    assert.equal(str_type(), reflect.Type.of<string>());
    assert.is_true(int_type() != str_type())
}

test "spawn_as_first_class_value" {
    own launch = baml.spawn.__spawn<int, never>;
    own fut = launch(baml.spawn.Plan.new(body = () -> int { 42 }));
    assert.equal(await fut, 42)
}

test "await_any_as_first_class_value" {
    own first = baml.future.__await_any<int, never>;
    scope {
        own f1 = spawn { 10 };
        own f2 = spawn { 20 };
        own idx = first([f1, f2]);
        assert.is_true(idx == 0 || idx == 1);
        own _ = await f1;
        own _ = await f2;
    }
}

// A function written in Rust is called through one that the linker makes. Its
// `int`, `bool` and `float` arguments and results are passed unboxed.
test "rust_functions_with_scalars_as_first_class_values" {
    own get = reflect.Tuple.get_element;
    assert.equal(
        [0, 1].map((index: int) -> string {
            string.from(get((1.5, "a"), index))
        }),
        ["1.5", "a"],
    );

    own re = baml.regex.new("^[0-9]+$");
    borrow has_match = re.has_match;
    assert.equal(["12", "a1"].map((s: string) -> bool { has_match(s) }), [
        true,
        false,
    ]);

    own failed = {
        borrow _ = get((1, 2), 7);
        "ok"
    } catch (e) {
        reflect.errors.InvalidArgument => "out of range",
    };
    assert.equal(failed, "out of range")
}
