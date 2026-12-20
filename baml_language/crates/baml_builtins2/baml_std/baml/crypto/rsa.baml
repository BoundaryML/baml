/// RSASSA-PKCS1-v1_5 with SHA-256 (RFC 8017 §8.2, JWT `RS256`).
///
/// Parse a PKCS#8 PEM-encoded RSA private key once with `from_pkcs8_pem`, then
/// sign messages with `sign`:
///
/// ```
/// let signer = baml.crypto.RsaSha256.from_pkcs8_pem(pem);
/// let sig = signer.sign(signing_input.to_utf8());
/// ```
///
/// Signatures are deterministic (RFC 8017 §8.2.1): signing the same message
/// under the same key produces the same byte sequence, whose length equals the
/// key's modulus size in bytes (e.g. 256 bytes for a 2048-bit RSA key).
///
/// The parsed private key is runtime-owned and immutable: key material stays
/// unreachable from BAML and cannot be read back, rendered by `string.from`, or
/// serialized by `baml.json.from`.
rust "std_crypto" class RsaSha256 {
    /// Parses a PKCS#8 PEM-encoded RSA private key (`-----BEGIN PRIVATE KEY-----`)
    /// for RS256 signing.
    ///
    /// ## Throws
    ///
    /// - `InvalidKey` if `pem` is not a valid PKCS#8 PEM RSA private key or the
    ///   key's modulus is too small for SHA-256 PKCS#1 v1.5 signing.
    //rust:allow_object_writes
    rust function from_pkcs8_pem(pem: string) -> RsaSha256 throws InvalidKey

    /// Computes the deterministic RSASSA-PKCS1-v1_5 SHA-256 signature over
    /// `data`.
    //rust:allow_object_writes
    rust function sign(self, data: uint8array) -> uint8array throws never
}
