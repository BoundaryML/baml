class Box {
    mut n: int,
}

function takes_mut(mut b: Box) -> int throws never {
    b.n += 1;
    b.n
}

function takes_own(own b: Box) -> int throws never {
    b.n
}

function takes_mut_union(mut xs: (int | string)[]) -> int throws never {
    xs.push("hi");
    xs.length()
}

function lends_first(xs: int[]) -> int lends { xs } throws never {
    lend xs[0];
}

function half(x: float) -> float throws never {
    x / 2.0
}

function run_case() -> string throws unknown {
    // 1. Direct positional call with wrong mark (look passed where `mut` expected)
    own b1 = Box { n: 10 };
    own f_mut: reflect.SharedFunction = takes_mut;
    own e1 = {
        f_mut(b1);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "wrong-mark-mut",
        _ => "other",
    };

    // 2. Direct positional call with wrong mark (`mut` passed where `own` expected)
    own f_own: reflect.SharedFunction = takes_own;
    own e2 = {
        f_own(mut b1);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "wrong-mark-own",
        _ => "other",
    };

    // 3. Direct positional call with wrong `mut` type (`int[]` passed to `mut (int | string)[]`)
    own ints = [1, 2];
    own f_mut_union: reflect.SharedFunction = takes_mut_union;
    own e3 = {
        f_mut_union(mut ints);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "wrong-mut-type",
        _ => "other",
    };

    // 4. Calling a `lends` function dynamically (both direct and `call_dynamic`) throws
    own f_lend: reflect.SharedFunction = lends_first;
    own e4 = {
        f_lend(ints);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "lends-direct",
        _ => "other",
    };
    own lend_args: map<string, unknown> = { "xs": [1, 2] };
    own e5 = {
        f_lend.call_dynamic(own lend_args);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "lends-dynamic",
        _ => "other",
    };

    // 5. `call_dynamic(own args, allow_coercion = false)` rejects int->float,
    //    `call_dynamic(own args, allow_coercion = true)` coerces int->float.
    own f_half: reflect.SharedFunction = half;
    own strict_args: map<string, unknown> = { "x": 5 };
    own e6 = {
        f_half.call_dynamic(own strict_args, allow_coercion = false);
        "ok"
    } catch (e) {
        borrow _: reflect.InvalidArgumentError => "strict-rejected",
        _ => "other",
    };
    own coerce_args: map<string, unknown> = { "x": 5 };
    own coerced = f_half.call_dynamic(own coerce_args, allow_coercion = true);
    own s7 = match (coerced) {
        borrow v: float => v.to_string(),
        _ => "bad",
    };

    e1 + "|" + e2 + "|" + e3 + "|" + e4 + "|" + e5 + "|" + e6 + "|" + s7
}

test "dynamic_call_errors_and_coercion" {
    assert.equal(
        run_case(),
        "wrong-mark-mut|wrong-mark-own|wrong-mut-type|lends-direct|lends-dynamic|strict-rejected|2.5",
    )
}
