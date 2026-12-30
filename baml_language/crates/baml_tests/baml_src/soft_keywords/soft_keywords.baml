// `throws` and `implements` are names wherever they do not open a clause.

class Function {
    returns: string,
    throws: string?,
}

class Class {
    implements: string[],

    implements Named {
        function label(self) -> string throws never {
            self.implements.join("+")
        }
    }
}

interface Named {
    function label(self) -> string throws never;
}

function boom(throws: int) -> int throws string {
    if (throws > 5) {
        throw "too big";
    }
    throws
}

test "fields named throws and implements" {
    let f = Function {
        returns: "int",
        throws: "Err",
    };
    let c = Class {
        implements: ["A", "B"],
    };
    assert.equal(f.throws, "Err");
    assert.equal(c.implements.length(), 2);
    assert.equal(c.label(), "A+B");
}

test "bindings, shorthand fields and labels" {
    let throws: string? = null;
    let implements = ["I"];
    let f = Function {
        returns: "int",
        throws,
    };
    let c = Class { implements };
    assert.equal(f.throws, null);
    assert.equal(c.implements[0], "I");
    assert.equal(boom(throws = 3), 3);
}

test "the throws clause still declares an error" {
    let caught = boom(9) catch (e) {
        let e: string => e.length(),
    };
    assert.equal(caught, 7);
}
