/// HMAC-SHA-256: keyed-hash message authentication code (RFC 2104) using
/// SHA-256 as the underlying hash function.
///
/// Authentication is incremental. Feed the message in with `update`, in as many
/// pieces as convenient, then read the 32-byte MAC with `finish`:
///
/// ```
/// let mac = baml.crypto.HmacSha256.new("secret".to_utf8());
/// mac.update("hello".to_utf8());
/// mac.update(" world".to_utf8());
/// mac.finish().to_hex()
/// ```
///
/// For single-shot calls (such as chained AWS SigV4 signing-key derivation),
/// `HmacSha256.mac(key, data)` computes the MAC directly:
///
/// ```
/// let tag = baml.crypto.HmacSha256.mac("secret".to_utf8(), "hello world".to_utf8());
/// ```
///
/// Any key length is accepted (RFC 2104 hashes keys longer than the 64-byte
/// block size and zero-pads shorter ones), so `new` and `mac` never throw.
///
/// An `HmacSha256` is a handle onto mutable MAC state, not a value. Two
/// references to the same handle feed the same MAC, and `update` from separate
/// `spawn` fibers is serialized rather than racing. Calling `finish` resets the
/// state back to the initial keyed state so the same handle can authenticate
/// another message under the same key.
///
/// The key and internal compression state are runtime-owned; an `HmacSha256`
/// cannot be constructed from a literal, read back, rendered by `string.from`,
/// or serialized by `baml.json.from`.
rust "std_crypto" class HmacSha256 {
    /// Creates an HMAC-SHA-256 instance keyed with `key`.
    ///
    /// Accepts keys of any length, including empty keys and keys longer than
    /// the 64-byte SHA-256 block size (RFC 2104 §2).
    //rust:allow_object_writes
    rust function new(key: uint8array) -> HmacSha256 throws never

    /// Computes the 32-byte HMAC-SHA-256 tag of `data` under `key` in one shot.
    function mac(key: uint8array, data: uint8array) -> uint8array throws never {
        let h = HmacSha256.new(key);
        h._update(data);
        h._finish()
    }

    /// (internal) The Rust implementation of `update`.
    //rust:allow_object_writes
    rust function _update(self, data: uint8array) -> void throws never

    /// (internal) The Rust implementation of `finish`.
    //rust:allow_object_writes
    rust function _finish(self) -> uint8array throws never

    implements Hasher {
        /// Feeds `data` into the HMAC state. Splitting a message across several
        /// `update` calls gives the same MAC as one call with the whole message.
        function update(self, data: uint8array) -> void throws never {
            self._update(data)
        }

        /// Returns the 32-byte HMAC-SHA-256 tag of everything fed in since the
        /// instance was created or last finished.
        ///
        /// This resets the instance back to its initial keyed state, so the
        /// next `update` starts a new message under the same key.
        function finish(self) -> uint8array throws never {
            self._finish()
        }
    }
}
