// A blanket impl of `baml.Cleanup` is an out-of-body impl: E0126.
implement<T> baml.Cleanup for T {
    function cleanup(self) -> void throws never {}
}
