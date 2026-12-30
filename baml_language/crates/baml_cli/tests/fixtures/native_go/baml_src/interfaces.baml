// Methods of interface implementations, called from Go: a plain method
// where BAML calls it without `upcast`, the view (`AsAnimal()`) always.
// The Go tests are in ../go/interfaces_test.go.

interface Animal {
  function speak(self) -> string throws never;

  // A default method: the interface's body, run with `self` the class.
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

// An own method and one interface give `speak`: the plain name is the own
// method, the `Animal` one only through the view.
class Dog {
  name: string

  function speak(self) -> string {
    "own " + self.name
  }

  implements Animal {
    function speak(self) -> string {
      "woof " + self.name
    }
  }
}

// Two interfaces give `speak`: no plain method, each view works.
class Cyborg {
  id: int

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
  n: int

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
  item: T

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

// An iterator Go drives with `Next()`.
class Countdown {
  left: int

  implements baml.iter.Iterable {
    type Item = int;
    type Error = never;

    function iter(self) -> baml.iter.Iterator<Item = int, Error = never> throws never {
      self
    }
  }

  implements baml.iter.Iterator {
    type Item = int;
    type Error = never;

    function next(self) -> int | baml.iter.Done {
      if (self.left <= 0) {
        baml.iter.Done {}
      } else {
        self.left = self.left - 1;
        self.left + 1
      }
    }
  }
}

function make_countdown(from: int) -> Countdown {
  Countdown { left: from }
}

function csv_reader(text: string) -> baml.csv.Reader {
  baml.csv.reader(text)
}

function tcp_open(addr: string) -> baml.net.TcpStream {
  baml.net.TcpStream.connect(addr)
}
