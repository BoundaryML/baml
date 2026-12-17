// A required field read and a default method that calls a required method,
// both through an interface-typed parameter. The two implementing classes
// declare the interface's `name` field at different positions, so the read
// must resolve the field per receiver rather than at one fixed offset.

interface VfoNamed {
    name: string,
    function greet(self) -> string throws never
    function shout(self) -> string throws never {
        self.greet() + "!"
    }
}

class VfoDog {
    age: int,
    name: string,

    implements VfoNamed {
        function greet(self) -> string throws never {
            "woof:" + self.name
        }
    }
}

class VfoCat {
    name: string,
    lives: int,

    implements VfoNamed {
        function greet(self) -> string throws never {
            "meow:" + self.name
        }
    }
}

function vfo_call_poly(n: VfoNamed) -> string throws never {
    n.name + "=" + n.shout()
}

function vfo_dog() -> string throws never {
    vfo_call_poly(VfoDog { age: 3, name: "Rex" })
}

function vfo_cat() -> string throws never {
    vfo_call_poly(VfoCat { name: "Milo", lives: 9 })
}

test "interface_field_and_default_method_with_name_in_second_position" {
    assert.equal(vfo_dog(), "Rex=woof:Rex!")
}

test "interface_field_and_default_method_with_name_in_first_position" {
    assert.equal(vfo_cat(), "Milo=meow:Milo!")
}
