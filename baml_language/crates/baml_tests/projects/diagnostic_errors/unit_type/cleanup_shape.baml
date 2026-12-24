// BEP-079 / BEP-093: `baml.Cleanup.cleanup` returns the unit type, however spelled.

type Nothing = void

// --- valid `baml.Cleanup` implementations ---

class ViaVoid {
  implements baml.Cleanup {
    function cleanup(self) -> void {}
  }
}

class ViaNull {
  implements baml.Cleanup {
    function cleanup(self) -> null {}
  }
}

class ViaAlias {
  implements baml.Cleanup {
    function cleanup(self) -> Nothing {}
  }
}

// --- invalid `baml.Cleanup` implementations (E0114) ---

class ReturnsValue {
  implements baml.Cleanup {
    function cleanup(self) -> int { 5 }
  }
}

class ReturnsOptional {
  implements baml.Cleanup {
    function cleanup(self) -> int? { null }
  }
}
