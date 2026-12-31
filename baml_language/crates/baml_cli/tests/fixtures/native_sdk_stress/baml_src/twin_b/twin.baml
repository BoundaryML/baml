// The other `Twin` (see ns_twin_a).
class Twin {
  s: string

  function make(s: string) -> Twin {
    Twin { s: s + "!" }
  }

  function tag(self) -> string {
    `b${self.s}`
  }
}
