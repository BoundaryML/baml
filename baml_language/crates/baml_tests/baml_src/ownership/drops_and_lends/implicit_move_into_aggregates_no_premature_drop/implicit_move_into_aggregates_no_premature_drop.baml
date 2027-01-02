class Inner {
    tag: string,
    mut alive: bool,
    events: baml.sync.Mutex<string[]>,
    implements baml.Drop {
        function drop(last self) -> void throws never {
            self.alive = false;
            self.events.with((ev) -> {
                ev.push("drop:" + self.tag);
            });
        }
    }
}

class Outer {
    mut inner: Inner,
}

class View {
    inner: Inner,
}

function make_outer(ev: baml.sync.Mutex<string[]>) -> Outer throws never {
    own w = Inner {
        tag: "obj",
        alive: true,
        events: ev.clone(),
    };
    Outer { inner: w }
}

function make_array(ev: baml.sync.Mutex<string[]>) -> Inner[] throws never {
    own w = Inner {
        tag: "arr",
        alive: true,
        events: ev.clone(),
    };
    [w]
}

function make_tuple(ev: baml.sync.Mutex<string[]>) -> (Inner, int) throws never {
    own w = Inner {
        tag: "tup",
        alive: true,
        events: ev.clone(),
    };
    (w, 7)
}

function make_map(ev: baml.sync.Mutex<string[]>) -> map<string, Inner> throws never {
    own w = Inner {
        tag: "map",
        alive: true,
        events: ev.clone(),
    };
    { "k": w }
}

function run_case() -> string throws never {
    own ev = baml.sync.Mutex.new<string[]>([]);
    own states = "";
    {
        own o = make_outer(ev);
        own a = make_array(ev);
        own t = make_tuple(ev);
        own m = make_map(ev);
        // Borrow view does NOT move `w` — `w` must still drop at scope exit!
        own w_view = Inner {
            tag: "view",
            alive: true,
            events: ev.clone(),
        };
        borrow v = View { inner: w_view };
        states = o.inner.alive.to_string()
            + ":"
            + a[0].alive.to_string()
            + ":"
            + t.0.alive.to_string()
            + ":"
            + m["k"].alive.to_string()
            + ":"
            + v.inner.alive.to_string();
    }
    states + "|" + ev.with((xs) -> { xs.join(",") })
}

test "implicit move into aggregates has no premature drop" {
    assert.equal(
        run_case(),
        "true:true:true:true:true|drop:view,drop:map,drop:tup,drop:arr,drop:obj",
    )
}
