// `implements baml.Cleanup` is checked by ordinary interface conformance:
// `cleanup(self) -> void throws never` is required (E0113 when missing), and an
// extra parameter, another return type, a defaulted `self`, a non-`never`
// `throws`, or a generic parameter is a signature mismatch (E0120).

class Missing {
    x: int,
    implements baml.Cleanup {}
}

class ExtraParam {
    x: int,
    implements baml.Cleanup {
        function cleanup(self, force: bool) -> void throws never {}
    }
}

class WrongReturn {
    x: int,
    implements baml.Cleanup {
        function cleanup(self) -> string throws never { "nope" }
    }
}

class DefaultedSelf {
    x: int,
    implements baml.Cleanup {
        function cleanup(self = null) -> void throws never {}
    }
}

class MyErr { message: string }
class ThrowingCleanup {
    x: int,
    implements baml.Cleanup {
        function cleanup(self) -> void throws MyErr {
            throw MyErr { message: "boom" };
        }
    }
}

class GenericMethodCleanup {
    x: int,
    implements baml.Cleanup {
        function cleanup<T>(self) -> void throws never {}
    }
}
