interface Hasher {
    function update(self, data: uint8array) -> void throws never;
    function finish(self) -> uint8array throws never;
}

interface Aead {
    function encrypt(self, nonce: uint8array, plaintext: uint8array, aad: uint8array) -> uint8array
        throws root.errors.InvalidArgument;

    function decrypt(self, nonce: uint8array, ciphertext: uint8array, aad: uint8array) -> uint8array
        throws root.errors.InvalidArgument | DecryptionFailure;
}

interface GenerateKey {
    type Key = uint8array;

    function random_key(rng: root.random.Rng) -> Self.Key throws never;
}
