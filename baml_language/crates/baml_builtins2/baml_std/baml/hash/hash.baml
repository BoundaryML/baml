interface Hasher {
    function write(self, bytes: uint8array) -> void throws never;

    function finish(self) -> int throws never;
}

rust "std_core" class DefaultHasher {
    //rust:allow_object_writes
    rust function new() -> DefaultHasher throws never

    //rust:allow_object_writes
    rust function _write(self, bytes: uint8array) -> void throws never

    //rust:allow_object_writes
    rust function _finish(self) -> int throws never

    implements Hasher {
        function write(self, bytes: uint8array) -> void throws never {
            self._write(bytes)
        }

        function finish(self) -> int throws never {
            self._finish()
        }
    }
}
