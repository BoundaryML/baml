// Two classes with one name in two namespaces: their methods must not
// collide (the library names a method by its class).
@baml.bridge.Export
class Twin {
  n: int

  @baml.bridge.Export
  function make(n: int) -> Twin {
    Twin { n: n }
  }

  @baml.bridge.Export
  function tag(self) -> string {
    `a${self.n}`
  }
}
