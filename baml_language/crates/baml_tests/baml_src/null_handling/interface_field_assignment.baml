// Assignment through `?.` to a field of an interface. The slot depends on the
// implementor, so the store dispatches on the receiver, once the chain has
// reached it.

interface NhCounted {
    count: int,
    label: string?,
}

class NhCounter {
    count: int,
    label: string?,
    implements NhCounted {}
}

// Its interface fields sit in other slots than `NhCounter`'s.
class NhPaddedCounter {
    padding: string,
    label: string?,
    more_padding: string,
    count: int,
    implements NhCounted {}
}

interface NhLinked {
    inner: NhCounted?,
    always: NhCounted,
}

class NhLink {
    always: NhCounted,
    inner: NhCounted?,
    implements NhLinked {}
}

function nh_counter(count: int) -> NhCounter {
    NhCounter {
        count: count,
        label: null,
    }
}

function nh_padded(count: int) -> NhPaddedCounter {
    NhPaddedCounter {
        padding: "a",
        label: null,
        more_padding: "b",
        count: count,
    }
}

function nh_iface_set(x: NhCounted?, value: int) -> void {
    x?.count = value;
}

function nh_iface_add(x: NhCounted?, value: int) -> void {
    x?.count += value;
}

test "interface_field_assign_writes" {
    let counter = nh_counter(1);
    nh_iface_set(counter, 5);
    assert.equal(counter.count, 5);

    let padded = nh_padded(1);
    nh_iface_set(padded, 6);
    assert.equal(padded.count, 6);
    assert.equal(padded.padding, "a");
    assert.equal(padded.more_padding, "b")
}

test "interface_field_compound_assign_writes" {
    let counter = nh_counter(1);
    nh_iface_add(counter, 5);
    assert.equal(counter.count, 6);

    let padded = nh_padded(2);
    nh_iface_add(padded, 5);
    assert.equal(padded.count, 7)
}

function nh_iface_rhs_runs(x: NhCounted?) -> int {
    let runs = 0;
    let bump = () -> int {
        runs += 1;
        runs
    };
    x?.count = bump();
    x?.count += bump();
    runs
}

test "interface_field_assign_null_skips_the_value" {
    assert.equal(nh_iface_rhs_runs(null), 0);
    let counter = nh_counter(0);
    assert.equal(nh_iface_rhs_runs(counter), 2);
    assert.equal(counter.count, 3)
}

function nh_iface_nullable_field(x: NhCounted?, label: string?) -> void {
    x?.label = label;
}

test "interface_nullable_field_assign" {
    let padded = nh_padded(0);
    nh_iface_nullable_field(padded, "set");
    assert.equal(padded.label, "set");
    nh_iface_nullable_field(padded, null);
    assert.equal(padded.label, null)
}

function nh_iface_deep(x: NhLinked?) -> void {
    x?.inner?.count = 10;
    x?.inner?.count += 1;
    x?.always.count = 20;
    x?.always.count += 1;
}

test "interface_field_assign_through_deeper_chains" {
    let inner = nh_padded(0);
    let always = nh_counter(0);
    nh_iface_deep(NhLink {
        always: always,
        inner: inner,
    });
    assert.equal(inner.count, 11);
    assert.equal(always.count, 21);

    let alone = nh_counter(0);
    nh_iface_deep(NhLink {
        always: alone,
        inner: null,
    });
    assert.equal(alone.count, 21);
    nh_iface_deep(null)
}

function nh_iface_replace_link(x: NhLinked?, inner: NhCounted) -> void {
    x?.inner = inner;
}

test "interface_field_assign_stores_an_interface_value" {
    let link = NhLink {
        always: nh_counter(0),
        inner: null,
    };
    nh_iface_replace_link(link, nh_padded(4));
    assert.equal(link.inner?.count, 4)
}

function nh_iface_union(x: (NhCounter | NhPaddedCounter)?) -> void {
    x?.count = 30;
    x?.count += 1;
}

test "interface_field_assign_on_a_union" {
    let padded = nh_padded(0);
    nh_iface_union(padded);
    assert.equal(padded.count, 31);
    let counter = nh_counter(0);
    nh_iface_union(counter);
    assert.equal(counter.count, 31);
    nh_iface_union(null)
}

function nh_iface_generic<T extends NhCounted>(x: T?) -> void {
    x?.count = 40;
    x?.count += 1;
}

test "interface_field_assign_on_a_bounded_type_parameter" {
    let padded = nh_padded(0);
    nh_iface_generic<NhPaddedCounter>(padded);
    assert.equal(padded.count, 41);
    nh_iface_generic<NhPaddedCounter>(null)
}

function nh_iface_elements(xs: NhCounted[]?) -> void {
    xs?.[0].count = 50;
    xs?.[0].count += 1;
}

test "interface_field_assign_on_an_element" {
    let padded = nh_padded(0);
    nh_iface_elements([padded]);
    assert.equal(padded.count, 51);
    nh_iface_elements(null)
}

// The receiver is evaluated once, before the value.
test "interface_field_assign_evaluates_the_receiver_once" {
    let calls = 0;
    let counter = nh_counter(1);
    let get = () -> NhCounted? {
        calls += 1;
        counter
    };
    get()?.count += calls * 10;
    assert.equal(calls, 1);
    assert.equal(counter.count, 11)
}

function nh_iface_reassigned(x: NhCounted?, other: NhCounted) -> void {
    x?.count = {
        x = other;
        60
    };
}

test "interface_field_assign_keeps_its_receiver" {
    let counter = nh_counter(0);
    let other = nh_counter(0);
    nh_iface_reassigned(counter, other);
    assert.equal(counter.count, 60);
    assert.equal(other.count, 0)
}
