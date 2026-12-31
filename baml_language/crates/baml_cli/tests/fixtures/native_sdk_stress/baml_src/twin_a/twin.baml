// Two classes with one name in two namespaces: their methods must not
// collide (the library names a method by its class).
class Twin {
  n: int

  function make(n: int) -> Twin {
    Twin { n: n }
  }

  function tag(self) -> string {
    `a${self.n}`
  }
}
