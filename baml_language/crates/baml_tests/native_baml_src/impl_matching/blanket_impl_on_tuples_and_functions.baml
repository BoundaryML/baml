// A blanket impl covers every concrete type, and a tuple and a function are
// concrete types like any other.

interface BtfLabel {
    function btf_label(self) -> string throws never;

    function btf_twice(self) -> string throws never {
        `${self.btf_label()} ${self.btf_label()}`
    }
}

implement<T> BtfLabel for T {
    function btf_label(self) -> string throws never {
        `<${reflect.Type.of<Self>().to_string()}>`
    }
}

// Reached from a tuple or a function only through its bound on `T`.
interface BtfShown {
    function btf_shown(self) -> string throws never;
}

implement<T extends BtfLabel & baml.Concrete> BtfShown for T {
    function btf_shown(self) -> string throws never {
        `shown ${self.btf_label()}`
    }
}

class BtfBox<T> {
    item: T,
}

// The impl applies to a `BtfBox` whose argument satisfies the bound. When it
// does not, `default implements` below is what runs.
interface BtfPick {
    function btf_pick(self) -> string throws never;
}

default implements<T> BtfPick for T {
    function btf_pick(self) -> string throws never {
        "default"
    }
}

implement<T extends BtfLabel> BtfPick for BtfBox<T> {
    function btf_pick(self) -> string throws never {
        `box of ${self.item.btf_label()}`
    }
}

class BtfPoint {
    x: int,
}

type BtfFn = (int) -> int throws never;

function btf_double(x: int) -> int throws never {
    x * 2
}

function btf_as_interface(value: BtfLabel) -> string throws never {
    value.btf_twice()
}

function btf_bounded<T extends BtfLabel>(value: T) -> string throws never {
    value.btf_label()
}

function btf_pick_as_interface(value: BtfPick) -> string throws never {
    value.btf_pick()
}

function btf_concrete_type<T extends baml.Concrete>() -> reflect.Type throws never {
    T.type()
}

function btf_pair_of<A, B>(own a: A, own b: B) -> string throws never {
    (a, b).btf_label()
}

function btf_union(value: (int, int) | BtfFn | int) -> string throws never {
    value.btf_label()
}

function btf_erased(value: unknown) -> string throws never {
    match (value) {
        borrow label: BtfLabel => label.btf_label(),
        _ => "not a BtfLabel",
    }
}

test "blanket_impl_method_on_int_and_class" {
    own n = 1;
    own point = BtfPoint { x: 1 };
    assert.equal(n.btf_twice(), "<int> <int>");
    assert.equal(btf_as_interface(n), "<int> <int>");
    assert.equal(point.btf_label(), btf_bounded(point));
}

test "blanket_impl_method_on_tuple" {
    own pair = (1, "a");
    assert.equal(pair.btf_label(), "<(int, string)>");
    assert.equal(pair.btf_twice(), "<(int, string)> <(int, string)>");
    assert.equal(btf_as_interface(pair), "<(int, string)> <(int, string)>");
    assert.equal(btf_bounded(pair), "<(int, string)>");
    assert.equal(pair.btf_shown(), "shown <(int, string)>");
    assert.equal(btf_pair_of(true, own pair), "<(bool, (int, string))>");
}

test "blanket_impl_method_on_function" {
    own double = btf_double;
    own label = "<(int) -> int throws never>";
    assert.equal(double.btf_label(), label);
    assert.equal(double.btf_twice(), `${label} ${label}`);
    assert.equal(btf_as_interface(double), `${label} ${label}`);
    assert.equal(btf_bounded(double), label);
    assert.equal(double.btf_shown(), `shown ${label}`);
}

test "blanket_impl_method_on_capturing_lambda" {
    own offset = 3;
    own shift = (x: int) -> int throws never { x + offset };
    assert.equal(shift.btf_label(), "<(int) -> int throws never>");
    assert.equal(btf_as_interface(shift), shift.btf_twice());
}

test "blanket_impl_method_on_erased_tuple_and_function" {
    assert.equal(btf_union((1, 2)), "<(int, int)>");
    assert.equal(btf_union(btf_double), "<(int) -> int throws never>");
    assert.equal(btf_erased((1, 2)), "<(int, int)>");
    assert.equal(btf_erased(btf_double), "<(int) -> int throws never>");
}

test "concrete_type_of_tuple_and_function" {
    assert.equal(
        btf_concrete_type<(int, string)>(),
        reflect.Type.of<(int, string)>(),
    );
    assert.equal(btf_concrete_type<BtfFn>(), reflect.Type.of<BtfFn>());
}

// Before tuples and functions counted, the direct call ran `default` while the
// call through the interface ran the impl, on the same value.
test "bound_met_by_a_blanket_impl_selects_the_same_impl_everywhere" {
    own tuples = BtfBox<(int, int)> { item: (1, 2) };
    assert.equal(tuples.btf_pick(), "box of <(int, int)>");
    assert.equal(btf_pick_as_interface(tuples), "box of <(int, int)>");
    own functions = BtfBox<BtfFn> { item: btf_double };
    assert.equal(functions.btf_pick(), "box of <(int) -> int throws never>");
    assert.equal(
        btf_pick_as_interface(functions),
        "box of <(int) -> int throws never>",
    );
}
