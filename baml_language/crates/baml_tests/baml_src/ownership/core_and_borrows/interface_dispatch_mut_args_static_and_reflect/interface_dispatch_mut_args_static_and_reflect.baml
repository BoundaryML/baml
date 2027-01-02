class Counter {
    mut n: int,
}

interface Ticker {
    function tick(mut self, mut c: Counter) -> void throws never;
    function tick_immut_self(self, mut c: Counter) -> void throws never;
}

class LocalTicker {
    mut step: int,

    implements Ticker {
        function tick(mut self, mut c: Counter) -> void throws never {
            c.n = c.n + self.step;
            self.step = self.step + 1;
        }
        function tick_immut_self(self, mut c: Counter) -> void throws never {
            c.n = c.n + self.step * 10;
        }
    }
}

function run_case() -> string throws unknown {
    // 1. Static interface dispatch (mut self + mut arg, immut self + mut arg, unbound Ticker.tick)
    own lt: Ticker = LocalTicker { step: 2 };
    own c = Counter { n: 0 };
    lt.tick(mut c);
    lt.tick_immut_self(mut c);
    Ticker.tick(mut lt, mut c);
    own s1 = c.n.to_string();

    // 2. reflect.Package.compile interface dispatch (mut self + mut arg, immut self + mut arg)
    own code = `
        class DynTicker {
            mut mul: int,
            implements host.ownership.core_and_borrows.interface_dispatch_mut_args_static_and_reflect.Ticker {
                function tick(mut self, mut c: host.ownership.core_and_borrows.interface_dispatch_mut_args_static_and_reflect.Counter) -> void throws never {
                    c.n = c.n + self.mul;
                    self.mul = self.mul + 1;
                }
                function tick_immut_self(self, mut c: host.ownership.core_and_borrows.interface_dispatch_mut_args_static_and_reflect.Counter) -> void throws never {
                    c.n = c.n + self.mul * 100;
                }
            }
        }
        function make() -> host.ownership.core_and_borrows.interface_dispatch_mut_args_static_and_reflect.Ticker throws never { DynTicker { mul: 5 } }
    `;
    own pkg = reflect.Package.compile({ "mod.baml": code }, packages = {
        "host": reflect.Package.root(),
    });
    own make_fn = pkg.get_function<() -> Ticker throws never>("make");
    own dt = make_fn();
    own c2 = Counter { n: 0 };
    dt.tick(mut c2);
    dt.tick_immut_self(mut c2);
    Ticker.tick(mut dt, mut c2);
    own s2 = c2.n.to_string();

    s1 + "|" + s2
}

// Local: 0 + 2 = 2 (step->3), 2 + 30 = 32, 32 + 3 = 35
// Dyn:   0 + 5 = 5 (mul->6),  5 + 600 = 605, 605 + 6 = 611
test "interface dispatch mut args static and reflect" {
    assert.equal(run_case(), "35|611")
}
