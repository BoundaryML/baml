// A generic function whose result is an unpinned projection: `T.Item` is
// known only once `T` is (TextSource: string, CountSource: int).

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
  n: int

  implements Source {
    type Item = int

    function get(self) -> Self.Item {
      return self.n
    }
  }
}

function take_any<T extends Source>(source: T) -> T.Item {
  source.get()
}

// A bare type parameter: the host infers `T` from the value it passes.
function same<T>(x: T) -> T throws never {
  x
}

// Which of its arguments arrived as `null`.
function absent(unit: (), optional: int?, list: int[]?) -> bool[] throws never {
  [unit == null, optional == null, list == null]
}

function first_or<T>(fallback: T?, xs: T[]) -> T? throws never {
  xs.at(0) ?? fallback
}
