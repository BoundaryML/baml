// First-class values for compiler-lowered builtins (`log.*`,
// `reflect.Package.current`, `baml.spawn.__spawn`) via synthesized MIR thunks,
// and demoted native builtins (`reflect.Type.of`, `baml.future.__await_any`).

function apply_log(f: (unknown) -> void throws never) -> void {
    f("value");
}

function returned_log() -> (unknown) -> void throws never {
    log.info
}

function default_log(f: (unknown) -> void throws never = log.warn) -> void {
    f("from_default");
}

test "log_builtins_as_first_class_values" {
    let info_fn = log.info;
    info_fn("bound");
    info_fn("named", event_name = "evt");
    info_fn(data = "kw", event_name = "kw_evt");

    let debug_fn = log.debug;
    debug_fn("dbg");

    let warn_fn = log.warn;
    warn_fn("wrn");

    let err_fn = log.error;
    err_fn("err");

    apply_log(log.info);
    let r = returned_log();
    r("returned");
    default_log();

    let g = () -> void {
        let l = log.debug;
        l("inside_lambda");
    };
    g();

    let maybe_log: ((unknown) -> void throws never)? = log.info;
    maybe_log?.("optional_call");
    (log.info)("parenthesized");
    assert.is_true(true)
}

test "reflect_package_current_as_first_class_value" {
    let current = reflect.Package.current;
    assert.equal(current(), reflect.Package.current())
}

test "reflect_type_of_as_first_class_value" {
    let int_type = reflect.Type.of<int>;
    let str_type = reflect.Type.of<string>;
    assert.equal(int_type(), reflect.Type.of<int>());
    assert.equal(str_type(), reflect.Type.of<string>());
    assert.is_true(int_type() != str_type())
}

test "spawn_as_first_class_value" {
    let launch = baml.spawn.__spawn<int, never>;
    let fut = launch(baml.spawn.Plan.new(body = () -> int { 42 }));
    assert.equal(await fut, 42)
}

test "await_any_as_first_class_value" {
    let first = baml.future.__await_any<int, never>;
    let f1 = spawn { 10 };
    let f2 = spawn { 20 };
    let idx = first([f1, f2]);
    assert.is_true(idx == 0 || idx == 1);
    let _ = await f1;
    let _ = await f2;
}
