// `cleanup` signatures the checker accepts. These classes are never
// instantiated: this folder compiling cleanly is the check. The return type
// may be spelled `void`, `null` or an alias of the unit type, and `throws` may
// be omitted on a body that cannot throw.

type UnitAlias = void

class ViaVoid {
    implements baml.Cleanup {
        function cleanup(self) -> void throws never {}
    }
}

class ViaOmittedThrows {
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
        function cleanup(self) -> UnitAlias {}
    }
}
