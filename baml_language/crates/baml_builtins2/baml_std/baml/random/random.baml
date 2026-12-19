interface Rng {
    function random(self, bytes: int) -> uint8array throws never;

    function random_int(self) -> int throws never {
        let bytes = self.random(8);
        (bytes[0] << 56)
            | (bytes[1] << 48)
            | (bytes[2] << 40)
            | (bytes[3] << 32)
            | (bytes[4] << 24)
            | (bytes[5] << 16)
            | (bytes[6] << 8)
            | bytes[7]
    }
}

class SystemRandom {
    function get() -> SystemRandom throws never {
        SystemRandom {}
    }

    //baml:effects Random
    //rust:async
    rust "std_random" function _random(self, bytes: int) -> uint8array throws never

    //baml:effects Random
    //rust:async
    rust "std_random" function _random_int(self) -> int throws never

    implements Rng {
        function random(self, bytes: int) -> uint8array throws never {
            self._random(bytes)
        }
        function random_int(self) -> int throws never {
            self._random_int()
        }
    }
}

rust "std_random" class Xoshiro256PlusPlus {
    function new(seed: uint8array = SystemRandom.get().random(32)) -> Xoshiro256PlusPlus
        throws never
    {
        Xoshiro256PlusPlus._new(seed)
    }

    //rust:allow_object_writes
    rust function _new(seed: uint8array) -> Xoshiro256PlusPlus throws never

    //rust:allow_object_writes
    rust function _random(self, bytes: int) -> uint8array throws never

    //rust:allow_object_writes
    rust function _random_int(self) -> int throws never

    implements Rng {
        function random(self, bytes: int) -> uint8array throws never {
            self._random(bytes)
        }
        function random_int(self) -> int throws never {
            self._random_int()
        }
    }
}

rust "std_random" class ChaCha20 {
    function new(seed: uint8array = SystemRandom.get().random(32)) -> ChaCha20 throws never {
        ChaCha20._new(seed)
    }

    //rust:allow_object_writes
    rust function _new(seed: uint8array) -> ChaCha20 throws never

    //rust:allow_object_writes
    rust function _random(self, bytes: int) -> uint8array throws never

    //rust:allow_object_writes
    rust function _random_int(self) -> int throws never

    implements Rng {
        function random(self, bytes: int) -> uint8array throws never {
            self._random(bytes)
        }
        function random_int(self) -> int throws never {
            self._random_int()
        }
    }
}
