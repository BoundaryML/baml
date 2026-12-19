rust "std_crypto" class ChaCha20Poly1305 {
    //rust:allow_object_writes
    rust function new(key: uint8array) -> ChaCha20Poly1305 throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _encrypt(
        self,
        nonce: uint8array,
        plaintext: uint8array,
        aad: uint8array,
    ) -> uint8array throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _decrypt(
        self,
        nonce: uint8array,
        ciphertext: uint8array,
        aad: uint8array,
    ) -> uint8array throws root.errors.InvalidArgument | DecryptionFailure

    implements Aead {
        function encrypt(
            self,
            nonce: uint8array,
            plaintext: uint8array,
            aad: uint8array,
        ) -> uint8array throws root.errors.InvalidArgument {
            self._encrypt(nonce, plaintext, aad)
        }

        function decrypt(
            self,
            nonce: uint8array,
            ciphertext: uint8array,
            aad: uint8array,
        ) -> uint8array throws root.errors.InvalidArgument | DecryptionFailure {
            self._decrypt(nonce, ciphertext, aad)
        }
    }

    implements GenerateKey {
        function random_key(rng: root.random.Rng) -> uint8array throws never {
            rng.random(32)
        }
    }
}

rust "std_crypto" class XChaCha20Poly1305 {
    //rust:allow_object_writes
    rust function new(key: uint8array) -> XChaCha20Poly1305 throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _encrypt(
        self,
        nonce: uint8array,
        plaintext: uint8array,
        aad: uint8array,
    ) -> uint8array throws root.errors.InvalidArgument

    //rust:allow_object_writes
    rust function _decrypt(
        self,
        nonce: uint8array,
        ciphertext: uint8array,
        aad: uint8array,
    ) -> uint8array throws root.errors.InvalidArgument | DecryptionFailure

    implements Aead {
        function encrypt(
            self,
            nonce: uint8array,
            plaintext: uint8array,
            aad: uint8array,
        ) -> uint8array throws root.errors.InvalidArgument {
            self._encrypt(nonce, plaintext, aad)
        }

        function decrypt(
            self,
            nonce: uint8array,
            ciphertext: uint8array,
            aad: uint8array,
        ) -> uint8array throws root.errors.InvalidArgument | DecryptionFailure {
            self._decrypt(nonce, ciphertext, aad)
        }
    }

    implements GenerateKey {
        function random_key(rng: root.random.Rng) -> uint8array throws never {
            rng.random(32)
        }
    }
}
