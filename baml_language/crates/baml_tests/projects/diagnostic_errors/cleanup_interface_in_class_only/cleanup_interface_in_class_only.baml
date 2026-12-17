// `baml.Cleanup` is `//baml:in_class_only`: an out-of-body impl is E0126
// whether its subject is a class or a primitive.

class Res { x: int }
implement baml.Cleanup for Res {
    function cleanup(self) -> void throws never {}
}

implement baml.Cleanup for string {
    function cleanup(self) -> void throws never {}
}
