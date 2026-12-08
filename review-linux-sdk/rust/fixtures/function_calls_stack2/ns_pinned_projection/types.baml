// A projection through a pinned bound: `T.Item` with `T extends
// Source<Item = string>` is `string`, so every SDK can type and call
// `take_source` (an unpinned `T.Item` stays unrepresentable).

interface Source {
  type Item
  function get(self) -> Self.Item throws never
}

class TextSource {
  text string

  implements Source {
    type Item = string

    function get(self) -> Self.Item {
      return self.text
    }
  }
}

/// Reads an item through a bound that pins `Item` to `string`.
function take_source<T extends Source<Item = string>>(source: T) -> T.Item {
  source.get()
}
