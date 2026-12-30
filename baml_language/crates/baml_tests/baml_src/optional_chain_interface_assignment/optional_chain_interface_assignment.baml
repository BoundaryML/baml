// `x?.field = v` on an interface field must store like `x.field = v` does,
// through the receiver's impl, and be skipped whole when the chain is null.
interface Named {
    name: string,
    count: int,
}

class Dog {
    name: string,
    count: int,
    implements Named {}
}

// Its fields sit under other names, so a store that ignores the impl misses.
class Cat {
    lives: int,
    label: string,
    implements Named {
        name as label,
        count as lives,
    }
}

class Owner {
    favorite: Named,
    spare: Named?,
    either: Dog | Cat,
}

class Inner {
    f: int,
}

interface HasInner {
    inner: Inner,
    xs: int[],
}

class Holder {
    inner: Inner,
    xs: int[],
    implements HasInner {}
}

function new_cat() -> Cat {
    Cat {
        lives: 1,
        label: "old",
    }
}

function logged<T>(log: string[], entry: string, value: T) -> T {
    log.push(entry);
    value
}

function set_name(x: Named?, log: string[]) -> void {
    x?.name = logged(log, "rhs", "new");
}

function set_class_name(x: Dog?, log: string[]) -> void {
    x?.name = logged(log, "rhs", "new");
}

function add_count(x: Named?, log: string[]) -> void {
    x?.count += logged(log, "rhs", 5);
}

function set_bounded<T extends Named>(x: T?) -> void {
    x?.name = "new";
}

function set_union(x: Dog | Cat | null) -> void {
    x?.name = "new";
}

function set_favorite(owner: Owner?) -> void {
    owner?.favorite.name = "new";
    owner?.favorite.count += 5;
}

function set_either(owner: Owner?) -> void {
    owner?.either.name = "new";
}

function set_spare(owner: Owner?) -> void {
    owner?.spare?.name = "new";
    owner?.spare?.count += 5;
}

function set_first(xs: Named[]?) -> void {
    xs?.[0].name = "new";
}

function set_through_interface(x: HasInner?) -> void {
    x?.inner.f = 9;
    x?.inner.f += 1;
    x?.xs[0] = 7;
}

function set_and_rebind(x: Named?, other: Named?) -> void {
    x?.name = {
        x = other;
        "new"
    };
}

test "an interface field is stored through the impl" {
    let log: string[] = [];
    let dog = Dog {
        name: "old",
        count: 1,
    };
    let cat = new_cat();
    set_name(dog, log);
    set_name(cat, log);
    assert.equal(dog.name, "new");
    assert.equal(cat.label, "new");
    assert.equal(cat.lives, 1);
    assert.equal(log, ["rhs", "rhs"])
}

test "an interface field is updated by a compound assignment" {
    let log: string[] = [];
    let cat = new_cat();
    add_count(cat, log);
    assert.equal(cat.lives, 6);
    assert.equal(cat.label, "old");
    assert.equal(log, ["rhs"])
}

test "a null receiver skips the right side for interfaces and classes" {
    let log: string[] = [];
    set_name(null, log);
    set_class_name(null, log);
    add_count(null, log);
    assert.equal(log, [])
}

test "a class receiver evaluates the right side once" {
    let log: string[] = [];
    let dog = Dog {
        name: "old",
        count: 1,
    };
    set_class_name(dog, log);
    assert.equal(dog.name, "new");
    assert.equal(log, ["rhs"])
}

test "the receiver is evaluated once and before the right side" {
    let log: string[] = [];
    let cat = new_cat();
    let some: Named? = cat;
    let none: Named? = null;
    logged(log, "receiver", some)?.name = logged(log, "rhs", "new");
    logged(log, "receiver", some)?.count += logged(log, "rhs", 5);
    logged(log, "null receiver", none)?.name = logged(log, "rhs", "new");
    assert.equal(cat.label, "new");
    assert.equal(cat.lives, 6);
    assert.equal(log, ["receiver", "rhs", "receiver", "rhs", "null receiver"])
}

test "the store lands in the receiver read before the right side" {
    let first = new_cat();
    let second = new_cat();
    set_and_rebind(first, second);
    assert.equal(first.label, "new");
    assert.equal(second.label, "old")
}

test "bounded and union receivers store through their shared interface" {
    let bounded = new_cat();
    set_bounded<Cat>(bounded);
    set_bounded<Cat>(null);
    assert.equal(bounded.label, "new");
    let member = new_cat();
    set_union(member);
    set_union(null);
    assert.equal(member.label, "new")
}

test "an interface field after a longer chain is stored" {
    let favorite = new_cat();
    let spare = new_cat();
    let either = new_cat();
    let owner = Owner {
        favorite: favorite,
        spare: spare,
        either: either,
    };
    set_favorite(owner);
    set_spare(owner);
    set_either(owner);
    assert.equal(favorite, Cat {
        lives: 6,
        label: "new",
    });
    assert.equal(spare, Cat {
        lives: 6,
        label: "new",
    });
    assert.equal(either.label, "new");
    owner.spare = null;
    set_spare(owner);
    assert.equal(spare.lives, 6);
    set_favorite(null);
    set_spare(null);
    set_either(null);
    let first = new_cat();
    set_first([first]);
    set_first(null);
    assert.equal(first.label, "new")
}

test "class fields and indexes behind an interface field are stored" {
    let holder = Holder {
        inner: Inner { f: 1 },
        xs: [1, 2],
    };
    set_through_interface(holder);
    set_through_interface(null);
    assert.equal(holder.inner.f, 10);
    assert.equal(holder.xs, [7, 2])
}
