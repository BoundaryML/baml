// `drop` signatures the checker accepts. These classes are never
// instantiated: this folder compiling cleanly is the check. The return type
// may be spelled `void`, `null` or an alias of the unit type, and `throws` may
// be omitted on a body that cannot throw.

type UnitAlias = void

class ViaVoid {
    implements baml.Drop {
        function drop(last self) -> void throws never {}
    }
}

class ViaOmittedThrows {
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
        function drop(last self) -> UnitAlias {}
    }
}
