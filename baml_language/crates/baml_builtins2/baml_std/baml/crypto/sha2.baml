rust "std_crypto" class Sha256 {
    //rust:allow_object_writes
    rust function new() -> Sha256 throws never

    //rust:allow_object_writes
    rust function _update(self, data: uint8array) -> void throws never

    //rust:allow_object_writes
    rust function _finish(self) -> uint8array throws never

    implements Hasher {
        function update(self, data: uint8array) -> void throws never {
            self._update(data)
        }

        function finish(self) -> uint8array throws never {
            self._finish()
        }
    }
}
