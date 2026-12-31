// `implements baml.Drop` is checked by ordinary interface conformance:
// `drop(self) -> void throws never` is required (E0113 when missing), and an
// extra parameter, another return type, a defaulted `self`, a non-`never`
// `throws`, or a generic parameter is a signature mismatch (E0120).

class Missing {
    x: int,
    implements baml.Drop {}
}

class ExtraParam {
    x: int,
    implements baml.Drop {
        function drop(self, force: bool) -> void throws never {}
    }
}

class WrongReturn {
    x: int,
    implements baml.Drop {
        function drop(self) -> string throws never { "nope" }
    }
}

class DefaultedSelf {
    x: int,
    implements baml.Drop {
        function drop(self = null) -> void throws never {}
    }
}

class MyErr { message: string }
class ThrowingDrop {
    x: int,
    implements baml.Drop {
        function drop(self) -> void throws MyErr {
            throw MyErr { message: "boom" };
        }
    }
}

class GenericMethodDrop {
    x: int,
    implements baml.Drop {
        function drop<T>(self) -> void throws never {}
    }
}
