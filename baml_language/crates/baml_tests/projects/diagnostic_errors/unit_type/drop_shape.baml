// BEP-079 / BEP-093: `baml.Drop.drop` returns the unit type, however spelled.

type Nothing = void

// --- valid `baml.Drop` implementations ---

class ViaVoid {
  implements baml.Drop {
    function drop(last self) -> void {}
  }
}

class ViaNull {
  implements baml.Drop {
    function drop(last self) -> null {}
  }
}

class ViaAlias {
  implements baml.Drop {
    function drop(last self) -> Nothing {}
  }
}

// --- invalid `baml.Drop` implementations (E0114) ---

class ReturnsValue {
  implements baml.Drop {
    function drop(last self) -> int { 5 }
  }
}

class ReturnsOptional {
  implements baml.Drop {
    function drop(last self) -> int? { null }
  }
}
