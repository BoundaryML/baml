// Methods of interface implementations, called from the host. BAML's rule
// for `obj.method()` decides what a host class offers: a name one interface
// gives is a plain method; a name the class's own body also has, or that two
// interfaces give, is reached through the interface's view
// (`obj.upcast<Interface>()` in BAML).

interface Animal {
  function speak(self) -> string throws never

  // A default method: the interface's body, run with `self` the class.
  function greet(self, name: string) -> string throws never {
    "hello " + name + ", " + self.speak()
  }
}

interface Robot {
  function speak(self) -> string throws never
}

interface Into<T> {
  function into(self) -> T throws never
}

/// Its own `speak` takes the plain name; `Animal`'s is in the view.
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

/// Two interfaces give `speak`: no plain `speak`, each view has its own.
/// `greet` is `Animal`'s alone: a plain method, written by the class.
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

/// One interface at two arguments: `into` is view only.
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

/// A class whose only interface gives `speak`: a plain method.
class Cat {
  name: string

  implements Animal {
    function speak(self) -> string {
      "meow " + self.name
    }
  }
}

/// A standard-library class: `read` (from its `baml.io.Read` block) and
/// `write` (the default of `baml.io.Write`).
function tcp_open(addr: string) -> baml.net.TcpStream {
  baml.net.TcpStream.connect(addr)
}

/// A CSV reader over `text`, which the host drives with `next()`.
function csv_reader(text: string) -> baml.csv.Reader {
  baml.csv.reader(text)
}

/// The cells of a CSV record.
function record_cells(record: baml.csv.Record) -> string[] {
  record.fields()
}
