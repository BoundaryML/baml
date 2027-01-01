// BEP-079 / BEP-093: `baml.Drop.drop` returns the unit type, however spelled.

type Nothing = void

// --- valid `baml.Drop` implementations ---

class ViaVoid {
  implements baml.Drop {
    function drop(self) -> void {}
  }
}

class ViaNull {
  implements baml.Drop {
    function drop(self) -> null {}
  }
}

class ViaAlias {
  implements baml.Drop {
    function drop(self) -> Nothing {}
  }
}

// --- invalid `baml.Drop` implementations (E0114) ---

class ReturnsValue {
  implements baml.Drop {
    function drop(self) -> int { 5 }
  }
}

class ReturnsOptional {
  implements baml.Drop {
    function drop(self) -> int? { null }
  }
}
