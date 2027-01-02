// `x?.field = v` on an interface field must store like `x.field = v` does,
// through the receiver's impl, and be skipped whole when the chain is null.
interface Named {
    mut name: string,
    mut count: int,
}

// Its fields sit under other names, so a store that ignores the impl misses.
class Cat {
    mut lives: int,
    mut label: string,
    implements Named {
        name as label,
        count as lives,
    }
}

class Owner {
    mut pet: Named,
}

function new_cat() -> Cat {
    Cat {
        lives: 1,
        label: "old",
    }
}

function set_name(mut x: Named?) -> void {
    x?.name = "new";
}

function add_count(mut x: Named?) -> void {
    x?.count += 5;
}

function set_pet_name(mut owner: Owner?) -> void {
    owner?.pet.name = "new";
}

function logged<T>(mut log: string[], entry: string, own value: T) -> T {
    log.push(entry);
    value
}

function logged_ref<T>(mut log: string[], entry: string, mut value: T) -> T lends mut { mut value } {
    log.push(entry);
    lend value
}

test "an interface field is stored through the impl" {
    own cat: Named? = new_cat();
    set_name(mut cat);
    assert.equal(cat, Cat {
        lives: 1,
        label: "new",
    })
}

test "an interface field is updated by a compound assignment" {
    own cat: Named? = new_cat();
    add_count(mut cat);
    assert.equal(cat, Cat {
        lives: 6,
        label: "old",
    })
}

test "an interface field later in the chain is stored" {
    own owner: Owner? = Owner { pet: new_cat() };
    own none_owner: Owner? = null;
    set_pet_name(mut owner);
    set_pet_name(mut none_owner);
    assert.equal(owner?.pet.name, "new")
}

test "the receiver runs once, then the right side unless it is null" {
    own log: string[] = [];
    own some: Named? = new_cat();
    own none: Named? = null;
    logged_ref(mut log, "some", mut some)?.name = logged(mut log, "rhs", "new");
    logged_ref(mut log, "some", mut some)?.count += logged(mut log, "rhs", 5);
    logged_ref(mut log, "none", mut none)?.name = logged(mut log, "rhs", "new");
    logged_ref(mut log, "none", mut none)?.count += logged(mut log, "rhs", 5);
    assert.equal(log, ["some", "rhs", "some", "rhs", "none", "none"])
}
