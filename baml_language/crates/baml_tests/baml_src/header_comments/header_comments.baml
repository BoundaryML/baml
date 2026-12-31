// `//#` comments are plain line comments and are valid anywhere an ordinary
// `//` comment is allowed.

interface Sound {
    //# interface member comment
    function sound(self) -> string throws never
}

//# class comment
class Dog {
    //# field comment
    name: string
    //# implements comment
    implements Sound {
        //# method comment
        function sound(self) -> string {
            //# statement position
            "woof"
            //# trailing comment after final expression
        }
    }
}

function classify(n: int) -> string {
    match (n) {
        //# before first arm
        0 => "zero",
        //# between arms
        1 | 2 | 3 => "small",
        _ => "big",
    }
}

test "header comments parse in expression positions" {
    let d = Dog { name: "rex" };
    assert.equal(d.sound(), "woof");
    assert.equal(classify(0), "zero");
    assert.equal(classify(2), "small");
    assert.equal(classify(9), "big")
}
