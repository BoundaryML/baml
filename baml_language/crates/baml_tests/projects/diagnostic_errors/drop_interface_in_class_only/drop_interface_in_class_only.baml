// `baml.Drop` is `//baml:in_class_only`: an out-of-body impl is E0126
// whether its subject is a class or a primitive.

class Res { x: int }
implement baml.Drop for Res {
    function drop(last self) -> void throws never {}
}

implement baml.Drop for string {
    function drop(last self) -> void throws never {}
}
