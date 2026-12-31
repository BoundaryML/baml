// A blanket impl of `baml.Drop` is an out-of-body impl: E0126.
implement<T> baml.Drop for T {
    function drop(last self) -> void throws never {}
}
