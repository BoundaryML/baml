class Box {
    mut n: int,
}

function inc(mut b: Box, delta: int) -> int throws never {
    b.n += delta;
    b.n
}

function add_two(a: int, b: int) -> int throws never {
    a + b
}

function invoke_kind(own f: reflect.AnyFunction) -> string throws unknown {
    match (own f) {
        borrow g: reflect.SharedFunction => {
            g();
            g();
            "shared"
        },
        borrow mut g: reflect.MutFunction => {
            g();
            g();
            "mut"
        },
        own g: reflect.OnceFunction => {
            g();
            "once"
        },
    }
}

function invoke_mut(mut f: reflect.MutFunction) -> string throws unknown {
    f();
    f();
    "mut"
}

function test_mut_fn() -> string throws unknown {
    own counter = 0;
    own kind = invoke_mut(() -> |mut counter| {
        counter += 1;
    });
    kind + ":" + counter.to_string()
}

function run_case() -> string throws unknown {
    own shared_hits = baml.sync.Mutex.new(0);
    own hits_handle = shared_hits.clone();
    own s_fn: reflect.AnyFunction = () -> |own hits_handle| {
        hits_handle.with((h) -> {
            h += 1;
        });
    };
    own k1 = invoke_kind(own s_fn);
    own k2 = test_mut_fn();

    own payload = [1, 2, 3];
    own o_fn: reflect.AnyFunction = () -> |own payload| {
        drop payload;
    };
    own k3 = invoke_kind(own o_fn);

    // Direct positional dynamic call with `mut` argument
    own b = Box { n: 10 };
    own f_inc: reflect.SharedFunction = inc;
    f_inc(mut b, 5);

    // Named `call_dynamic(own args)`
    own f_add: reflect.SharedFunction = add_two;
    own args: map<string, unknown> = { "a": 20, "b": 22 };
    own sum = f_add.call_dynamic(own args);

    own h_val = shared_hits.with((h) -> { h });
    own sum_str = match (sum) {
        borrow n: int => n.to_string(),
        _ => "bad",
    };

    k1 + ":" + h_val.to_string() + "|" + k2 + "|" + k3 + "|" + b.n.to_string() + "|" + sum_str
}

test "any_function_dynamic_calls" {
    assert.equal(run_case(), "shared:2|mut:2|once|15|42")
}
