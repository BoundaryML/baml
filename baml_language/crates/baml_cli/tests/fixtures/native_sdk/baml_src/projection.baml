// A generic function whose result is an unpinned projection: `T.Item` is
// known only once `T` is (TextSource: string, CountSource: int).

interface Source {
  type Item
  function get(self) -> Self.Item throws never
}

@baml.bridge.Export
class TextSource {
  text: string

  implements Source {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

@baml.bridge.Export
class CountSource {
  n: int

  implements Source {
    type Item = int

    function get(self) -> Self.Item {
      return self.n
    }
  }
}

@baml.bridge.Export
function take_any<T extends Source>(source: T) -> T.Item {
  source.get()
}
