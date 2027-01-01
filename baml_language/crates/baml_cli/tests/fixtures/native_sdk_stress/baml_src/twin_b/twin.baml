// The other `Twin` (see ns_twin_a).
@baml.bridge.Export
class Twin {
  s: string

  @baml.bridge.Export
  function make(s: string) -> Twin {
    Twin { s: s + "!" }
  }

  @baml.bridge.Export
  function tag(self) -> string {
    `b${self.s}`
  }
}
