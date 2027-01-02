// The `reflect.Function` view and `reflect.signature` of a function with an
// optional parameter and a declared throw, and `reflect.call_any` on it:
// argument errors carry the argument and both types, the callee's throw
// propagates, an async lambda runs to completion, and generic functions run
// once pinned or specialized but are refused unspecialized.

/// Adds two numbers with an optional step.
function add_step(a: int, step: int = 1) -> int throws string {
    if (a < 0) { throw "neg"; }
    a + step
}

function id_generic<T>(own x: T) -> T throws never { x }

function call_error(own args: map<string, unknown>) -> reflect.InvalidArgumentError? {
    own f: reflect.SharedFunction<Returns = int, Throws = string> = add_step;
    {
        own _ = f.call_dynamic(own args);
        null
    } catch (e) {
        own err: reflect.InvalidArgumentError => err,
        _ => null,
    }
}

test "the function view lists parameters with optionality" {
    own f = reflect.Type.of_value(add_step).as_function() ?? throw "fn_kind";
    own ps = f.params();
    assert.equal(ps.length(), 2)
    assert.equal(ps[0].name, "a")
    assert.is_true(ps[0].type == int.type())
    assert.is_true(!ps[0].optional)
    assert.equal(ps[1].name, "step")
    assert.is_true(ps[1].type == int.type())
    assert.is_true(ps[1].optional)
    assert.is_true(f.return_type() == int.type())
    assert.is_true(f.throws_type() == string.type())
}

test "signature splits required and optional parameters" {
    own sig = reflect.signature(add_step);
    assert.equal(sig.name, "add_step")
    assert.equal(sig.args.length(), 1)
    assert.equal(sig.args[0].name, "a")
    assert.equal(sig.opts.length(), 1)
    assert.is_true(sig.returns == int.type())
    assert.is_true(sig.errors == string.type())
    assert.equal(sig.docstring, "Adds two numbers with an optional step.")
}

// A missing argument is reported as `got never`.
test "call_any reports a missing argument" {
    own err = call_error({}) ?? throw "no error";
    assert.equal(err.argument, "a")
    assert.is_true(err.expected == int.type())
    assert.is_true(err.got == reflect.Type.of<never>())
}

test "call_any reports an unknown argument" {
    own err = call_error({ "a": 1, "bogus": true }) ?? throw "no error";
    assert.equal(err.argument, "bogus")
    assert.is_true(err.got == bool.type())
}

test "call_any reports an argument of the wrong type" {
    own err = call_error({ "a": "oops" }) ?? throw "no error";
    assert.equal(err.argument, "a")
    assert.is_true(err.expected == int.type())
    assert.is_true(err.got == string.type())
}

test "call_any through a bare AnyFunction fills the default" {
    own bare: reflect.AnyFunction = add_step;
    own result = match (bare) {
        borrow sf: reflect.SharedFunction => sf.call_dynamic({ "a": 5 }) catch (e) { _ => -1 },
        _ => -1,
    };
    assert.equal(result, 6)
}

test "call_any runs a lambda that spawns and awaits" {
    own async_fn: reflect.SharedFunction<Returns = int, Throws = never> = (x: int) -> int throws never {
        scope {
            own fut = spawn { x * 3 };
            await fut
        }
    };
    assert.equal(async_fn.call_dynamic({ "x": 14 }), 42)
}

test "call_any propagates the callee's declared throw" {
    own f: reflect.SharedFunction<Returns = int, Throws = string> = add_step;
    own thrown = {
        own _ = f.call_dynamic({ "a": -1 });
        "none"
    } catch (e) {
        own s: string => s,
        _ => "other",
    };
    assert.equal(thrown, "neg")
}

test "get_function refuses an unspecialized generic" {
    own code = {
        own _ = reflect.Package.current().get_function<reflect.AnyFunction>(
            "reflect_call_any_phase1.function_kinds_and_call_any.id_generic",
        );
        "none"
    } catch (e) {
        own ce: reflect.errors.CompilationError => ce.diagnostics[0].code,
        _ => "other",
    };
    assert.equal(code, "E0165")
}

test "call_any runs a pinned or explicitly specialized generic" {
    own pinned: reflect.SharedFunction<Returns = int, Throws = never> = id_generic;
    assert.equal(pinned.call_dynamic({ "x": 33 }), 33)
    own realized: reflect.SharedFunction<Returns = int, Throws = never> = id_generic<int>;
    assert.equal(realized.call_dynamic({ "x": 77 }), 77)
}
