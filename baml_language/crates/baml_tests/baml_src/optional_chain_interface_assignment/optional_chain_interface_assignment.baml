// `x?.field = v` on an interface field must store like `x.field = v` does,
// through the receiver's impl, and be skipped whole when the chain is null.
interface Named {
    name: string,
    count: int,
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
    pet: Named,
}

function new_cat() -> Cat {
    Cat {
        lives: 1,
        label: "old",
    }
}

function set_name(x: Named?) -> void {
    x?.name = "new";
}

function add_count(x: Named?) -> void {
    x?.count += 5;
}

function set_pet_name(owner: Owner?) -> void {
    owner?.pet.name = "new";
}

function logged<T>(log: string[], entry: string, value: T) -> T {
    log.push(entry);
    value
}

test "an interface field is stored through the impl" {
    let cat = new_cat();
    set_name(cat);
    assert.equal(cat, Cat {
        lives: 1,
        label: "new",
    })
}

test "an interface field is updated by a compound assignment" {
    let cat = new_cat();
    add_count(cat);
    assert.equal(cat, Cat {
        lives: 6,
        label: "old",
    })
}

test "an interface field later in the chain is stored" {
    let cat = new_cat();
    set_pet_name(Owner { pet: cat });
    set_pet_name(null);
    assert.equal(cat.label, "new")
}

test "the receiver runs once, then the right side unless it is null" {
    let log: string[] = [];
    let some: Named? = new_cat();
    let none: Named? = null;
    logged(log, "some", some)?.name = logged(log, "rhs", "new");
    logged(log, "some", some)?.count += logged(log, "rhs", 5);
    logged(log, "none", none)?.name = logged(log, "rhs", "new");
    logged(log, "none", none)?.count += logged(log, "rhs", 5);
    assert.equal(log, ["some", "rhs", "some", "rhs", "none", "none"])
}
