// Methods of interface implementations, exported by `pack --shared`.

interface Animal {
    function speak(self) -> string throws never;

    // A default method: the interface's body, run with `self` the
    // implementing class.
    function greet(self, name: string) -> string throws never {
        "hello " + name + ", " + self.speak()
    }
}

interface Robot {
    function speak(self) -> string throws never;
}

interface Into<T> {
    function into(self) -> T throws never;
}

// An own method and one interface give `speak`: BAML's `dog.speak()` is
// the own one, `dog.upcast<Animal>().speak()` the other.
class Dog {
    name: string,

    function speak(self) -> string {
        "own " + self.name
    }

    implements Animal {
        function speak(self) -> string {
            "woof " + self.name
        }
    }
}

// Two interfaces give `speak`: ambiguous in BAML, each reachable.
class Cyborg {
    id: int,

    implements Animal {
        function speak(self) -> string {
            "animal " + self.id.to_string()
        }

        function greet(self, name: string) -> string throws never {
            "cyborg greets " + name
        }
    }

    implements Robot {
        function speak(self) -> string {
            "beep " + self.id.to_string()
        }
    }
}

// One generic interface implemented twice on one class.
class Num {
    n: int,

    implements Into<string> {
        function into(self) -> string {
            "n=" + self.n.to_string()
        }
    }

    implements Into<int> {
        function into(self) -> int {
            self.n * 10
        }
    }
}

// A generic implementor.
class Crate<T> {
    item: T,

    implements Into<T> {
        function into(self) -> T {
            self.item
        }
    }

    implements Animal {
        function speak(self) -> string {
            "crate"
        }
    }
}

// Left out: an implementor that is not a class, and a narrower pattern.
implements Robot for int {
    function speak(self) -> string {
        "int " + self.to_string()
    }
}

implements Robot for Crate<int> {
    function speak(self) -> string {
        "crate of int " + self.item.to_string()
    }
}

function make_dog(name: string) -> Dog {
    Dog { name: name }
}

// A standard-library class: `read` from its `baml.io.Read` block, `write`
// the default of `baml.io.Write`.
function tcp_open(addr: string) -> baml.net.TcpStream {
    baml.net.TcpStream.connect(addr)
}
