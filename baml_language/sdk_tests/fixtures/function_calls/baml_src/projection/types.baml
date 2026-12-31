// A projection the bound does not fix: `T.Item` with `T extends Source`.
// Each call's type argument decides the result's type: `string` for
// `TextSource`, `int` for `CountSource`, `int[]` for `Wrap<int>`.

interface Source {
  type Item
  function get(self) -> Self.Item throws never
}

class TextSource {
  text: string

  implements Source {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

class CountSource {
  count: int

  implements Source {
    type Item = int

    function get(self) -> Self.Item {
      return self.count
    }
  }
}

/// A generic implementor: `Wrap<U>`'s item is `U[]`.
class Wrap<U> {
  items: U[]

  implements Source {
    type Item = U[]

    function get(self) -> Self.Item {
      return self.items
    }
  }
}

/// Implements no interface: a bound it breaks is refused when the call is
/// instantiated.
class Plain {
  text: string
}

/// Reads the source's item, whatever its type.
function take_any<T extends Source>(source: T) -> T.Item {
  source.get()
}

/// A bound that pins `Item` to `string`.
function take_pinned<T extends Source<Item = string>>(source: T) -> T.Item {
  source.get()
}

/// The item, twice, in a list.
function take_list<T extends Source>(source: T) -> T.Item[] {
  [source.get(), source.get()]
}

/// A projection as a parameter: the source's item, then `item`.
function take_pair<T extends Source>(source: T, item: T.Item) -> T.Item[] {
  [source.get(), item]
}
