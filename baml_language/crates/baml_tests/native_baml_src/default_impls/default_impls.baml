// End-to-end runtime tests for BEP-104 (`default implements<T> I for T`) across
// both Cranelift Native and WebAssembly backends:
// - Pure-BAML reflection default impl using `reflect.AnyClass` + BEP-102 `@Min` tags
// - Explicit `implements Check` on `Money` replacing default (direct + `.upcast<Check>()`)
// - Nested override dispatch (`Order { money: Money }`)
// - Interface default method `ok(self)` inherited by both explicit and default impls
// - Unconstrained generic `<T>` (no `T extends Check` bound!)
// - Union `Order | Money` dispatch
// - Erased `unknown` dispatch
// - `reflect.Type.implements` recognizing `default implements`
// - Dynamic `reflect.Package.compile` class dispatched through host `default implements`

class Min {
    value: int,

    implements reflect.Tag {}
    implements reflect.FieldTag {
        function build_tag(value: int = 0) -> Self throws never {
            Min { value: value }
        }
    }
}

class ValidationError {
    field: string,
    message: string,
}

interface Check {
    function check(self) -> ValidationError[] throws never;

    function ok(self) -> bool throws never {
        self.check().length() == 0
    }
}

default implements<T> Check for T {
    function check(self) -> ValidationError[] throws never {
        check_reflect(self)
    }
}

function check_reflect(value: unknown) -> ValidationError[] throws never {
    own errors: ValidationError[] = [];
    match (value) {
        borrow obj: reflect.AnyClass => {
            borrow fields = obj.list_fields();
            for (borrow field in fields) {
                borrow fval: unknown = field.value<unknown>() catch (e) { _ => null };
                own min_tag = field.tag<Min>();
                if (min_tag != null) {
                    match (fval) {
                        borrow n: int => {
                            if (n < min_tag.value) {
                                errors.push(ValidationError {
                                    field: field.name,
                                    message: `must be >= ${min_tag.value}`,
                                });
                            }
                        },
                        _ => {},
                    }
                }
                own nested = fval.upcast<Check>().check();
                for (borrow err in nested) {
                    errors.push(ValidationError {
                        field: `${field.name}.${err.field}`,
                        message: err.message,
                    });
                }
            }
        },
        _ => {},
    }
    errors
}

// Works on any unconstrained `T` — no `T extends Check` bound needed.
function run_check<T>(value: T) -> ValidationError[] throws never {
    value.upcast<Check>().check()
}

function run_check_dot<T>(value: T) -> ValidationError[] throws never {
    value.check()
}

function run_ok<T>(value: T) -> bool throws never {
    value.ok()
}

function run_union(value: Order | Money) -> ValidationError[] throws never {
    value.check()
}

function run_erased(value: unknown) -> ValidationError[] throws never {
    value.check()
}

function run_erased_upcast(value: unknown) -> ValidationError[] throws never {
    value.upcast<Check>().check()
}

class Money {
    cents: int,
    currency: string,

    implements Check {
        function check(self) -> ValidationError[] throws never {
            if (self.currency.length() != 3) {
                return [
                    ValidationError {
                        field: "currency",
                        message: "must be ISO-4217",
                    },
                ];
            }
            []
        }
    }
}

class Order {
    id: string,
    @Min(value = 1)
    total_cents: int,
    money: Money,
}

// Another default-impl interface overriding an interface default method too.
interface Describe {
    function label(self) -> string throws never;

    function summary(self) -> string throws never {
        `iface:${self.label()}`
    }
}

default implements<T> Describe for T {
    function label(self) -> string throws never {
        reflect.Type.of<Self>().to_string()
    }

    function summary(self) -> string throws never {
        `default_impl:${self.label()}`
    }
}

class CustomDescribed {
    name: string,

    implements Describe {
        function label(self) -> string throws never {
            self.name
        }
    }
}

class PlainDescribed {
    x: int,
}

test "default implements validates plain class with @Min tag and nested explicit Money override" {
    own valid_order = Order {
        id: "ord-1",
        total_cents: 500,
        money: Money { cents: 500, currency: "USD" },
    };
    assert.equal(valid_order.check().length(), 0);
    assert.equal(valid_order.ok(), true);

    own bad_order = Order {
        id: "ord-2",
        total_cents: 0,
        money: Money { cents: 100, currency: "US" },
    };
    own errs = bad_order.check();
    assert.equal(errs.length(), 2);
    assert.equal(errs[0].field, "total_cents");
    assert.equal(errs[0].message, "must be >= 1");
    assert.equal(errs[1].field, "money.currency");
    assert.equal(errs[1].message, "must be ISO-4217");
    assert.equal(bad_order.ok(), false);
}

test "explicit implements completely replaces default on direct and upcast calls" {
    own bad_money = Money { cents: 10, currency: "U" };
    own good_money = Money { cents: 10, currency: "EUR" };

    own direct_errs = bad_money.check();
    assert.equal(direct_errs.length(), 1);
    assert.equal(direct_errs[0].field, "currency");
    assert.equal(direct_errs[0].message, "must be ISO-4217");

    own upcast_errs = bad_money.upcast<Check>().check();
    assert.equal(upcast_errs.length(), 1);
    assert.equal(upcast_errs[0].field, "currency");

    assert.equal(good_money.ok(), true);
    assert.equal(bad_money.ok(), false);
}

test "explicit impl inherits interface default method rather than default_impl override" {
    own custom = CustomDescribed { name: "alpha" };
    own plain = PlainDescribed { x: 1 };

    // Rule 2: CustomDescribed's explicit `implements Describe` completely replaces
    // `default implements<T> Describe for T`, so `custom.summary()` uses the
    // interface's default method (`iface:alpha`), NOT `default_impl:...`!
    assert.equal(custom.label(), "alpha");
    assert.equal(custom.summary(), "iface:alpha");
    assert.equal(custom.upcast<Describe>().summary(), "iface:alpha");

    // PlainDescribed has no explicit impl, so it uses `default implements`'s `summary`.
    assert.equal(plain.summary().starts_with("default_impl:"), true);
    assert.equal(plain.upcast<Describe>().summary().starts_with("default_impl:"), true);
}

test "unconstrained generic, union, and erased unknown dispatch" {
    own bad_money = Money { cents: 10, currency: "NO" };
    own bad_order = Order {
        id: "ord-3",
        total_cents: -5,
        money: Money { cents: 10, currency: "GBP" },
    };

    // Unconstrained `<T>` (no `T extends Check` bound!)
    assert.equal(run_check(bad_money).length(), 1);
    assert.equal(run_check(bad_money)[0].field, "currency");
    assert.equal(run_check_dot(bad_order).length(), 1);
    assert.equal(run_check_dot(bad_order)[0].field, "total_cents");
    assert.equal(run_check(42).length(), 0);
    assert.equal(run_check("hello").length(), 0);
    assert.equal(run_ok(42), true);
    assert.equal(run_ok(bad_money), false);

    // Union `Order | Money`
    assert.equal(run_union(bad_order).length(), 1);
    assert.equal(run_union(bad_order)[0].field, "total_cents");
    assert.equal(run_union(bad_money).length(), 1);
    assert.equal(run_union(bad_money)[0].field, "currency");

    // Erased `unknown`
    assert.equal(run_erased(bad_order).length(), 1);
    assert.equal(run_erased(bad_money).length(), 1);
    assert.equal(run_erased(123).length(), 0);
    assert.equal(run_erased_upcast(bad_money)[0].message, "must be ISO-4217");
    assert.equal(run_erased_upcast(bad_order)[0].field, "total_cents");
}

test "reflect.Type.implements recognizes default implements across all types" {
    own check_ty = reflect.Type.of<Check>();
    // Primitives
    assert.equal(reflect.Type.of<int>().implements(check_ty), true);
    assert.equal(reflect.Type.of<string>().implements(check_ty), true);
    assert.equal(reflect.Type.of<bool>().implements(check_ty), true);
    assert.equal(reflect.Type.of<float>().implements(check_ty), true);
    assert.equal(reflect.Type.of<null>().implements(check_ty), true);
    // Containers & tuples
    assert.equal(reflect.Type.of<int[]>().implements(check_ty), true);
    assert.equal(reflect.Type.of<string[]>().implements(check_ty), true);
    assert.equal(reflect.Type.of<map<string, int>>().implements(check_ty), true);
    assert.equal(reflect.Type.of<(int, string)>().implements(check_ty), true);
    // Closures / function types
    assert.equal(reflect.Type.of<Fn0>().implements(check_ty), true);
    own closure = () -> int throws never { 42 };
    assert.equal(reflect.Type.of_value(closure).implements(check_ty), true);
    // Classes & enums
    assert.equal(reflect.Type.of<Order>().implements(check_ty), true);
    assert.equal(reflect.Type.of<Money>().implements(check_ty), true);
    assert.equal(reflect.Type.of<Color>().implements(check_ty), true);
}

type Fn0 = () -> int throws never;

enum Color {
    Red,
    Blue,
}

// Static/associated `default implements` method (no `self`) using `reflect.Type.of<Self>()`.
interface MyDecode {
    function decode(raw: string) -> string throws never;
}

default implements<T> MyDecode for T {
    function decode(raw_default: string) -> string throws never {
        `default:${reflect.Type.of<Self>().to_string()}:${raw_default}`
    }
}

implements MyDecode for Money {
    function decode(raw_money: string) -> string throws never {
        `explicit:Money:${raw_money}`
    }
}

function decode_generic<T>(raw: string) -> string throws never {
    (T as MyDecode).decode(raw)
}

test "static default implements method with reflect.Type.of<Self>() and reflect.signature" {
    own order_ty = reflect.Type.of<Order>().to_string();
    own plain_ty = reflect.Type.of<PlainDescribed>().to_string();

    // Direct type-qualified static calls
    assert.equal((Order as MyDecode).decode("abc"), `default:${order_ty}:abc`);
    assert.equal((Money as MyDecode).decode("abc"), "explicit:Money:abc");

    // Unconstrained generic `<T>` static dispatch (no `T extends MyDecode` bound!)
    assert.equal(decode_generic<Order>("g1"), `default:${order_ty}:g1`);
    assert.equal(decode_generic<Money>("g1"), "explicit:Money:g1");
    assert.equal(decode_generic<int>("g1"), "default:int:g1");

    // First-class function values & `reflect.signature` verify exact implementation identity:
    // two non-overriding types (`Order`, `PlainDescribed`) resolve to `default implements`'s
    // `decode(raw_default: string)` while explicit `Money` resolves to `decode(raw_money: string)`.
    own f_order = (Order as MyDecode).decode;
    own f_plain = (PlainDescribed as MyDecode).decode;
    own f_money = (Money as MyDecode).decode;

    own sig_order = reflect.signature(f_order);
    own sig_plain = reflect.signature(f_plain);
    own sig_money = reflect.signature(f_money);

    assert.equal(sig_order.name, "decode");
    assert.equal(sig_plain.name, "decode");
    assert.equal(sig_money.name, "decode");
    assert.equal(sig_order.args.length(), 1);
    assert.equal(sig_order.args[0].name, "raw_default");
    assert.equal(sig_plain.args[0].name, "raw_default");
    assert.equal(sig_money.args[0].name, "raw_money");

    assert.equal(f_order("v1"), `default:${order_ty}:v1`);
    assert.equal(f_plain("v2"), `default:${plain_ty}:v2`);
    assert.equal(f_money("v3"), "explicit:Money:v3");

    // Bound instance method values preserve exact dispatch target too
    own bad_money = Money { cents: 10, currency: "US" };
    own bad_order = Order {
        id: "o1",
        total_cents: 0,
        money: Money { cents: 10, currency: "USD" },
    };
    borrow bm_order = bad_order.upcast<Check>().check;
    borrow bm_money = bad_money.upcast<Check>().check;
    assert.equal(reflect.signature(bm_order).name, "check");
    assert.equal(reflect.signature(bm_money).name, "check");
    assert.equal(bm_order().length(), 1);
    assert.equal(bm_order()[0].field, "total_cents");
    assert.equal(bm_money().length(), 1);
    assert.equal(bm_money()[0].field, "currency");
}

// Regression test for BEP-104 devirtualization soundness:
// A blanket impl bounded by conditional tuple `baml.ops.Compare` must NOT be
// miscompiled to `default implements` when instantiated at `Wrap<(int, int)>`.
class Wrap<T> {
    value: T,
}

implements<T extends baml.ops.Compare> Check for Wrap<T> {
    function check(self) -> ValidationError[] throws never {
        [
            ValidationError {
                field: "wrap_compare",
                message: "explicit-compare-impl",
            },
        ]
    }
}

test "bounded Compare blanket impl on Wrap<(int, int)> calls explicit impl, not default implements" {
    own w_tuple = Wrap<(int, int)> { value: (1, 2) };
    own direct_errs = w_tuple.check();
    assert.equal(direct_errs.length(), 1);
    assert.equal(direct_errs[0].field, "wrap_compare");
    assert.equal(direct_errs[0].message, "explicit-compare-impl");

    own upcast_errs = w_tuple.upcast<Check>().check();
    assert.equal(upcast_errs.length(), 1);
    assert.equal(upcast_errs[0].message, "explicit-compare-impl");

    own generic_errs = run_check(w_tuple);
    assert.equal(generic_errs.length(), 1);
    assert.equal(generic_errs[0].message, "explicit-compare-impl");

    // Non-Compare `Wrap<Order>` falls through to `default implements` (reflects into `value`).
    own w_order = Wrap<Order> {
        value: Order {
            id: "o2",
            total_cents: 0,
            money: Money { cents: 5, currency: "USD" },
        },
    };
    own order_errs = w_order.check();
    assert.equal(order_errs.length(), 1);
    assert.equal(order_errs[0].field, "value.total_cents");
}

// Regression test: required function parameter names are documentation-only, so
// `Wrap<(right: int) -> int throws never>` must match `implements Check for
// Wrap<(left: int) -> int throws never>` at O2 instead of falling back to `default implements`.
type LeftFn = (left: int) -> int throws never;
type RightFn = (right: int) -> int throws never;

implements Check for Wrap<LeftFn> {
    function check(self) -> ValidationError[] throws never {
        [
            ValidationError {
                field: "fn_param_name",
                message: "explicit-fn-impl",
            },
        ]
    }
}

test "devirtualize matches required function parameter names positionally" {
    own w = Wrap<RightFn> {
        value: (right: int) -> int throws never { right + 1 },
    };
    own errs = w.upcast<Check>().check();
    assert.equal(errs.length(), 1);
    assert.equal(errs[0].field, "fn_param_name");
    assert.equal(errs[0].message, "explicit-fn-impl");
}

test "dynamic reflect.Package.compile class dispatches through host default implements" {
    own dyn_pkg = reflect.Package.compile(
        {
            "dyn.baml": `
class DynItem {
    @host.default_impls.Min(value = 5)
    qty: int,
}

function make_bad() -> unknown throws never {
    DynItem { qty: 2 }
}

function make_good() -> unknown throws never {
    DynItem { qty: 10 }
}

function check_dyn(x: unknown) -> host.default_impls.ValidationError[] throws never {
    x.check()
}

function check_host_money_override() -> host.default_impls.ValidationError[] throws never {
    own m = host.default_impls.Money { cents: 10, currency: "US" };
    m.upcast<host.default_impls.Check>().check()
}
`,
        },
        packages = { "host": reflect.Package.current() },
    );

    own make_bad = dyn_pkg.get_function<() -> unknown>("root.make_bad");
    own make_good = dyn_pkg.get_function<() -> unknown>("root.make_good");
    own check_dyn = dyn_pkg.get_function<(unknown) -> ValidationError[]>("root.check_dyn");
    own check_host_money_override =
        dyn_pkg.get_function<() -> ValidationError[]>("root.check_host_money_override");

    own bad_val: unknown = make_bad();
    own good_val: unknown = make_good();

    // `reflect.Type.implements` recognizes dynamic compiled class too!
    assert.equal(reflect.Type.of_value(bad_val).implements(reflect.Type.of<Check>()), true);

    // Dispatch from host on erased dynamic value -> hits host `default implements`!
    own host_errs = run_erased(bad_val);
    assert.equal(host_errs.length(), 1);
    assert.equal(host_errs[0].field, "qty");
    assert.equal(host_errs[0].message, "must be >= 5");
    assert.equal(run_erased(good_val).length(), 0);

    // Dispatch from inside dynamic package directly calling `x.check()`!
    own dyn_errs = check_dyn(bad_val);
    assert.equal(dyn_errs.length(), 1);
    assert.equal(dyn_errs[0].field, "qty");

    // Optimized dynamic compilation MUST preserve host explicit overrides (`Money.check`)!
    own money_errs = check_host_money_override();
    assert.equal(money_errs.length(), 1);
    assert.equal(money_errs[0].field, "currency");
    assert.equal(money_errs[0].message, "must be ISO-4217");
}
