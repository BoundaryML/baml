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
